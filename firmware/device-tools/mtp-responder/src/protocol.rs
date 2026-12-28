#![allow(dead_code)]

// MTP / PTP Container Types
pub const CONTAINER_COMMAND: u16 = 1;
pub const CONTAINER_DATA: u16 = 2;
pub const CONTAINER_RESPONSE: u16 = 3;
pub const CONTAINER_EVENT: u16 = 4;

// Operations
pub const OP_GET_DEVICE_INFO: u16 = 0x1001;
pub const OP_OPEN_SESSION: u16 = 0x1002;
pub const OP_CLOSE_SESSION: u16 = 0x1003;
pub const OP_GET_STORAGE_IDS: u16 = 0x1004;
pub const OP_GET_STORAGE_INFO: u16 = 0x1005;
pub const OP_GET_NUM_OBJECTS: u16 = 0x1006;
pub const OP_GET_OBJECT_HANDLES: u16 = 0x1007;
pub const OP_GET_OBJECT_INFO: u16 = 0x1008;
pub const OP_GET_OBJECT: u16 = 0x1009;
pub const OP_DELETE_OBJECT: u16 = 0x100B;
pub const OP_SEND_OBJECT_INFO: u16 = 0x100C;
pub const OP_SEND_OBJECT: u16 = 0x100D;
pub const OP_GET_DEVICE_PROP_DESC: u16 = 0x1014;
pub const OP_GET_DEVICE_PROP_VALUE: u16 = 0x1015;
pub const OP_SET_DEVICE_PROP_VALUE: u16 = 0x1016;
pub const OP_GET_PARTIAL_OBJECT: u16 = 0x101B;
pub const OP_GET_PARTIAL_OBJECT_64: u16 = 0x95C1;
pub const OP_SEND_PARTIAL_OBJECT: u16 = 0x95C2;
pub const OP_TRUNCATE_OBJECT: u16 = 0x95C3;
pub const OP_BEGIN_EDIT_OBJECT: u16 = 0x95C4;
pub const OP_END_EDIT_OBJECT: u16 = 0x95C5;

pub const OP_GET_OBJECT_PROPS_SUPPORTED: u16 = 0x9801;
pub const OP_GET_OBJECT_PROP_DESC: u16 = 0x9802;
pub const OP_GET_OBJECT_PROP_VALUE: u16 = 0x9803;
pub const OP_SET_OBJECT_PROP_VALUE: u16 = 0x9804;
pub const OP_GET_OBJECT_PROP_LIST: u16 = 0x9805;

// Responses
pub const RESP_OK: u16 = 0x2001;
pub const RESP_GENERAL_ERROR: u16 = 0x2002;
pub const RESP_SESSION_NOT_OPEN: u16 = 0x2003;
pub const RESP_INVALID_TRANSACTION_ID: u16 = 0x2004;
pub const RESP_OPERATION_NOT_SUPPORTED: u16 = 0x2005;
pub const RESP_PARAMETER_NOT_SUPPORTED: u16 = 0x2006;
pub const RESP_INVALID_STORAGE_ID: u16 = 0x2008;
pub const RESP_INVALID_OBJECT_HANDLE: u16 = 0x2009;
pub const RESP_INVALID_OBJECT_FORMAT_CODE: u16 = 0x200B;
pub const RESP_STORE_FULL: u16 = 0x200C;
pub const RESP_OBJECT_WRITE_PROTECTED: u16 = 0x200D;
pub const RESP_STORE_READ_ONLY: u16 = 0x200E;
pub const RESP_ACCESS_DENIED: u16 = 0x200F;
pub const RESP_STORE_NOT_AVAILABLE: u16 = 0x2013;
pub const RESP_SPECIFICATION_BY_FORMAT_UNSUPPORTED: u16 = 0x2014;
pub const RESP_NO_VALID_OBJECT_INFO: u16 = 0x2015;
pub const RESP_DEVICE_PROP_NOT_SUPPORTED: u16 = 0x200A;
pub const RESP_SESSION_ALREADY_OPEN: u16 = 0x201E;
pub const RESP_INVALID_PARAMETER: u16 = 0x201D;
pub const RESP_INVALID_OBJECT_PROP_CODE: u16 = 0xA801;
pub const RESP_INVALID_OBJECT_PROP_FORMAT: u16 = 0xA802;
pub const RESP_OBJECT_PROP_NOT_SUPPORTED: u16 = 0xA80A;

// Object Formats
pub const FMT_UNDEFINED: u16 = 0x3000;
pub const FMT_ASSOCIATION: u16 = 0x3001; // Directory
pub const FMT_TEXT: u16 = 0x3004;

// Device Properties
pub const DEV_PROP_BATTERY_LEVEL: u16 = 0x5001;
pub const DEV_PROP_FRIENDLY_NAME: u16 = 0xD402;

// Object Properties
pub const PROP_STORAGE_ID: u16 = 0xDC01;
pub const PROP_OBJECT_FORMAT: u16 = 0xDC02;
pub const PROP_PROTECTION_STATUS: u16 = 0xDC03;
pub const PROP_OBJECT_SIZE: u16 = 0xDC04;
pub const PROP_OBJECT_FILE_NAME: u16 = 0xDC07;
pub const PROP_DATE_MODIFIED: u16 = 0xDC09;
pub const PROP_PARENT_OBJECT: u16 = 0xDC0B;
pub const PROP_PERSISTENT_UID: u16 = 0xDC41;
pub const PROP_NAME: u16 = 0xDC44;

// Data types
pub const TYPE_UINT16: u16 = 0x0004;
pub const TYPE_UINT32: u16 = 0x0006;
pub const TYPE_UINT64: u16 = 0x0008;
pub const TYPE_UINT128: u16 = 0x000A;
pub const TYPE_STR: u16 = 0xFFFF;

pub const ALL_OBJECT_PROPS: &[u16] = &[
    PROP_STORAGE_ID,
    PROP_OBJECT_FORMAT,
    PROP_PROTECTION_STATUS,
    PROP_OBJECT_SIZE,
    PROP_OBJECT_FILE_NAME,
    PROP_DATE_MODIFIED,
    PROP_PARENT_OBJECT,
    PROP_PERSISTENT_UID,
    PROP_NAME,
];

pub const SUPPORTED_OPS: &[u16] = &[
    OP_GET_DEVICE_INFO,
    OP_OPEN_SESSION,
    OP_CLOSE_SESSION,
    OP_GET_STORAGE_IDS,
    OP_GET_STORAGE_INFO,
    OP_GET_NUM_OBJECTS,
    OP_GET_OBJECT_HANDLES,
    OP_GET_OBJECT_INFO,
    OP_GET_OBJECT,
    OP_DELETE_OBJECT,
    OP_SEND_OBJECT_INFO,
    OP_SEND_OBJECT,
    OP_GET_DEVICE_PROP_DESC,
    OP_GET_DEVICE_PROP_VALUE,
    OP_SET_DEVICE_PROP_VALUE,
    OP_GET_PARTIAL_OBJECT,
    OP_GET_PARTIAL_OBJECT_64,
    OP_SEND_PARTIAL_OBJECT,
    OP_TRUNCATE_OBJECT,
    OP_BEGIN_EDIT_OBJECT,
    OP_END_EDIT_OBJECT,
    OP_GET_OBJECT_PROPS_SUPPORTED,
    OP_GET_OBJECT_PROP_DESC,
    OP_GET_OBJECT_PROP_VALUE,
    OP_SET_OBJECT_PROP_VALUE,
    OP_GET_OBJECT_PROP_LIST,
];

pub struct MtpWriter {
    pub buf: Vec<u8>,
}

impl MtpWriter {
    pub fn new() -> Self {
        Self { buf: Vec::with_capacity(256) }
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u128(&mut self, v: u128) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u16_array(&mut self, arr: &[u16]) {
        self.u32(arr.len() as u32);
        for &v in arr {
            self.u16(v);
        }
    }
    pub fn u32_array(&mut self, arr: &[u32]) {
        self.u32(arr.len() as u32);
        for &v in arr {
            self.u32(v);
        }
    }
    pub fn mtp_str(&mut self, s: &str) {
        if s.is_empty() {
            self.u8(0);
            return;
        }
        let mut units: Vec<u16> = s.encode_utf16().take(254).collect();
        units.push(0);
        self.u8(units.len() as u8);
        for u in units {
            self.u16(u);
        }
    }
}

pub fn parse_mtp_str(data: &[u8]) -> Option<(String, usize)> {
    if data.is_empty() {
        return None;
    }
    let count = data[0] as usize;
    if count == 0 {
        return Some((String::new(), 1));
    }
    let need = 1 + count * 2;
    if data.len() < need {
        return None;
    }
    let mut units = Vec::with_capacity(count);
    for i in 0..count {
        let u = u16::from_le_bytes([data[1 + i * 2], data[1 + i * 2 + 1]]);
        if u != 0 {
            units.push(u);
        }
    }
    Some((String::from_utf16_lossy(&units), need))
}

pub fn encode_container_header(kind: u16, code: u16, tx_id: u32, payload_len: u64) -> [u8; 12] {
    let total_u32 = match 12u64.checked_add(payload_len) {
        Some(sum) if sum < 0xFFFF_FFFF => sum as u32,
        _ => 0xFFFF_FFFF,
    };
    let mut hdr = [0u8; 12];
    hdr[0..4].copy_from_slice(&total_u32.to_le_bytes());
    hdr[4..6].copy_from_slice(&kind.to_le_bytes());
    hdr[6..8].copy_from_slice(&code.to_le_bytes());
    hdr[8..12].copy_from_slice(&tx_id.to_le_bytes());
    hdr
}

pub fn encode_response(code: u16, tx_id: u32, params: &[u32]) -> Vec<u8> {
    let len = (12 + params.len() * 4) as u32;
    let mut out = Vec::with_capacity(len as usize);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&CONTAINER_RESPONSE.to_le_bytes());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&tx_id.to_le_bytes());
    for &p in params {
        out.extend_from_slice(&p.to_le_bytes());
    }
    out
}

pub fn build_device_info(product: &str, serial: &str) -> Vec<u8> {
    let mut w = MtpWriter::new();
    w.u16(100); // StandardVersion = 1.00
    w.u32(0x0000_0006); // VendorExtensionID = Microsoft/MTP
    w.u16(100); // VendorExtensionVersion = 1.00
    // Do NOT include "android.com: 1.0;" here: libmtp's
    // LIBMTP_Open_Raw_Device_Uncached matches "android.com" in
    // VendorExtensionDesc and forces device_flags |= 0x18008106
    // (including DEVICE_FLAG_FORCE_RESET_ON_CLOSE = 0x10000000), which makes
    // kiod6/gvfsd-mtp issue USBDEVFS_RESET on close and permanently drop host adb.
    // Partial I/O capabilities (0x95C1..0x95C5) are checked via SUPPORTED_OPS.
    w.mtp_str("microsoft.com: 1.0;");
    w.u16(0); // FunctionalMode = Standard
    w.u16_array(SUPPORTED_OPS);
    w.u16_array(&[]); // EventsSupported
    w.u16_array(&[DEV_PROP_FRIENDLY_NAME, DEV_PROP_BATTERY_LEVEL]);
    w.u16_array(&[]); // CaptureFormats
    w.u16_array(&[FMT_UNDEFINED, FMT_ASSOCIATION, FMT_TEXT]); // PlaybackFormats
    w.mtp_str("Rockchip Rescue");
    w.mtp_str(product);
    w.mtp_str("1.0");
    w.mtp_str(serial);
    w.buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_uses_max_u32_for_large_files() {
        let h_small = encode_container_header(CONTAINER_DATA, OP_GET_OBJECT, 7, 100);
        assert_eq!(u32::from_le_bytes(h_small[0..4].try_into().unwrap()), 112);

        let five_gib: u64 = 5 * 1024 * 1024 * 1024;
        let h_big = encode_container_header(CONTAINER_DATA, OP_GET_OBJECT, 8, five_gib);
        assert_eq!(u32::from_le_bytes(h_big[0..4].try_into().unwrap()), 0xFFFF_FFFF);
    }

    #[test]
    fn mtp_string_roundtrip() {
        let mut w = MtpWriter::new();
        w.mtp_str("boot_b.img");
        let (decoded, used) = parse_mtp_str(&w.buf).unwrap();
        assert_eq!(decoded, "boot_b.img");
        assert_eq!(used, w.buf.len());
    }

    #[test]
    fn device_info_avoids_libmtp_android_reset_flag() {
        let info = build_device_info("Test Device", "RK-TEST-001");
        // Skip StandardVersion (2) + VendorExtensionID (4) + VendorExtensionVersion (2)
        let (ext_desc, _) = parse_mtp_str(&info[8..]).unwrap();
        assert!(ext_desc.contains("microsoft.com: 1.0;"));
        assert!(!ext_desc.contains("android.com"));
        for op in [
            OP_GET_PARTIAL_OBJECT_64,
            OP_SEND_PARTIAL_OBJECT,
            OP_TRUNCATE_OBJECT,
            OP_BEGIN_EDIT_OBJECT,
            OP_END_EDIT_OBJECT,
        ] {
            assert!(SUPPORTED_OPS.contains(&op));
        }
    }
}
