use super::{classify_rockchip_device, DeviceMode, UsbDeviceInfo, UsbHandle, UsbInterfaceDesc};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;

#[repr(C)]
struct UsbdevfsCtrlTransfer {
    b_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
    timeout: u32,
    data: *mut libc::c_void,
}

#[repr(C)]
struct UsbdevfsBulkTransfer {
    ep: libc::c_uint,
    len: libc::c_uint,
    timeout: libc::c_uint,
    data: *mut libc::c_void,
}

#[repr(C)]
struct UsbdevfsDisconnectClaim {
    interface: libc::c_uint,
    flags: libc::c_uint,
    driver: [libc::c_char; 256],
}

const fn ioc(dir: u64, ty: u8, nr: u8, size: usize) -> libc::Ioctl {
    ((dir << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | (nr as u64)) as libc::Ioctl
}

const IOC_READ: u64 = 2;
const IOC_WRITE: u64 = 1;
const USBDEVFS_CONTROL: libc::Ioctl = ioc(IOC_READ | IOC_WRITE, b'U', 0, std::mem::size_of::<UsbdevfsCtrlTransfer>());
const USBDEVFS_BULK: libc::Ioctl = ioc(IOC_READ | IOC_WRITE, b'U', 2, std::mem::size_of::<UsbdevfsBulkTransfer>());
const USBDEVFS_CLAIMINTERFACE: libc::Ioctl = ioc(IOC_READ, b'U', 15, std::mem::size_of::<libc::c_uint>());
const USBDEVFS_RELEASEINTERFACE: libc::Ioctl = ioc(IOC_READ, b'U', 16, std::mem::size_of::<libc::c_uint>());
const USBDEVFS_DISCONNECT_CLAIM: libc::Ioctl = ioc(IOC_READ, b'U', 27, std::mem::size_of::<UsbdevfsDisconnectClaim>());

fn read_hex_u16(path: &Path) -> Option<u16> {
    let s = fs::read_to_string(path).ok()?;
    u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

fn read_hex_u8(path: &Path) -> Option<u8> {
    let s = fs::read_to_string(path).ok()?;
    u8::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

fn read_dec_u8(path: &Path) -> Option<u8> {
    let s = fs::read_to_string(path).ok()?;
    s.trim().parse::<u8>().ok()
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_bcd_usb(dev_dir: &Path) -> u16 {
    if let Ok(bytes) = fs::read(dev_dir.join("descriptors")) {
        if bytes.len() >= 18 && bytes[0] >= 18 && bytes[1] == 0x01 {
            return u16::from_le_bytes([bytes[2], bytes[3]]);
        }
    }
    if let Some(ver) = read_trim(&dev_dir.join("version")) {
        // sysfs `version` looks like " 2.00" or " 2.01"
        if let Some((maj_s, min_s)) = ver.trim().split_once('.') {
            if let (Ok(maj), Ok(min)) = (
                u16::from_str_radix(maj_s.trim(), 16),
                u16::from_str_radix(min_s.trim(), 16),
            ) {
                return (maj << 8) | (min & 0xFF);
            }
        }
    }
    0x0200
}

pub fn enumerate_devices() -> Result<Vec<UsbDeviceInfo>, String> {
    let mut out = Vec::new();
    let entries = fs::read_dir("/sys/bus/usb/devices")
        .map_err(|e| format!("read /sys/bus/usb/devices: {e}"))?;

    for entry in entries.flatten() {
        let p = entry.path();
        let Some(vid) = read_hex_u16(&p.join("idVendor")) else { continue };
        let Some(pid) = read_hex_u16(&p.join("idProduct")) else { continue };
        let bcd_usb = read_bcd_usb(&p);
        let bus_num = read_dec_u8(&p.join("busnum")).unwrap_or(0);
        let dev_addr = read_dec_u8(&p.join("devnum")).unwrap_or(0);
        let product = read_trim(&p.join("product"));
        let serial = read_trim(&p.join("serial"));
        let manufacturer = read_trim(&p.join("manufacturer"));

        let mut interfaces = Vec::new();
        if let Ok(sub) = fs::read_dir(&p) {
            for se in sub.flatten() {
                let sp = se.path();
                if !sp.is_dir() {
                    continue;
                }
                let Some(iface_num) = read_hex_u8(&sp.join("bInterfaceNumber")) else { continue };
                let class = read_hex_u8(&sp.join("bInterfaceClass")).unwrap_or(0);
                let subclass = read_hex_u8(&sp.join("bInterfaceSubClass")).unwrap_or(0);
                let protocol = read_hex_u8(&sp.join("bInterfaceProtocol")).unwrap_or(0);
                let num_endpoints = read_hex_u8(&sp.join("bNumEndpoints")).unwrap_or(0);

                let mut ep_in = None;
                let mut ep_out = None;
                if let Ok(eps) = fs::read_dir(&sp) {
                    for ee in eps.flatten() {
                        let ename = ee.file_name().to_string_lossy().to_string();
                        if !ename.starts_with("ep_") {
                            continue;
                        }
                        let ep_dir = ee.path();
                        let Some(addr) = read_hex_u8(&ep_dir.join("bEndpointAddress")) else { continue };
                        let ty = read_trim(&ep_dir.join("type")).unwrap_or_default();
                        if ty == "Bulk" {
                            if (addr & 0x80) != 0 && ep_in.is_none() {
                                ep_in = Some(addr);
                            } else if (addr & 0x80) == 0 && ep_out.is_none() {
                                ep_out = Some(addr);
                            }
                        }
                    }
                }

                interfaces.push(UsbInterfaceDesc {
                    iface_num,
                    class,
                    subclass,
                    protocol,
                    num_endpoints,
                    ep_in,
                    ep_out,
                });
            }
        }
        interfaces.sort_by_key(|i| i.iface_num);

        // Distinguish stock OS (e.g. 2207:0011) from our Rescue gadget (2207:0019, legacy 2207:0011, manufacturer="Rockchip_Rescue")
        let Some(mut mode) = classify_rockchip_device(vid, pid, bcd_usb, &interfaces) else {
            continue;
        };
        if mode == DeviceMode::RescueMtpAdb
            && manufacturer.as_deref() != Some("Rockchip_Rescue")
            && !product.as_deref().unwrap_or("").contains("Rescue")
        {
            mode = DeviceMode::StockAdb;
        }

        out.push(UsbDeviceInfo {
            vid,
            pid,
            bcd_usb,
            mode,
            product,
            serial,
            bus_num,
            dev_addr,
            sysfs_path: p.display().to_string(),
            interfaces,
        });
    }
    Ok(out)
}

pub struct LinuxUsbHandle {
    file: File,
    dev: UsbDeviceInfo,
    claimed: Vec<u8>,
}

impl Drop for LinuxUsbHandle {
    fn drop(&mut self) {
        for iface in self.claimed.drain(..) {
            let idx = iface as libc::c_uint;
            unsafe {
                libc::ioctl(self.file.as_raw_fd(), USBDEVFS_RELEASEINTERFACE, &idx);
            }
        }
    }
}

pub fn open_device(dev: &UsbDeviceInfo) -> Result<Box<dyn UsbHandle>, String> {
    let devnode = format!("/dev/bus/usb/{:03}/{:03}", dev.bus_num, dev.dev_addr);
    let mut last_err = None;
    for attempt in 0..20 {
        match OpenOptions::new().read(true).write(true).open(&devnode) {
            Ok(file) => {
                return Ok(Box::new(LinuxUsbHandle {
                    file,
                    dev: dev.clone(),
                    claimed: Vec::new(),
                }));
            }
            Err(e)
                if attempt < 19
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                    ) =>
            {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    let e = last_err.unwrap();
    Err(format!("open {devnode}: {e} (check udev permissions)"))
}

impl UsbHandle for LinuxUsbHandle {
    fn claim_interface(&mut self, iface: u8, detach_driver: bool) -> Result<(), String> {
        if self.claimed.contains(&iface) {
            return Ok(());
        }
        let rc = if detach_driver {
            let dc = UsbdevfsDisconnectClaim {
                interface: iface as libc::c_uint,
                flags: 0,
                driver: [0; 256],
            };
            unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_DISCONNECT_CLAIM, &dc) }
        } else {
            let idx = iface as libc::c_uint;
            unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_CLAIMINTERFACE, &idx) }
        };
        if rc < 0 {
            return Err(format!(
                "claim interface {iface}: {}",
                std::io::Error::last_os_error()
            ));
        }
        self.claimed.push(iface);
        Ok(())
    }

    fn control_out(
        &mut self,
        bm_request_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        data: &[u8],
        timeout_ms: u32,
    ) -> Result<usize, String> {
        let mut buf = data.to_vec();
        let mut ctrl = UsbdevfsCtrlTransfer {
            b_request_type: bm_request_type,
            b_request,
            w_value,
            w_index,
            w_length: buf.len() as u16,
            timeout: timeout_ms,
            data: if buf.is_empty() {
                std::ptr::null_mut()
            } else {
                buf.as_mut_ptr() as *mut libc::c_void
            },
        };
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_CONTROL, &mut ctrl) };
        if rc < 0 {
            Err(format!("USBDEVFS_CONTROL: {}", std::io::Error::last_os_error()))
        } else {
            Ok(rc as usize)
        }
    }

    fn bulk_write(&mut self, ep: u8, data: &[u8], timeout_ms: u32) -> Result<usize, String> {
        // usbfs USBDEVFS_BULK limits single ioctl size (typically <= 16KB on older kernels, unlimited/large on modern, chunk safely at 16384)
        let mut sent = 0usize;
        if data.is_empty() {
            let mut bulk = UsbdevfsBulkTransfer {
                ep: ep as libc::c_uint,
                len: 0,
                timeout: timeout_ms,
                data: std::ptr::null_mut(),
            };
            let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_BULK, &mut bulk) };
            if rc < 0 {
                return Err(format!("USBDEVFS_BULK ZLP: {}", std::io::Error::last_os_error()));
            }
            return Ok(0);
        }
        for chunk in data.chunks(16384) {
            let mut tmp = chunk.to_vec();
            let mut bulk = UsbdevfsBulkTransfer {
                ep: ep as libc::c_uint,
                len: tmp.len() as libc::c_uint,
                timeout: timeout_ms,
                data: tmp.as_mut_ptr() as *mut libc::c_void,
            };
            let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_BULK, &mut bulk) };
            if rc < 0 {
                return Err(format!("USBDEVFS_BULK write ep 0x{ep:02x}: {}", std::io::Error::last_os_error()));
            }
            sent += rc as usize;
        }
        Ok(sent)
    }

    fn bulk_read(&mut self, ep: u8, buf: &mut [u8], timeout_ms: u32) -> Result<usize, String> {
        let mut bulk = UsbdevfsBulkTransfer {
            ep: ep as libc::c_uint,
            len: buf.len().min(65536) as libc::c_uint,
            timeout: timeout_ms,
            data: buf.as_mut_ptr() as *mut libc::c_void,
        };
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), USBDEVFS_BULK, &mut bulk) };
        if rc < 0 {
            Err(format!("USBDEVFS_BULK read ep 0x{ep:02x}: {}", std::io::Error::last_os_error()))
        } else {
            Ok(rc as usize)
        }
    }

    fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
        let i = self.dev.interfaces.iter().find(|x| x.iface_num == iface)?;
        Some((i.ep_in?, i.ep_out?))
    }
}
