use super::{DeviceMode, UsbDeviceInfo, UsbHandle, UsbInterfaceDesc};
use std::collections::{HashMap, HashSet};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPROPKEY, DEVPROPTYPE,
};
use windows_sys::Win32::Devices::Usb::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegQueryValueExW, HKEY, KEY_READ, REG_MULTI_SZ, REG_SZ,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

// Standard USB Device Interface GUID registered by usbhub3 AND by Rockchip's rockusb.sys:
// {A5DCBF10-6530-11D2-901F-00C04FB951ED}
const GUID_DEVINTERFACE_USB_DEVICE: GUID = GUID {
    data1: 0xa5dcbf10,
    data2: 0x6530,
    data3: 0x11d2,
    data4: [0x90, 0x1f, 0x00, 0xc0, 0x4f, 0xb9, 0x51, 0xed],
};

// Standard WinUSB / Android ADB / Fastboot interface GUID (winusb.inf & android_winusb.inf):
// {F72FE0D4-CBCB-407D-8814-9ED673D0DD6B}
const GUID_DEVINTERFACE_ANDROID_USB: GUID = GUID {
    data1: 0xf72fe0d4,
    data2: 0xcbcb,
    data3: 0x407d,
    data4: [0x88, 0x14, 0x9e, 0xd6, 0x73, 0xd0, 0xdd, 0x6b],
};

// U-Boot mainline f_fastboot MS OS Extended Properties DeviceInterfaceGUID:
// {4866319A-F4D6-4374-93B9-DC2DEB361BA9}
const GUID_DEVINTERFACE_UBOOT_FASTBOOT: GUID = GUID {
    data1: 0x4866319a,
    data2: 0xf4d6,
    data3: 0x4374,
    data4: [0x93, 0xb9, 0xdc, 0x2d, 0xeb, 0x36, 0x1b, 0xa9],
};

// Verified rockusb.sys (v5.14 BulkUsb-derived) IOCTL codes:
pub const IOCTL_ROCKUSB_GET_CONFIG_DESCRIPTOR: u32 = 0x0022_0000;
pub const IOCTL_ROCKUSB_DEVICE_RESET: u32 = 0x0022_0004;
pub const IOCTL_ROCKUSB_DOWNLOAD_BOOT_471: u32 = 0x8000_A000;
pub const IOCTL_ROCKUSB_DOWNLOAD_BOOT_472: u32 = 0x8000_A004;
pub const IOCTL_ROCKUSB_RESET_ALL_PIPES: u32 = 0x8000_A008;

static WINUSB_PROBE_CACHE: OnceLock<Mutex<HashMap<String, UsbDeviceInfo>>> = OnceLock::new();

fn probe_cache() -> &'static Mutex<HashMap<String, UsbDeviceInfo>> {
    WINUSB_PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn parse_vid_pid(text: &str) -> Option<(u16, u16)> {
    let up = text.to_ascii_uppercase();
    let v_pos = up.find("VID_")?;
    let p_pos = up.find("PID_")?;
    let vid = u16::from_str_radix(up.get(v_pos + 4..v_pos + 8)?, 16).ok()?;
    let pid = u16::from_str_radix(up.get(p_pos + 4..p_pos + 8)?, 16).ok()?;
    Some((vid, pid))
}

fn parse_guid_braced(s: &str) -> Option<GUID> {
    let t = s.trim().trim_matches(|c| c == '{' || c == '}');
    let parts: Vec<&str> = t.split('-').collect();
    if parts.len() != 5
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }
    let data1 = u32::from_str_radix(parts[0], 16).ok()?;
    let data2 = u16::from_str_radix(parts[1], 16).ok()?;
    let data3 = u16::from_str_radix(parts[2], 16).ok()?;
    let p3 = u16::from_str_radix(parts[3], 16).ok()?;
    let p4 = u64::from_str_radix(parts[4], 16).ok()?;
    let p4b = p4.to_be_bytes();
    Some(GUID {
        data1,
        data2,
        data3,
        data4: [
            (p3 >> 8) as u8,
            (p3 & 0xFF) as u8,
            p4b[2],
            p4b[3],
            p4b[4],
            p4b[5],
            p4b[6],
            p4b[7],
        ],
    })
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn parse_rev_bcd(hardware_ids: &[String]) -> Option<u16> {
    for h in hardware_ids {
        let up = h.to_ascii_uppercase();
        if let Some(pos) = up.find("REV_") {
            if let Some(hex) = up.get(pos + 4..pos + 8) {
                if let Ok(v) = u16::from_str_radix(hex, 16) {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn parse_mi_iface_num(hardware_ids: &[String], instance_id: &str) -> Option<u8> {
    for s in hardware_ids
        .iter()
        .map(|s| s.as_str())
        .chain(std::iter::once(instance_id))
    {
        let up = s.to_ascii_uppercase();
        if let Some(pos) = up.find("&MI_") {
            if let Some(hex) = up.get(pos + 4..pos + 6) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn parse_compat_class_triple(compatible_ids: &[String]) -> Option<(u8, u8, u8)> {
    for c in compatible_ids {
        let up = c.to_ascii_uppercase();
        let Some(cp) = up.find("CLASS_") else { continue };
        let Some(sp) = up.find("&SUBCLASS_") else { continue };
        let Some(pp) = up.find("&PROT_") else { continue };
        let cls = u8::from_str_radix(up.get(cp + 6..cp + 8)?, 16).ok()?;
        let sub = u8::from_str_radix(up.get(sp + 10..sp + 12)?, 16).ok()?;
        let prot = u8::from_str_radix(up.get(pp + 6..pp + 8)?, 16).ok()?;
        return Some((cls, sub, prot));
    }
    None
}

#[derive(Clone)]
struct DevNodeEntry {
    dev_inst: u32,
    vid: u16,
    pid: u16,
    instance_id: String,
    service: String,
    bus_desc: Option<String>,
    parent_bus_desc: Option<String>,
    hardware_ids: Vec<String>,
    compatible_ids: Vec<String>,
    paths: Vec<String>,
}

fn read_reg_multi_sz(
    hdev: HDEVINFO,
    dev_info: &SP_DEVINFO_DATA,
    prop: SETUP_DI_REGISTRY_PROPERTY,
) -> Vec<String> {
    let mut reg_type = 0u32;
    let mut req_bytes = 0u32;
    unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            hdev,
            dev_info,
            prop,
            &mut reg_type,
            null_mut(),
            0,
            &mut req_bytes,
        );
    }
    if req_bytes < 4 {
        return Vec::new();
    }
    let mut buf = vec![0u16; (req_bytes as usize + 1) / 2];
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            hdev,
            dev_info,
            prop,
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            (buf.len() * 2) as u32,
            &mut req_bytes,
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    buf.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn read_reg_sz(
    hdev: HDEVINFO,
    dev_info: &SP_DEVINFO_DATA,
    prop: SETUP_DI_REGISTRY_PROPERTY,
) -> Option<String> {
    let mut reg_type = 0u32;
    let mut req_bytes = 0u32;
    unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            hdev,
            dev_info,
            prop,
            &mut reg_type,
            null_mut(),
            0,
            &mut req_bytes,
        );
    }
    if req_bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (req_bytes as usize + 1) / 2];
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            hdev,
            dev_info,
            prop,
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            (buf.len() * 2) as u32,
            &mut req_bytes,
        )
    };
    if ok == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn read_devprop_string(hdev: HDEVINFO, dev_info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut ptype: DEVPROPTYPE = 0;
    let mut req_bytes = 0u32;
    unsafe {
        SetupDiGetDevicePropertyW(
            hdev,
            dev_info,
            key,
            &mut ptype,
            null_mut(),
            0,
            &mut req_bytes,
            0,
        );
    }
    if req_bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (req_bytes as usize + 1) / 2];
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            hdev,
            dev_info,
            key,
            &mut ptype,
            buf.as_mut_ptr() as *mut u8,
            (buf.len() * 2) as u32,
            &mut req_bytes,
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn read_instance_id(hdev: HDEVINFO, dev_info: &SP_DEVINFO_DATA) -> String {
    let mut buf = [0u16; 512];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceInstanceIdW(hdev, dev_info, buf.as_mut_ptr(), buf.len() as u32, &mut req)
    };
    if ok == 0 {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn read_dev_reg_interface_guids(hdev: HDEVINFO, dev_info: &SP_DEVINFO_DATA) -> Vec<GUID> {
    let mut out = Vec::new();
    let hkey: HKEY = unsafe {
        SetupDiOpenDevRegKey(
            hdev,
            dev_info,
            DICS_FLAG_GLOBAL,
            0,
            DIREG_DEV,
            KEY_READ,
        )
    };
    if hkey == INVALID_HANDLE_VALUE as HKEY || hkey.is_null() {
        return out;
    }

    for val_name in ["DeviceInterfaceGUIDs", "DeviceInterfaceGUID"] {
        let wide_name: Vec<u16> = val_name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut vtype = 0u32;
        let mut cb = 0u32;
        if unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                null(),
                &mut vtype,
                null_mut(),
                &mut cb,
            )
        } == 0
            && cb >= 16
            && (vtype == REG_MULTI_SZ || vtype == REG_SZ)
        {
            let mut buf = vec![0u16; (cb as usize + 1) / 2];
            if unsafe {
                RegQueryValueExW(
                    hkey,
                    wide_name.as_ptr(),
                    null(),
                    &mut vtype,
                    buf.as_mut_ptr() as *mut u8,
                    &mut cb,
                )
            } == 0
            {
                for seg in buf.split(|&c| c == 0).filter(|s| !s.is_empty()) {
                    let s = String::from_utf16_lossy(seg);
                    if let Some(g) = parse_guid_braced(&s) {
                        if !out.iter().any(|x| guid_eq(x, &g)) {
                            out.push(g);
                        }
                    }
                }
            }
        }
    }

    unsafe {
        RegCloseKey(hkey);
    }
    out
}

fn extract_serial_from_instance_or_parent(instance_id: &str, dev_inst: u32) -> Option<String> {
    let check_inst = |inst_str: &str| -> Option<String> {
        let up = inst_str.to_ascii_uppercase();
        if up.contains("&MI_") {
            return None;
        }
        let tail = inst_str.rsplit('\\').next()?;
        if tail.is_empty() || tail.contains('&') {
            None
        } else {
            Some(tail.to_string())
        }
    };

    if let Some(s) = check_inst(instance_id) {
        return Some(s);
    }

    let mut parent_inst = 0u32;
    if unsafe { CM_Get_Parent(&mut parent_inst, dev_inst, 0) } == 0 && parent_inst != 0 {
        let mut buf = [0u16; 512];
        if unsafe { CM_Get_Device_IDW(parent_inst, buf.as_mut_ptr(), buf.len() as u32, 0) } == 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let parent_id = String::from_utf16_lossy(&buf[..end]);
            if let Some(s) = check_inst(&parent_id) {
                return Some(s);
            }
        }
    }
    None
}

fn collect_usb_devnodes() -> Vec<DevNodeEntry> {
    let mut by_inst: HashMap<u32, DevNodeEntry> = HashMap::new();
    let mut bus_desc_by_inst: HashMap<u32, String> = HashMap::new();
    let mut order: Vec<u32> = Vec::new();
    let mut guids: Vec<GUID> = Vec::new();

    let push_guid = |list: &mut Vec<GUID>, g: GUID| {
        if !list.iter().any(|x| guid_eq(x, &g)) {
            list.push(g);
        }
    };

    // Pass 1: Enumerate all present USB devnodes to capture exact Service, HardwareIDs,
    // BusReportedDeviceDesc, and any per-device WinUSB/Zadig DeviceInterfaceGUID(s).
    let usb_enum: Vec<u16> = "USB".encode_utf16().chain(std::iter::once(0)).collect();
    let hdev_all = unsafe {
        SetupDiGetClassDevsW(
            null(),
            usb_enum.as_ptr(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        )
    };
    if hdev_all != INVALID_HANDLE_VALUE as HDEVINFO {
        let mut idx = 0u32;
        loop {
            let mut dev_info: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            dev_info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if unsafe { SetupDiEnumDeviceInfo(hdev_all, idx, &mut dev_info) } == 0 {
                break;
            }
            idx += 1;

            let instance_id = read_instance_id(hdev_all, &dev_info);
            let hardware_ids = read_reg_multi_sz(hdev_all, &dev_info, SPDRP_HARDWAREID);
            let compatible_ids = read_reg_multi_sz(hdev_all, &dev_info, SPDRP_COMPATIBLEIDS);
            let vid_pid = parse_vid_pid(&instance_id)
                .or_else(|| hardware_ids.iter().find_map(|h| parse_vid_pid(h)));
            let Some((vid, pid)) = vid_pid else { continue };

            let bus_desc =
                read_devprop_string(hdev_all, &dev_info, &DEVPKEY_Device_BusReportedDeviceDesc);
            if let Some(bd) = &bus_desc {
                bus_desc_by_inst.insert(dev_info.DevInst, bd.clone());
            }

            let is_adb_or_fb = matches!(
                parse_compat_class_triple(&compatible_ids),
                Some((0xFF, 0x42, 0x01 | 0x03))
            );
            if vid != 0x2207 && vid != 0x18d1 && !is_adb_or_fb {
                continue;
            }

            for g in read_dev_reg_interface_guids(hdev_all, &dev_info) {
                if !guid_eq(&g, &GUID_DEVINTERFACE_USB_DEVICE) {
                    push_guid(&mut guids, g);
                }
            }

            let service = read_reg_sz(hdev_all, &dev_info, SPDRP_SERVICE).unwrap_or_default();
            order.push(dev_info.DevInst);
            by_inst.insert(
                dev_info.DevInst,
                DevNodeEntry {
                    dev_inst: dev_info.DevInst,
                    vid,
                    pid,
                    instance_id,
                    service,
                    bus_desc,
                    parent_bus_desc: None,
                    hardware_ids,
                    compatible_ids,
                    paths: Vec::new(),
                },
            );
        }
        unsafe { SetupDiDestroyDeviceInfoList(hdev_all) };
    }

    // Link composite children (e.g. MI_01 ADB) with parent's BusReportedDeviceDesc
    let parent_lookup: Vec<(u32, Option<String>)> = order
        .iter()
        .map(|&inst| {
            let mut parent = 0u32;
            let pdesc = if unsafe { CM_Get_Parent(&mut parent, inst, 0) } == 0 {
                bus_desc_by_inst.get(&parent).cloned()
            } else {
                None
            };
            (inst, pdesc)
        })
        .collect();
    for (inst, pdesc) in parent_lookup {
        if let Some(node) = by_inst.get_mut(&inst) {
            node.parent_bus_desc = pdesc;
        }
    }

    // Prioritize specific function interface GUIDs ahead of raw GUID_DEVINTERFACE_USB_DEVICE
    push_guid(&mut guids, GUID_DEVINTERFACE_UBOOT_FASTBOOT);
    push_guid(&mut guids, GUID_DEVINTERFACE_ANDROID_USB);
    push_guid(&mut guids, GUID_DEVINTERFACE_USB_DEVICE);

    // Pass 2: Resolve active symbolic link DevicePaths for each interface GUID
    for guid in &guids {
        let hdev = unsafe {
            SetupDiGetClassDevsW(
                guid,
                null(),
                null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if hdev == INVALID_HANDLE_VALUE as HDEVINFO {
            continue;
        }

        let mut idx = 0u32;
        loop {
            let mut ifdata: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
            ifdata.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if unsafe { SetupDiEnumDeviceInterfaces(hdev, null(), guid, idx, &mut ifdata) } == 0 {
                break;
            }
            idx += 1;

            let mut req_len = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &ifdata,
                    null_mut(),
                    0,
                    &mut req_len,
                    null_mut(),
                );
            }
            if req_len < 6 {
                continue;
            }

            let mut buf = vec![0u8; req_len as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            let mut dev_info: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            dev_info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            unsafe {
                (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            }
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &ifdata,
                    detail,
                    req_len,
                    null_mut(),
                    &mut dev_info,
                )
            } == 0
            {
                continue;
            }

            let wstr_ptr = unsafe { (*detail).DevicePath.as_ptr() };
            let mut len = 0usize;
            let path = unsafe {
                while *wstr_ptr.add(len) != 0 {
                    len += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(wstr_ptr, len))
            };

            if let Some(node) = by_inst.get_mut(&dev_info.DevInst) {
                if !node.paths.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
                    node.paths.push(path);
                }
            } else if let Some((vid, pid)) = parse_vid_pid(&path) {
                if vid == 0x2207 || vid == 0x18d1 {
                    let instance_id = read_instance_id(hdev, &dev_info);
                    let hardware_ids = read_reg_multi_sz(hdev, &dev_info, SPDRP_HARDWAREID);
                    let compatible_ids = read_reg_multi_sz(hdev, &dev_info, SPDRP_COMPATIBLEIDS);
                    let service = read_reg_sz(hdev, &dev_info, SPDRP_SERVICE).unwrap_or_default();
                    let bus_desc = read_devprop_string(
                        hdev,
                        &dev_info,
                        &DEVPKEY_Device_BusReportedDeviceDesc,
                    );
                    order.push(dev_info.DevInst);
                    by_inst.insert(
                        dev_info.DevInst,
                        DevNodeEntry {
                            dev_inst: dev_info.DevInst,
                            vid,
                            pid,
                            instance_id,
                            service,
                            bus_desc,
                            parent_bus_desc: None,
                            hardware_ids,
                            compatible_ids,
                            paths: vec![path],
                        },
                    );
                }
            }
        }

        unsafe { SetupDiDestroyDeviceInfoList(hdev) };
    }

    order
        .into_iter()
        .filter_map(|inst| by_inst.remove(&inst))
        .filter(|n| !n.paths.is_empty())
        .collect()
}

fn read_winusb_string(wh: WINUSB_INTERFACE_HANDLE, index: u8, lang_id: u16) -> Option<String> {
    if index == 0 {
        return None;
    }
    let mut buf = [0u8; 256];
    let mut transferred = 0u32;
    let ok = unsafe {
        WinUsb_GetDescriptor(
            wh,
            USB_STRING_DESCRIPTOR_TYPE as u8,
            index,
            lang_id,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut transferred,
        )
    };
    if ok == 0 || transferred < 4 {
        return None;
    }
    let b_len = (buf[0] as usize).min(transferred as usize);
    if b_len < 4 || buf[1] != USB_STRING_DESCRIPTOR_TYPE as u8 {
        return None;
    }
    let u16_cnt = (b_len - 2) / 2;
    let mut chars = Vec::with_capacity(u16_cnt);
    for i in 0..u16_cnt {
        let ch = u16::from_le_bytes([buf[2 + i * 2], buf[3 + i * 2]]);
        if ch == 0 {
            break;
        }
        chars.push(ch);
    }
    let s = String::from_utf16_lossy(&chars).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn query_winusb_single_iface(wh: WINUSB_INTERFACE_HANDLE) -> Option<UsbInterfaceDesc> {
    let mut iface_desc: USB_INTERFACE_DESCRIPTOR = unsafe { std::mem::zeroed() };
    if unsafe { WinUsb_QueryInterfaceSettings(wh, 0, &mut iface_desc) } == 0 {
        return None;
    }
    let mut ep_in = None;
    let mut ep_out = None;
    for i in 0..iface_desc.bNumEndpoints {
        let mut pipe: WINUSB_PIPE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { WinUsb_QueryPipe(wh, 0, i, &mut pipe) } != 0
            && pipe.PipeType == UsbdPipeTypeBulk
        {
            if (pipe.PipeId & 0x80) != 0 && ep_in.is_none() {
                ep_in = Some(pipe.PipeId);
            } else if (pipe.PipeId & 0x80) == 0 && ep_out.is_none() {
                ep_out = Some(pipe.PipeId);
            }
        }
    }
    Some(UsbInterfaceDesc {
        iface_num: iface_desc.bInterfaceNumber,
        class: iface_desc.bInterfaceClass,
        subclass: iface_desc.bInterfaceSubClass,
        protocol: iface_desc.bInterfaceProtocol,
        num_endpoints: iface_desc.bNumEndpoints,
        ep_in,
        ep_out,
    })
}

fn parse_config_descriptor_ifaces(wh: WINUSB_INTERFACE_HANDLE) -> Vec<UsbInterfaceDesc> {
    let mut hdr = [0u8; 9];
    let mut got = 0u32;
    if unsafe {
        WinUsb_GetDescriptor(
            wh,
            USB_CONFIGURATION_DESCRIPTOR_TYPE as u8,
            0,
            0,
            hdr.as_mut_ptr(),
            hdr.len() as u32,
            &mut got,
        )
    } == 0
        || got < 9
    {
        return Vec::new();
    }
    let total_len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
    if !(9..=4096).contains(&total_len) {
        return Vec::new();
    }
    let mut raw = vec![0u8; total_len];
    if unsafe {
        WinUsb_GetDescriptor(
            wh,
            USB_CONFIGURATION_DESCRIPTOR_TYPE as u8,
            0,
            0,
            raw.as_mut_ptr(),
            raw.len() as u32,
            &mut got,
        )
    } == 0
    {
        return Vec::new();
    }
    let n = (got as usize).min(raw.len());
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 2 <= n {
        let dlen = raw[pos] as usize;
        let dtype = raw[pos + 1];
        if dlen < 2 || pos + dlen > n {
            break;
        }
        if dtype == USB_INTERFACE_DESCRIPTOR_TYPE as u8 && dlen >= 9 {
            let alt = raw[pos + 3];
            if alt == 0 {
                out.push(UsbInterfaceDesc {
                    iface_num: raw[pos + 2],
                    num_endpoints: raw[pos + 4],
                    class: raw[pos + 5],
                    subclass: raw[pos + 6],
                    protocol: raw[pos + 7],
                    ep_in: None,
                    ep_out: None,
                });
            }
        }
        pos += dlen;
    }
    out
}

fn try_open_winusb_probe(path: &str, node: &DevNodeEntry) -> Option<UsbDeviceInfo> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let fh = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE | GENERIC_READ,
            FILE_SHARE_WRITE | FILE_SHARE_READ,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    };
    if fh == INVALID_HANDLE_VALUE {
        return None;
    }

    let mut wh: WINUSB_INTERFACE_HANDLE = null_mut();
    if unsafe { WinUsb_Initialize(fh, &mut wh) } == 0 {
        unsafe { CloseHandle(fh) };
        return None;
    }

    let mut dev_desc: USB_DEVICE_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut desc_len = 0u32;
    let has_dev_desc = unsafe {
        WinUsb_GetDescriptor(
            wh,
            USB_DEVICE_DESCRIPTOR_TYPE as u8,
            0,
            0,
            &mut dev_desc as *mut _ as *mut u8,
            std::mem::size_of::<USB_DEVICE_DESCRIPTOR>() as u32,
            &mut desc_len,
        )
    } != 0
        && desc_len >= 18;

    let bcd_usb = if has_dev_desc { dev_desc.bcdUSB } else { 0x0200 };

    // Determine primary string language ID (default 0x0409 English US)
    let mut lang_id = 0x0409u16;
    let mut lang_buf = [0u8; 32];
    let mut lang_got = 0u32;
    if unsafe {
        WinUsb_GetDescriptor(
            wh,
            USB_STRING_DESCRIPTOR_TYPE as u8,
            0,
            0,
            lang_buf.as_mut_ptr(),
            lang_buf.len() as u32,
            &mut lang_got,
        )
    } != 0
        && lang_got >= 4
        && lang_buf[0] >= 4
    {
        lang_id = u16::from_le_bytes([lang_buf[2], lang_buf[3]]);
    }

    let manufacturer = if has_dev_desc {
        read_winusb_string(wh, dev_desc.iManufacturer, lang_id)
    } else {
        None
    };
    let raw_prod = if has_dev_desc {
        read_winusb_string(wh, dev_desc.iProduct, lang_id)
    } else {
        None
    };
    // On composite USB devices, usbccgp often substitutes the child iInterface ("ADB Interface")
    // for iProduct; prefer the parent composite device's BusReportedDeviceDesc when available.
    let product = if raw_prod.as_deref() == Some("ADB Interface") && node.parent_bus_desc.is_some() {
        node.parent_bus_desc.clone()
    } else {
        raw_prod
            .or_else(|| node.parent_bus_desc.clone())
            .or_else(|| node.bus_desc.clone())
    };

    let serial = if has_dev_desc {
        read_winusb_string(wh, dev_desc.iSerialNumber, lang_id)
    } else {
        None
    }
    .or_else(|| extract_serial_from_instance_or_parent(&node.instance_id, node.dev_inst));

    let mut winusb_ifaces = Vec::new();
    if let Some(primary) = query_winusb_single_iface(wh) {
        winusb_ifaces.push(primary);
    }
    for assoc_idx in 0..4u8 {
        let mut assoc_wh: WINUSB_INTERFACE_HANDLE = null_mut();
        if unsafe { WinUsb_GetAssociatedInterface(wh, assoc_idx, &mut assoc_wh) } == 0 {
            break;
        }
        if let Some(desc) = query_winusb_single_iface(assoc_wh) {
            winusb_ifaces.push(desc);
        }
        unsafe { WinUsb_Free(assoc_wh) };
    }

    let cfg_ifaces = parse_config_descriptor_ifaces(wh);

    unsafe {
        WinUsb_Free(wh);
        CloseHandle(fh);
    }

    if winusb_ifaces.is_empty() {
        return None;
    }

    let classify_set = if cfg_ifaces.is_empty() {
        &winusb_ifaces
    } else {
        &cfg_ifaces
    };

    let mut mode = super::classify_rockchip_device(node.vid, node.pid, bcd_usb, classify_set)?;
    let is_rescue_ident = manufacturer.as_deref() == Some("Rockchip_Rescue")
        || product.as_deref().unwrap_or("").contains("Rescue");
    if mode == DeviceMode::RescueMtpAdb && !is_rescue_ident {
        mode = DeviceMode::StockAdb;
    } else if mode == DeviceMode::StockAdb && node.vid == 0x2207 && is_rescue_ident {
        mode = DeviceMode::RescueMtpAdb;
    }

    Some(UsbDeviceInfo {
        vid: node.vid,
        pid: node.pid,
        bcd_usb,
        mode,
        product,
        serial,
        bus_num: 0,
        dev_addr: 0,
        sysfs_path: format!("winusb:{path}"),
        interfaces: winusb_ifaces,
    })
}

fn fallback_pnp_winusb_info(node: &DevNodeEntry) -> Option<UsbDeviceInfo> {
    // Prefer a real WinUSB function DeviceInterfaceGUID symlink over usbhub3's raw USB_DEVICE GUID
    // so we never report a still-installing Fastboot node before its WinUSB interface path exists.
    let path = node.paths.iter().find(|p| {
        !p.to_ascii_lowercase()
            .contains("{a5dcbf10-6530-11d2-901f-00c04fb951ed}")
    })?;
    let iface_num = parse_mi_iface_num(&node.hardware_ids, &node.instance_id).unwrap_or(0);
    let (class, subclass, protocol) =
        parse_compat_class_triple(&node.compatible_ids).unwrap_or((0xFF, 0x00, 0x00));
    let iface = UsbInterfaceDesc {
        iface_num,
        class,
        subclass,
        protocol,
        num_endpoints: 2,
        ep_in: None,
        ep_out: None,
    };
    let rev = parse_rev_bcd(&node.hardware_ids);
    let bcd_usb = if rev.is_some() && rev != Some(0x0100) {
        0x0201
    } else {
        0x0200
    };
    let mut mode =
        super::classify_rockchip_device(node.vid, node.pid, bcd_usb, std::slice::from_ref(&iface))?;
    let product = node
        .parent_bus_desc
        .clone()
        .or_else(|| node.bus_desc.clone());
    let serial = extract_serial_from_instance_or_parent(&node.instance_id, node.dev_inst);
    if mode == DeviceMode::StockAdb
        && node.vid == 0x2207
        && (product.as_deref().unwrap_or("").contains("Rescue")
            || serial.as_deref().unwrap_or("").starts_with("RK-RESCUE"))
    {
        mode = DeviceMode::RescueMtpAdb;
    }

    Some(UsbDeviceInfo {
        vid: node.vid,
        pid: node.pid,
        bcd_usb,
        mode,
        product,
        serial,
        bus_num: 0,
        dev_addr: 0,
        sysfs_path: format!("winusb:{path}"),
        interfaces: vec![iface],
    })
}

pub fn enumerate_devices() -> Result<Vec<UsbDeviceInfo>, String> {
    let nodes = collect_usb_devnodes();
    let mut out = Vec::new();
    let mut active_cache_keys = HashSet::new();

    for node in nodes {
        let svc_up = node.service.to_ascii_uppercase();
        // Composite parent (usbccgp) and WPD MTP interface (WUDFRd / WUDFWpdMtp) are handled via sibling WinUSB interface
        if svc_up == "USBCCGP" || svc_up.starts_with("WUDF") {
            continue;
        }

        if svc_up == "ROCKUSB" {
            let Some(path) = node.paths.first() else { continue };
            let serial = extract_serial_from_instance_or_parent(&node.instance_id, node.dev_inst);
            let rev = parse_rev_bcd(&node.hardware_ids);
            let is_loader_desc = node
                .bus_desc
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("download gadget");

            let mode = if is_loader_desc {
                DeviceMode::Loader
            } else if rev == Some(0x0100) {
                DeviceMode::Maskrom
            } else if rev.is_some() {
                DeviceMode::Loader
            } else if serial.is_none() {
                DeviceMode::Maskrom
            } else {
                DeviceMode::Loader
            };

            let iface = UsbInterfaceDesc {
                iface_num: 0,
                class: 0xFF,
                subclass: 0x06,
                protocol: 0x05,
                num_endpoints: 2,
                ep_in: Some(0x81),
                ep_out: Some(0x02),
            };
            out.push(UsbDeviceInfo {
                vid: node.vid,
                pid: node.pid,
                bcd_usb: if mode == DeviceMode::Maskrom {
                    0x0200
                } else {
                    0x0201
                },
                mode,
                product: node
                    .bus_desc
                    .clone()
                    .or_else(|| Some("Rockusb Device".into())),
                serial,
                bus_num: 0,
                dev_addr: 0,
                sysfs_path: format!("rockusb:{path}"),
                interfaces: vec![iface],
            });
            continue;
        }

        let cache_key = format!(
            "{}|{}",
            node.instance_id,
            node.hardware_ids.first().cloned().unwrap_or_default()
        );
        active_cache_keys.insert(cache_key.clone());

        if let Ok(guard) = probe_cache().lock() {
            if let Some(cached) = guard.get(&cache_key) {
                out.push(cached.clone());
                continue;
            }
        }

        let mut probed = None;
        for path in &node.paths {
            if let Some(info) = try_open_winusb_probe(path, &node) {
                probed = Some(info);
                break;
            }
        }

        if let Some(info) = probed {
            if let Ok(mut guard) = probe_cache().lock() {
                guard.insert(cache_key, info.clone());
            }
            out.push(info);
        } else if svc_up == "WINUSB" {
            // If an external tool (e.g. adb.exe server) currently holds the WinUSB handle open,
            // report PnP-derived status without caching so WinUSB descriptor probe retries when free.
            if let Some(info) = fallback_pnp_winusb_info(&node) {
                out.push(info);
            }
        }
    }

    if let Ok(mut guard) = probe_cache().lock() {
        guard.retain(|k, _| active_cache_keys.contains(k));
    }

    Ok(out)
}

struct WinUsbIfacePipes {
    iface_num: u8,
    wh: WINUSB_INTERFACE_HANDLE,
    is_assoc: bool,
    ep_in: Option<u8>,
    ep_out: Option<u8>,
}

pub struct WinUsbHandle {
    file: HANDLE,
    winusb: WINUSB_INTERFACE_HANDLE,
    ifaces: Vec<WinUsbIfacePipes>,
}

impl Drop for WinUsbHandle {
    fn drop(&mut self) {
        unsafe {
            for item in &self.ifaces {
                if item.is_assoc && !item.wh.is_null() {
                    WinUsb_Free(item.wh);
                }
            }
            if !self.winusb.is_null() {
                WinUsb_Free(self.winusb);
            }
            if self.file != INVALID_HANDLE_VALUE {
                CloseHandle(self.file);
            }
        }
    }
}

pub struct RockusbDriverHandle {
    base_path: String,
    file_ctrl: HANDLE,
    file_in: HANDLE,
    file_out: HANDLE,
}

impl Drop for RockusbDriverHandle {
    fn drop(&mut self) {
        unsafe {
            if self.file_in != INVALID_HANDLE_VALUE {
                CloseHandle(self.file_in);
            }
            if self.file_out != INVALID_HANDLE_VALUE {
                CloseHandle(self.file_out);
            }
            if self.file_ctrl != INVALID_HANDLE_VALUE {
                CloseHandle(self.file_ctrl);
            }
        }
    }
}

impl RockusbDriverHandle {
    fn open_pipe_handle(path: &str) -> Result<HANDLE, String> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let fh = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE | GENERIC_READ,
                FILE_SHARE_WRITE | FILE_SHARE_READ,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if fh == INVALID_HANDLE_VALUE {
            Err(format!(
                "CreateFileW({path}) failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(fh)
        }
    }

    fn ensure_in_pipe(&mut self) -> Result<HANDLE, String> {
        if self.file_in == INVALID_HANDLE_VALUE {
            // In rockusb.sys sub_1400041E4: "\\PIPE0" selects the first Bulk IN pipe (EndpointAddress & 0x80 != 0)
            let p = format!("{}\\PIPE0", self.base_path);
            self.file_in = Self::open_pipe_handle(&p)?;
        }
        Ok(self.file_in)
    }

    fn ensure_out_pipe(&mut self) -> Result<HANDLE, String> {
        if self.file_out == INVALID_HANDLE_VALUE {
            // In rockusb.sys sub_1400041E4: "\\PIPE1" selects the first Bulk OUT pipe (EndpointAddress & 0x80 == 0)
            let p = format!("{}\\PIPE1", self.base_path);
            self.file_out = Self::open_pipe_handle(&p)?;
        }
        Ok(self.file_out)
    }

    fn reset_all_pipes(&self) {
        let mut ret = 0u32;
        unsafe {
            DeviceIoControl(
                self.file_ctrl,
                IOCTL_ROCKUSB_RESET_ALL_PIPES,
                null(),
                0,
                null_mut(),
                0,
                &mut ret,
                null_mut(),
            );
        }
    }
}

pub fn open_device(dev: &UsbDeviceInfo) -> Result<Box<dyn UsbHandle>, String> {
    if let Some(path) = dev.sysfs_path.strip_prefix("rockusb:") {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut last_err = None;
        for attempt in 0..15 {
            let fh = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_WRITE | GENERIC_READ,
                    FILE_SHARE_WRITE | FILE_SHARE_READ,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if fh != INVALID_HANDLE_VALUE {
                return Ok(Box::new(RockusbDriverHandle {
                    base_path: path.to_string(),
                    file_ctrl: fh,
                    file_in: INVALID_HANDLE_VALUE,
                    file_out: INVALID_HANDLE_VALUE,
                }));
            }
            last_err = Some(std::io::Error::last_os_error());
            if attempt < 14 {
                thread::sleep(Duration::from_millis(100));
            }
        }
        return Err(format!(
            "CreateFileW rockusb failed: {}",
            last_err.unwrap()
        ));
    }

    let path = dev
        .sysfs_path
        .strip_prefix("winusb:")
        .unwrap_or(&dev.sysfs_path);
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut last_err = String::new();

    for attempt in 0..15 {
        let fh = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE | GENERIC_READ,
                FILE_SHARE_WRITE | FILE_SHARE_READ,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if fh == INVALID_HANDLE_VALUE {
            last_err = format!("CreateFileW winusb failed: {}", std::io::Error::last_os_error());
            if attempt < 14 {
                thread::sleep(Duration::from_millis(100));
            }
            continue;
        }

        let mut wh: WINUSB_INTERFACE_HANDLE = null_mut();
        if unsafe { WinUsb_Initialize(fh, &mut wh) } == 0 {
            last_err = format!(
                "WinUsb_Initialize failed: {}",
                std::io::Error::last_os_error()
            );
            unsafe { CloseHandle(fh) };
            if attempt < 14 {
                thread::sleep(Duration::from_millis(100));
            }
            continue;
        }

        let mut ifaces = Vec::new();
        if let Some(desc) = query_winusb_single_iface(wh) {
            ifaces.push(WinUsbIfacePipes {
                iface_num: desc.iface_num,
                wh,
                is_assoc: false,
                ep_in: desc.ep_in,
                ep_out: desc.ep_out,
            });
        }
        for assoc_idx in 0..4u8 {
            let mut assoc_wh: WINUSB_INTERFACE_HANDLE = null_mut();
            if unsafe { WinUsb_GetAssociatedInterface(wh, assoc_idx, &mut assoc_wh) } == 0 {
                break;
            }
            if let Some(desc) = query_winusb_single_iface(assoc_wh) {
                ifaces.push(WinUsbIfacePipes {
                    iface_num: desc.iface_num,
                    wh: assoc_wh,
                    is_assoc: true,
                    ep_in: desc.ep_in,
                    ep_out: desc.ep_out,
                });
            } else {
                unsafe { WinUsb_Free(assoc_wh) };
            }
        }

        return Ok(Box::new(WinUsbHandle {
            file: fh,
            winusb: wh,
            ifaces,
        }));
    }

    Err(last_err)
}

impl WinUsbHandle {
    fn handle_for_ep(&self, ep: u8) -> WINUSB_INTERFACE_HANDLE {
        for item in &self.ifaces {
            if item.ep_in == Some(ep) || item.ep_out == Some(ep) {
                return item.wh;
            }
        }
        self.winusb
    }

    fn set_timeout(wh: WINUSB_INTERFACE_HANDLE, pipe_id: u8, timeout_ms: u32) {
        let t = timeout_ms.max(500);
        unsafe {
            WinUsb_SetPipePolicy(
                wh,
                pipe_id,
                PIPE_TRANSFER_TIMEOUT,
                std::mem::size_of::<u32>() as u32,
                &t as *const u32 as *const _,
            );
        }
    }
}

impl UsbHandle for WinUsbHandle {
    fn claim_interface(&mut self, _iface: u8, _detach_driver: bool) -> Result<(), String> {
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
        Self::set_timeout(self.winusb, 0x00, timeout_ms);
        let setup = WINUSB_SETUP_PACKET {
            RequestType: bm_request_type,
            Request: b_request,
            Value: w_value,
            Index: w_index,
            Length: data.len() as u16,
        };
        let mut buf = data.to_vec();
        let mut xfer = 0u32;
        let ok = unsafe {
            WinUsb_ControlTransfer(
                self.winusb,
                setup,
                if buf.is_empty() {
                    null_mut()
                } else {
                    buf.as_mut_ptr()
                },
                buf.len() as u32,
                &mut xfer,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(format!(
                "WinUsb_ControlTransfer failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(xfer as usize)
        }
    }

    fn bulk_write(&mut self, ep: u8, data: &[u8], timeout_ms: u32) -> Result<usize, String> {
        let wh = self.handle_for_ep(ep);
        Self::set_timeout(wh, ep, timeout_ms);
        let mut xfer = 0u32;
        let ok = unsafe {
            WinUsb_WritePipe(
                wh,
                ep,
                if data.is_empty() {
                    null()
                } else {
                    data.as_ptr()
                },
                data.len() as u32,
                &mut xfer,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(format!(
                "WinUsb_WritePipe(0x{ep:02x}) failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(xfer as usize)
        }
    }

    fn bulk_read(&mut self, ep: u8, buf: &mut [u8], timeout_ms: u32) -> Result<usize, String> {
        let wh = self.handle_for_ep(ep);
        Self::set_timeout(wh, ep, timeout_ms);
        let mut xfer = 0u32;
        let ok = unsafe {
            WinUsb_ReadPipe(
                wh,
                ep,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut xfer,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(format!(
                "WinUsb_ReadPipe(0x{ep:02x}) failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(xfer as usize)
        }
    }

    fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
        if let Some(found) = self.ifaces.iter().find(|x| x.iface_num == iface) {
            return Some((found.ep_in?, found.ep_out?));
        }
        // If a single-interface child PDO has bInterfaceNumber != 0 (e.g. composite MI_01),
        // fall back cleanly when caller asks for interface 0 and only one WinUSB interface exists.
        if iface == 0 && self.ifaces.len() == 1 {
            let only = &self.ifaces[0];
            return Some((only.ep_in?, only.ep_out?));
        }
        None
    }
}

impl UsbHandle for RockusbDriverHandle {
    fn claim_interface(&mut self, _iface: u8, _detach_driver: bool) -> Result<(), String> {
        Ok(())
    }

    fn control_out(
        &mut self,
        _bm_request_type: u8,
        _b_request: u8,
        _w_value: u16,
        w_index: u16,
        data: &[u8],
        _timeout_ms: u32,
    ) -> Result<usize, String> {
        let ioctl = match w_index {
            0x0471 => IOCTL_ROCKUSB_DOWNLOAD_BOOT_471,
            0x0472 => IOCTL_ROCKUSB_DOWNLOAD_BOOT_472,
            _ => {
                return Err(format!(
                    "Unsupported rockusb.sys control wIndex=0x{w_index:04x}"
                ))
            }
        };
        let mut bytes_ret = 0u32;
        let mut buf = data.to_vec();
        let ok = unsafe {
            DeviceIoControl(
                self.file_ctrl,
                ioctl,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                null_mut(),
                0,
                &mut bytes_ret,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(format!(
                "rockusb.sys DeviceIoControl(0x{ioctl:x}) failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(data.len())
        }
    }

    fn bulk_write(&mut self, _ep: u8, data: &[u8], _timeout_ms: u32) -> Result<usize, String> {
        let fh = self.ensure_out_pipe()?;
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                fh,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            self.reset_all_pipes();
            Err(format!("rockusb.sys WriteFile failed: {err}"))
        } else {
            Ok(written as usize)
        }
    }

    fn bulk_read(&mut self, _ep: u8, buf: &mut [u8], _timeout_ms: u32) -> Result<usize, String> {
        let fh = self.ensure_in_pipe()?;
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                fh,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            self.reset_all_pipes();
            Err(format!("rockusb.sys ReadFile failed: {err}"))
        } else {
            Ok(read as usize)
        }
    }

    fn endpoints(&self, _iface: u8) -> Option<(u8, u8)> {
        Some((0x81, 0x02))
    }

    fn is_rockusb_driver(&self) -> bool {
        true
    }

    fn rockusb_ioctl(&mut self, code: u32, buf: &mut [u8]) -> Result<usize, String> {
        let mut ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                self.file_ctrl,
                code,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut ret,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(format!(
                "rockusb.sys IOCTL 0x{code:x} failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(ret as usize)
        }
    }
}
