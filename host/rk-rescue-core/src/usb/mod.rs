#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod android;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMode {
    StockAdb,
    Loader,
    Maskrom,
    Fastboot,
    RescueMtpAdb,
}

#[derive(Debug, Clone)]
pub struct UsbInterfaceDesc {
    pub iface_num: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub num_endpoints: u8,
    pub ep_in: Option<u8>,
    pub ep_out: Option<u8>,
}

#[derive(Debug, Clone)]
pub struct UsbDeviceInfo {
    pub vid: u16,
    pub pid: u16,
    pub bcd_usb: u16,
    pub mode: DeviceMode,
    pub product: Option<String>,
    pub serial: Option<String>,
    pub bus_num: u8,
    pub dev_addr: u8,
    pub sysfs_path: String,
    pub interfaces: Vec<UsbInterfaceDesc>,
}

pub trait UsbHandle {
    fn claim_interface(&mut self, iface: u8, detach_driver: bool) -> Result<(), String>;
    fn control_out(
        &mut self,
        bm_request_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        data: &[u8],
        timeout_ms: u32,
    ) -> Result<usize, String>;
    fn bulk_write(&mut self, ep: u8, data: &[u8], timeout_ms: u32) -> Result<usize, String>;
    fn bulk_read(&mut self, ep: u8, buf: &mut [u8], timeout_ms: u32) -> Result<usize, String>;
    fn endpoints(&self, iface: u8) -> Option<(u8, u8)>;
    fn is_rockusb_driver(&self) -> bool {
        false
    }
    fn rockusb_ioctl(&mut self, _code: u32, _buf: &mut [u8]) -> Result<usize, String> {
        Err("Not a rockusb.sys handle".into())
    }
}

pub fn classify_rockchip_device(
    vid: u16,
    pid: u16,
    bcd_usb: u16,
    interfaces: &[UsbInterfaceDesc],
) -> Option<DeviceMode> {
    let has_fastboot_iface = interfaces
        .iter()
        .any(|i| i.class == 0xFF && i.subclass == 0x42 && i.protocol == 0x03);
    if has_fastboot_iface
        || (interfaces.is_empty()
            && ((vid == 0x2207 && pid == 0x0006)
                || (vid == 0x18d1 && (pid == 0x4d00 || pid == 0x4ee0))))
    {
        return Some(DeviceMode::Fastboot);
    }

    let has_mtp_iface = interfaces
        .iter()
        .any(|i| i.class == 0x06 && i.subclass == 0x01 && i.protocol == 0x01);
    let has_adb_iface = interfaces
        .iter()
        .any(|i| i.class == 0xFF && i.subclass == 0x42 && i.protocol == 0x01);

    if vid == 0x2207 && has_mtp_iface && has_adb_iface {
        // Caller refines RescueMtpAdb vs StockAdb via manufacturer/product descriptors
        return Some(DeviceMode::RescueMtpAdb);
    }

    let has_rockusb_iface = interfaces
        .iter()
        .any(|i| i.class == 0xFF && i.subclass == 0x06 && i.protocol == 0x05);
    let is_rk_boot_pid = matches!(
        pid,
        0x350a | 0x350d | 0x350b | 0x350e | 0x330c | 0x320c | 0x320a | 0x310b | 0x310c | 0x110c | 0x110b
    );
    if vid == 0x2207 && (has_rockusb_iface || is_rk_boot_pid) {
        // Rockchip U-Boot Loader sets bit 0 of bcdUSB (0x0201 / 0x0301); BootROM Maskrom uses 0x0200 / 0x0300.
        if (bcd_usb & 0x0001) != 0 {
            return Some(DeviceMode::Loader);
        } else {
            return Some(DeviceMode::Maskrom);
        }
    }

    if has_adb_iface {
        return Some(DeviceMode::StockAdb);
    }

    None
}

pub fn refine_device_mode(
    mut mode: DeviceMode,
    manufacturer: Option<&str>,
    product: Option<&str>,
) -> DeviceMode {
    if mode == DeviceMode::RescueMtpAdb
        && manufacturer != Some("Rockchip_Rescue")
        && !product.unwrap_or("").contains("Rescue")
    {
        mode = DeviceMode::StockAdb;
    }
    mode
}

/// Parses raw USB descriptors (as returned by Android `UsbDeviceConnection.getRawDescriptors()`)
/// into a `UsbDeviceInfo`, extracting `bcdUSB`, interfaces, and bulk endpoint addresses.
pub fn parse_raw_descriptors(
    raw: &[u8],
    manufacturer: Option<String>,
    product: Option<String>,
    serial: Option<String>,
) -> Result<UsbDeviceInfo, String> {
    if raw.len() < 18 || raw[0] < 18 || raw[1] != 0x01 {
        return Err(format!(
            "Invalid USB device descriptor (len={})",
            raw.len()
        ));
    }

    let bcd_usb = u16::from_le_bytes([raw[2], raw[3]]);
    let vid = u16::from_le_bytes([raw[8], raw[9]]);
    let pid = u16::from_le_bytes([raw[10], raw[11]]);

    let mut interfaces: Vec<UsbInterfaceDesc> = Vec::new();
    let mut current_iface_idx: Option<usize> = None;
    let mut current_alt: u8 = 0;

    let mut pos = raw[0] as usize;
    while pos + 2 <= raw.len() {
        let len = raw[pos] as usize;
        if len < 2 || pos + len > raw.len() {
            break;
        }
        let desc_type = raw[pos + 1];
        let d = &raw[pos..pos + len];

        match desc_type {
            0x04 if len >= 9 => {
                // Interface descriptor
                let iface_num = d[2];
                let alt = d[3];
                let num_endpoints = d[4];
                let class = d[5];
                let subclass = d[6];
                let protocol = d[7];
                current_alt = alt;
                if alt == 0 {
                    if let Some(existing) = interfaces.iter().position(|i| i.iface_num == iface_num) {
                        current_iface_idx = Some(existing);
                    } else {
                        interfaces.push(UsbInterfaceDesc {
                            iface_num,
                            class,
                            subclass,
                            protocol,
                            num_endpoints,
                            ep_in: None,
                            ep_out: None,
                        });
                        current_iface_idx = Some(interfaces.len() - 1);
                    }
                } else {
                    current_iface_idx = None;
                }
            }
            0x05 if len >= 7 && current_alt == 0 => {
                // Endpoint descriptor
                if let Some(idx) = current_iface_idx {
                    let addr = d[2];
                    let xfer_type = d[3] & 0x03;
                    if xfer_type == 0x02 {
                        // Bulk endpoint
                        let iface = &mut interfaces[idx];
                        if (addr & 0x80) != 0 && iface.ep_in.is_none() {
                            iface.ep_in = Some(addr);
                        } else if (addr & 0x80) == 0 && iface.ep_out.is_none() {
                            iface.ep_out = Some(addr);
                        }
                    }
                }
            }
            _ => {}
        }

        pos += len;
    }

    interfaces.sort_by_key(|i| i.iface_num);

    let mode = classify_rockchip_device(vid, pid, bcd_usb, &interfaces)
        .ok_or_else(|| format!("Unsupported USB device {:04x}:{:04x}", vid, pid))?;
    let mode = refine_device_mode(mode, manufacturer.as_deref(), product.as_deref());

    Ok(UsbDeviceInfo {
        vid,
        pid,
        bcd_usb,
        mode,
        product,
        serial,
        bus_num: 0,
        dev_addr: 0,
        sysfs_path: "android-usbfs".to_string(),
        interfaces,
    })
}

pub fn enumerate_devices() -> Result<Vec<UsbDeviceInfo>, String> {
    #[cfg(target_os = "linux")]
    return linux::enumerate_devices();
    #[cfg(target_os = "windows")]
    return windows::enumerate_devices();
    #[cfg(target_os = "android")]
    return Err("Use Android UsbManager fd APIs on Android".into());
}

pub fn open_device(dev: &UsbDeviceInfo) -> Result<Box<dyn UsbHandle>, String> {
    #[cfg(target_os = "linux")]
    return linux::open_device(dev);
    #[cfg(target_os = "windows")]
    return windows::open_device(dev);
    #[cfg(target_os = "android")]
    {
        let _ = dev;
        return Err("Use Android UsbManager fd APIs on Android".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rockusb_ifaces() -> Vec<UsbInterfaceDesc> {
        vec![UsbInterfaceDesc {
            iface_num: 0,
            class: 0xFF,
            subclass: 0x06,
            protocol: 0x05,
            num_endpoints: 2,
            ep_in: Some(0x81),
            ep_out: Some(0x02),
        }]
    }

    #[test]
    fn classify_maskrom_vs_loader_by_bcd_usb() {
        let ifaces = rockusb_ifaces();
        assert_eq!(
            classify_rockchip_device(0x2207, 0x350a, 0x0200, &ifaces),
            Some(DeviceMode::Maskrom)
        );
        assert_eq!(
            classify_rockchip_device(0x2207, 0x350a, 0x0201, &ifaces),
            Some(DeviceMode::Loader)
        );
        assert_eq!(
            classify_rockchip_device(0x2207, 0x350d, 0x0300, &ifaces),
            Some(DeviceMode::Maskrom)
        );
        assert_eq!(
            classify_rockchip_device(0x2207, 0x350d, 0x0301, &ifaces),
            Some(DeviceMode::Loader)
        );
        assert_eq!(
            classify_rockchip_device(0x2207, 0x110c, 0x0200, &ifaces),
            Some(DeviceMode::Maskrom)
        );
        assert_eq!(
            classify_rockchip_device(0x2207, 0x110c, 0x0201, &ifaces),
            Some(DeviceMode::Loader)
        );
    }

    #[test]
    fn classify_fastboot_and_rescue() {
        assert_eq!(
            classify_rockchip_device(0x2207, 0x0006, 0x0200, &[]),
            Some(DeviceMode::Fastboot)
        );
        // Rockchip Linux stock ADB-only gadget also uses 2207:0006 with protocol 0x01 (ADB)
        let adb_only = vec![UsbInterfaceDesc {
            iface_num: 0,
            class: 0xFF,
            subclass: 0x42,
            protocol: 0x01,
            num_endpoints: 2,
            ep_in: Some(0x81),
            ep_out: Some(0x01),
        }];
        assert_eq!(
            classify_rockchip_device(0x2207, 0x0006, 0x0200, &adb_only),
            Some(DeviceMode::StockAdb)
        );
        let rescue_ifaces = vec![
            UsbInterfaceDesc {
                iface_num: 0,
                class: 0x06,
                subclass: 0x01,
                protocol: 0x01,
                num_endpoints: 3,
                ep_in: Some(0x81),
                ep_out: Some(0x01),
            },
            UsbInterfaceDesc {
                iface_num: 1,
                class: 0xFF,
                subclass: 0x42,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x82),
                ep_out: Some(0x02),
            },
        ];
        assert_eq!(
            classify_rockchip_device(0x2207, 0x0019, 0x0200, &rescue_ifaces),
            Some(DeviceMode::RescueMtpAdb)
        );
        // Legacy rescue PID 0x0011 remains supported as well
        assert_eq!(
            classify_rockchip_device(0x2207, 0x0011, 0x0200, &rescue_ifaces),
            Some(DeviceMode::RescueMtpAdb)
        );
    }

    fn make_raw_desc(vid: u16, pid: u16, bcd_usb: u16, ifaces: &[(u8, u8, u8, u8, &[(u8, u8)])]) -> Vec<u8> {
        let mut raw = vec![
            18, 0x01,
            (bcd_usb & 0xFF) as u8, (bcd_usb >> 8) as u8,
            0x00, 0x00, 0x00, 64,
            (vid & 0xFF) as u8, (vid >> 8) as u8,
            (pid & 0xFF) as u8, (pid >> 8) as u8,
            0x00, 0x01, 1, 2, 3, 1,
        ];
        // Minimal config descriptor header
        raw.extend_from_slice(&[9, 0x02, 0, 0, ifaces.len() as u8, 1, 0, 0x80, 250]);
        for &(inum, cls, sub, proto, eps) in ifaces {
            raw.extend_from_slice(&[9, 0x04, inum, 0, eps.len() as u8, cls, sub, proto, 0]);
            for &(addr, attr) in eps {
                raw.extend_from_slice(&[7, 0x05, addr, attr, 0x00, 0x02, 0x00]);
            }
        }
        let total = (raw.len() - 18) as u16;
        raw[20] = (total & 0xFF) as u8;
        raw[21] = (total >> 8) as u8;
        raw
    }

    #[test]
    fn parse_raw_descriptors_maskrom_loader_fastboot_rescue() {
        let raw_maskrom = make_raw_desc(
            0x2207, 0x350a, 0x0200,
            &[(0, 0xFF, 0x06, 0x05, &[(0x81, 0x02), (0x02, 0x02)])],
        );
        let d = parse_raw_descriptors(&raw_maskrom, None, None, None).unwrap();
        assert_eq!(d.mode, DeviceMode::Maskrom);
        assert_eq!(d.bcd_usb, 0x0200);
        assert_eq!(d.interfaces[0].ep_in, Some(0x81));
        assert_eq!(d.interfaces[0].ep_out, Some(0x02));

        let raw_loader = make_raw_desc(
            0x2207, 0x350a, 0x0201,
            &[(0, 0xFF, 0x06, 0x05, &[(0x81, 0x02), (0x02, 0x02)])],
        );
        let d = parse_raw_descriptors(&raw_loader, None, None, None).unwrap();
        assert_eq!(d.mode, DeviceMode::Loader);
        assert_eq!(d.bcd_usb, 0x0201);

        let raw_fb = make_raw_desc(
            0x2207, 0x0006, 0x0200,
            &[(0, 0xFF, 0x42, 0x03, &[(0x81, 0x02), (0x01, 0x02)])],
        );
        let d = parse_raw_descriptors(&raw_fb, None, None, None).unwrap();
        assert_eq!(d.mode, DeviceMode::Fastboot);

        let raw_mtp_adb_stock = make_raw_desc(
            0x2207, 0x0011, 0x0200,
            &[
                (0, 0x06, 0x01, 0x01, &[(0x81, 0x02), (0x01, 0x02), (0x83, 0x03)]),
                (1, 0xFF, 0x42, 0x01, &[(0x82, 0x02), (0x02, 0x02)]),
            ],
        );
        let d_stock = parse_raw_descriptors(&raw_mtp_adb_stock, Some("Youdao".into()), Some("Pen".into()), None).unwrap();
        assert_eq!(d_stock.mode, DeviceMode::StockAdb);

        let d_legacy_rescue = parse_raw_descriptors(
            &raw_mtp_adb_stock,
            Some("Rockchip_Rescue".into()),
            Some("Rockchip Generic Rescue".into()),
            Some("RK-LEGACY".into()),
        ).unwrap();
        assert_eq!(d_legacy_rescue.mode, DeviceMode::RescueMtpAdb);

        let raw_mtp_adb_rescue = make_raw_desc(
            0x2207, 0x0019, 0x0200,
            &[
                (0, 0x06, 0x01, 0x01, &[(0x81, 0x02), (0x01, 0x02), (0x83, 0x03)]),
                (1, 0xFF, 0x42, 0x01, &[(0x82, 0x02), (0x02, 0x02)]),
            ],
        );
        let d_rescue = parse_raw_descriptors(
            &raw_mtp_adb_rescue,
            Some("Rockchip_Rescue".into()),
            Some("Rockchip Generic Rescue".into()),
            Some("RK-123".into()),
        ).unwrap();
        assert_eq!(d_rescue.mode, DeviceMode::RescueMtpAdb);
        assert_eq!(d_rescue.interfaces[0].ep_in, Some(0x81));
        assert_eq!(d_rescue.interfaces[0].ep_out, Some(0x01));
        assert_eq!(d_rescue.interfaces[1].ep_in, Some(0x82));
        assert_eq!(d_rescue.interfaces[1].ep_out, Some(0x02));
        assert_eq!(d_rescue.serial.as_deref(), Some("RK-123"));
    }
}
