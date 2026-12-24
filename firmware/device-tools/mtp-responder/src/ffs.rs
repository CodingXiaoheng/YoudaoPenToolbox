use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

const FUNCTIONFS_DESCRIPTORS_MAGIC_V2: u32 = 3;
const FUNCTIONFS_STRINGS_MAGIC: u32 = 2;

const FUNCTIONFS_HAS_FS_DESC: u32 = 1;
const FUNCTIONFS_HAS_HS_DESC: u32 = 2;
const FUNCTIONFS_HAS_MS_OS_DESC: u32 = 8;

const USB_DT_INTERFACE: u8 = 0x04;
const USB_DT_ENDPOINT: u8 = 0x05;

const USB_CLASS_STILL_IMAGE: u8 = 0x06;
const USB_SUBCLASS_MTP: u8 = 0x01;
const USB_PROTOCOL_MTP: u8 = 0x01;

const USB_ENDPOINT_XFER_BULK: u8 = 0x02;
const USB_ENDPOINT_XFER_INT: u8 = 0x03;

// FunctionFS event types
const FUNCTIONFS_BIND: u8 = 0;
const FUNCTIONFS_UNBIND: u8 = 1;
const FUNCTIONFS_ENABLE: u8 = 2;
const FUNCTIONFS_DISABLE: u8 = 3;
const FUNCTIONFS_SETUP: u8 = 4;
const FUNCTIONFS_SUSPEND: u8 = 5;
const FUNCTIONFS_RESUME: u8 = 6;

// MTP USB Class Requests
const MTP_REQ_CANCEL: u8 = 0x64;
const MTP_REQ_GET_EXT_EVENT_DATA: u8 = 0x65;
const MTP_REQ_RESET: u8 = 0x66;
const MTP_REQ_GET_DEVICE_STATUS: u8 = 0x67;

#[allow(dead_code)]
pub struct FfsEndpoints {
    pub ep_in: File,
    pub ep_out: File,
    pub ep_intr: File,
    pub active: Arc<AtomicBool>,
}

fn push_interface_desc(buf: &mut Vec<u8>) {
    buf.extend_from_slice(&[
        9,                     // bLength
        USB_DT_INTERFACE,      // bDescriptorType
        0,                     // bInterfaceNumber
        0,                     // bAlternateSetting
        3,                     // bNumEndpoints
        USB_CLASS_STILL_IMAGE, // bInterfaceClass
        USB_SUBCLASS_MTP,      // bInterfaceSubClass
        USB_PROTOCOL_MTP,      // bInterfaceProtocol
        1,                     // iInterface
    ]);
}

fn push_endpoint_desc(buf: &mut Vec<u8>, addr: u8, attrs: u8, max_pkt: u16, interval: u8) {
    let mp = max_pkt.to_le_bytes();
    buf.extend_from_slice(&[
        7,               // bLength
        USB_DT_ENDPOINT, // bDescriptorType
        addr,            // bEndpointAddress
        attrs,           // bmAttributes
        mp[0],
        mp[1],    // wMaxPacketSize
        interval, // bInterval
    ]);
}

pub fn build_descriptors_v2() -> Vec<u8> {
    let mut fs_descs = Vec::new();
    push_interface_desc(&mut fs_descs);
    push_endpoint_desc(&mut fs_descs, 0x81, USB_ENDPOINT_XFER_BULK, 64, 0);
    push_endpoint_desc(&mut fs_descs, 0x02, USB_ENDPOINT_XFER_BULK, 64, 0);
    push_endpoint_desc(&mut fs_descs, 0x83, USB_ENDPOINT_XFER_INT, 28, 6);

    let mut hs_descs = Vec::new();
    push_interface_desc(&mut hs_descs);
    push_endpoint_desc(&mut hs_descs, 0x81, USB_ENDPOINT_XFER_BULK, 512, 0);
    push_endpoint_desc(&mut hs_descs, 0x02, USB_ENDPOINT_XFER_BULK, 512, 0);
    push_endpoint_desc(&mut hs_descs, 0x83, USB_ENDPOINT_XFER_INT, 28, 6);

    // MS OS Extended Compat ID descriptor (11-byte usb_os_desc_header + 24-byte usb_ext_compat_desc = 35 bytes)
    let mut os_descs = Vec::new();
    os_descs.push(0); // interface
    os_descs.extend_from_slice(&35u32.to_le_bytes()); // dwLength
    os_descs.extend_from_slice(&1u16.to_le_bytes()); // bcdVersion (FunctionFS expects 1, not 0x0100)
    os_descs.extend_from_slice(&0x0004u16.to_le_bytes()); // wIndex (Ext Compat ID)
    os_descs.push(1); // bCount
    os_descs.push(0); // Reserved
    // ExtCompat[0]
    os_descs.push(0); // bFirstInterfaceNumber
    os_descs.push(1); // Reserved1 = 1
    os_descs.extend_from_slice(b"MTP\0\0\0\0\0"); // CompatibleID[8]
    os_descs.extend_from_slice(&[0u8; 8]); // SubCompatibleID[8]
    os_descs.extend_from_slice(&[0u8; 6]); // Reserved2[6]

    let flags = FUNCTIONFS_HAS_FS_DESC | FUNCTIONFS_HAS_HS_DESC | FUNCTIONFS_HAS_MS_OS_DESC;
    // Header (12 bytes) + fs_count (4) + hs_count (4) + os_count (4) + payloads
    let total_len = (12 + 4 + 4 + 4 + fs_descs.len() + hs_descs.len() + os_descs.len()) as u32;

    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(&FUNCTIONFS_DESCRIPTORS_MAGIC_V2.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&4u32.to_le_bytes()); // fs_count
    out.extend_from_slice(&4u32.to_le_bytes()); // hs_count
    out.extend_from_slice(&1u32.to_le_bytes()); // os_count
    out.extend_from_slice(&fs_descs);
    out.extend_from_slice(&hs_descs);
    out.extend_from_slice(&os_descs);
    out
}

pub fn build_strings() -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0x0409u16.to_le_bytes());
    payload.extend_from_slice(b"MTP\0");
    let total_len = (16 + payload.len()) as u32;

    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(&FUNCTIONFS_STRINGS_MAGIC.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // str_count
    out.extend_from_slice(&1u32.to_le_bytes()); // lang_count
    out.extend_from_slice(&payload);
    out
}

pub fn open_ffs(ffs_dir: &Path) -> Result<FfsEndpoints, String> {
    let ep0_path = ffs_dir.join("ep0");
    let mut ep0 = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&ep0_path)
        .map_err(|e| format!("open {}: {e}", ep0_path.display()))?;

    let descs = build_descriptors_v2();
    ep0.write_all(&descs)
        .map_err(|e| format!("write ffs descriptors: {e}"))?;

    let strings = build_strings();
    ep0.write_all(&strings)
        .map_err(|e| format!("write ffs strings: {e}"))?;

    let ep_in = OpenOptions::new()
        .write(true)
        .open(ffs_dir.join("ep1"))
        .map_err(|e| format!("open ep1: {e}"))?;
    let ep_out = OpenOptions::new()
        .read(true)
        .open(ffs_dir.join("ep2"))
        .map_err(|e| format!("open ep2: {e}"))?;
    let ep_intr = OpenOptions::new()
        .write(true)
        .open(ffs_dir.join("ep3"))
        .map_err(|e| format!("open ep3: {e}"))?;

    let active = Arc::new(AtomicBool::new(false));
    let active_ep0 = Arc::clone(&active);

    thread::spawn(move || {
        // struct usb_functionfs_event is 12 bytes: [ctrlrequest(8), type(1), pad(3)]
        let mut buf = [0u8; 12 * 16];
        loop {
            match ep0.read(&mut buf) {
                Ok(n) if n >= 12 => {
                    for ev in buf[..n].chunks_exact(12) {
                        let ev_type = ev[8];
                        match ev_type {
                            FUNCTIONFS_ENABLE | FUNCTIONFS_RESUME => {
                                active_ep0.store(true, Ordering::SeqCst);
                            }
                            FUNCTIONFS_DISABLE | FUNCTIONFS_UNBIND | FUNCTIONFS_SUSPEND => {
                                active_ep0.store(false, Ordering::SeqCst);
                            }
                            FUNCTIONFS_BIND => {}
                            FUNCTIONFS_SETUP => {
                                let bm_req_type = ev[0];
                                let b_request = ev[1];
                                let w_len = u16::from_le_bytes([ev[6], ev[7]]);
                                let is_in = (bm_req_type & 0x80) != 0;
                                match b_request {
                                    MTP_REQ_GET_DEVICE_STATUS if is_in => {
                                        // 4-byte MTP status: wLength=4, Code=0x2001 (OK)
                                        let _ = ep0.write_all(&[0x04, 0x00, 0x01, 0x20]);
                                    }
                                    MTP_REQ_GET_EXT_EVENT_DATA if is_in => {
                                        let _ = ep0.write_all(&[0x00, 0x00]);
                                    }
                                    MTP_REQ_CANCEL | MTP_REQ_RESET => {
                                        if !is_in && w_len > 0 {
                                            let mut sink = vec![0u8; w_len as usize];
                                            let _ = ep0.read_exact(&mut sink);
                                        }
                                        // Zero-length status ACK on ep0
                                        let _ = ep0.write(&[]);
                                    }
                                    _ => {
                                        if is_in {
                                            let _ = ep0.write_all(&vec![0u8; w_len as usize]);
                                        } else {
                                            let _ = ep0.write(&[]);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    Ok(FfsEndpoints {
        ep_in,
        ep_out,
        ep_intr,
        active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffs_descriptor_lengths_match_kernel_layout() {
        let desc = build_descriptors_v2();
        let magic = u32::from_le_bytes(desc[0..4].try_into().unwrap());
        let length = u32::from_le_bytes(desc[4..8].try_into().unwrap()) as usize;
        assert_eq!(magic, FUNCTIONFS_DESCRIPTORS_MAGIC_V2);
        assert_eq!(length, desc.len());
        // MS OS descriptor sits at the last 35 bytes
        let os_off = desc.len() - 35;
        let dw_len = u32::from_le_bytes(desc[os_off + 1..os_off + 5].try_into().unwrap());
        let bcd_ver = u16::from_le_bytes(desc[os_off + 5..os_off + 7].try_into().unwrap());
        let w_index = u16::from_le_bytes(desc[os_off + 7..os_off + 9].try_into().unwrap());
        assert_eq!(dw_len, 35);
        assert_eq!(bcd_ver, 1);
        assert_eq!(w_index, 4);
        assert_eq!(&desc[os_off + 13..os_off + 21], b"MTP\0\0\0\0\0");
    }
}
