use super::{parse_raw_descriptors, UsbDeviceInfo, UsbHandle};
use std::os::unix::io::RawFd;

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

// Compute Linux usbfs ioctl request codes as u32 first, then cast to libc::Ioctl
// so glibc (c_ulong) and Android bionic (c_int, where IOC_READ sets bit 31) both compile cleanly.
const fn usb_ioc(dir: u32, ty: u8, nr: u8, size: usize) -> libc::Ioctl {
    ((dir << 30) | (((size as u32) & 0x3FFF) << 16) | ((ty as u32) << 8) | (nr as u32))
        as libc::Ioctl
}

const IOC_READ: u32 = 2;
const IOC_WRITE: u32 = 1;
const USBDEVFS_CONTROL: libc::Ioctl = usb_ioc(
    IOC_READ | IOC_WRITE,
    b'U',
    0,
    std::mem::size_of::<UsbdevfsCtrlTransfer>(),
);
const USBDEVFS_BULK: libc::Ioctl = usb_ioc(
    IOC_READ | IOC_WRITE,
    b'U',
    2,
    std::mem::size_of::<UsbdevfsBulkTransfer>(),
);
const USBDEVFS_CLAIMINTERFACE: libc::Ioctl =
    usb_ioc(IOC_READ, b'U', 15, std::mem::size_of::<libc::c_uint>());
const USBDEVFS_RELEASEINTERFACE: libc::Ioctl =
    usb_ioc(IOC_READ, b'U', 16, std::mem::size_of::<libc::c_uint>());
const USBDEVFS_DISCONNECT_CLAIM: libc::Ioctl = usb_ioc(
    IOC_READ,
    b'U',
    27,
    std::mem::size_of::<UsbdevfsDisconnectClaim>(),
);

/// A `UsbHandle` wrapping a borrowed file descriptor owned by Android's `UsbDeviceConnection`.
///
/// On `Drop`, claimed interfaces are released via `USBDEVFS_RELEASEINTERFACE`,
/// and `fd` is intentionally **never** closed here.
pub struct BorrowedUsbHandle {
    fd: RawFd,
    dev: UsbDeviceInfo,
    claimed: Vec<u8>,
}

impl BorrowedUsbHandle {
    pub fn new(fd: RawFd, dev: UsbDeviceInfo) -> Self {
        Self {
            fd,
            dev,
            claimed: Vec::new(),
        }
    }

    pub fn device_info(&self) -> &UsbDeviceInfo {
        &self.dev
    }
}

impl Drop for BorrowedUsbHandle {
    fn drop(&mut self) {
        for iface in self.claimed.drain(..) {
            let idx = iface as libc::c_uint;
            unsafe {
                libc::ioctl(self.fd, USBDEVFS_RELEASEINTERFACE, &idx);
            }
        }
    }
}

pub fn open_borrowed_fd(
    fd: i32,
    raw_descriptors: &[u8],
    manufacturer: Option<String>,
    product: Option<String>,
    serial: Option<String>,
) -> Result<(UsbDeviceInfo, Box<dyn UsbHandle>), String> {
    if fd < 0 {
        return Err(format!("Invalid borrowed USB file descriptor: {fd}"));
    }
    let dev = parse_raw_descriptors(raw_descriptors, manufacturer, product, serial)?;
    Ok((dev.clone(), Box::new(BorrowedUsbHandle::new(fd, dev))))
}

impl UsbHandle for BorrowedUsbHandle {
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
            unsafe { libc::ioctl(self.fd, USBDEVFS_DISCONNECT_CLAIM, &dc) }
        } else {
            let idx = iface as libc::c_uint;
            unsafe { libc::ioctl(self.fd, USBDEVFS_CLAIMINTERFACE, &idx) }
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
        let rc = unsafe { libc::ioctl(self.fd, USBDEVFS_CONTROL, &mut ctrl) };
        if rc < 0 {
            Err(format!(
                "USBDEVFS_CONTROL: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(rc as usize)
        }
    }

    fn bulk_write(&mut self, ep: u8, data: &[u8], timeout_ms: u32) -> Result<usize, String> {
        if data.is_empty() {
            let mut bulk = UsbdevfsBulkTransfer {
                ep: ep as libc::c_uint,
                len: 0,
                timeout: timeout_ms,
                data: std::ptr::null_mut(),
            };
            let rc = unsafe { libc::ioctl(self.fd, USBDEVFS_BULK, &mut bulk) };
            if rc < 0 {
                return Err(format!(
                    "USBDEVFS_BULK ZLP: {}",
                    std::io::Error::last_os_error()
                ));
            }
            return Ok(0);
        }
        let mut sent = 0usize;
        for chunk in data.chunks(16384) {
            let mut tmp = chunk.to_vec();
            let mut bulk = UsbdevfsBulkTransfer {
                ep: ep as libc::c_uint,
                len: tmp.len() as libc::c_uint,
                timeout: timeout_ms,
                data: tmp.as_mut_ptr() as *mut libc::c_void,
            };
            let rc = unsafe { libc::ioctl(self.fd, USBDEVFS_BULK, &mut bulk) };
            if rc < 0 {
                return Err(format!(
                    "USBDEVFS_BULK write ep 0x{ep:02x}: {}",
                    std::io::Error::last_os_error()
                ));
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
        let rc = unsafe { libc::ioctl(self.fd, USBDEVFS_BULK, &mut bulk) };
        if rc < 0 {
            Err(format!(
                "USBDEVFS_BULK read ep 0x{ep:02x}: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(rc as usize)
        }
    }

    fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
        let i = self.dev.interfaces.iter().find(|x| x.iface_num == iface)?;
        Some((i.ep_in?, i.ep_out?))
    }
}
