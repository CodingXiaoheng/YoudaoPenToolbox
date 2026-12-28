use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::slice;
use zip::ZipArchive;

thread_local! {
    static RESULT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static SHA_MAP: RefCell<HashMap<u32, Sha256>> = RefCell::new(HashMap::new());
    static NEXT_SHA_ID: Cell<u32> = const { Cell::new(1) };
}

fn set_result_bytes(bytes: Vec<u8>) {
    RESULT_BUF.with(|b| {
        *b.borrow_mut() = bytes;
    });
}

fn set_json_ok<T: Serialize>(data: &T) -> i32 {
    #[derive(Serialize)]
    struct OkResp<'a, U: Serialize> {
        ok: bool,
        data: &'a U,
    }
    match serde_json::to_vec(&OkResp { ok: true, data }) {
        Ok(bytes) => {
            set_result_bytes(bytes);
            1
        }
        Err(e) => set_json_err(&format!("serialize: {e}")),
    }
}

fn set_json_err(msg: &str) -> i32 {
    #[derive(Serialize)]
    struct ErrResp<'a> {
        ok: bool,
        error: &'a str,
    }
    let bytes = serde_json::to_vec(&ErrResp {
        ok: false,
        error: msg,
    })
    .unwrap_or_else(|_| br#"{"ok":false,"error":"serialization error"}"#.to_vec());
    set_result_bytes(bytes);
    0
}

unsafe fn slice_from_raw<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        slice::from_raw_parts(ptr, len)
    }
}

/// Exact Rockchip BootROM CRC-16-CCITT (init = 0xFFFF, poly = 0x1021, matching rkdeveloptool).
pub fn crc16_ccitt_rk(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        for bit in 0..8 {
            let c_msb = (crc & 0x8000) != 0;
            crc <<= 1;
            if c_msb {
                crc ^= 0x1021;
            }
            if (byte & (0x80 >> bit)) != 0 {
                crc ^= 0x1021;
            }
        }
    }
    crc
}

/// Prepares a Maskrom 0x0471/0x0472 payload with rkdeveloptool's 4096-byte boundary padding + BE CRC16.
pub fn prepare_maskrom_payload(raw: &[u8]) -> Vec<u8> {
    let mut padded_len = raw.len();
    match padded_len & 0x0FFF {
        0x0FFE => padded_len += 2,
        0x0FFF => padded_len += 1,
        _ => {}
    }
    let mut out = Vec::with_capacity(padded_len + 2);
    out.extend_from_slice(raw);
    out.resize(padded_len, 0);
    let crc = crc16_ccitt_rk(&out);
    out.push((crc >> 8) as u8);
    out.push((crc & 0xFF) as u8);
    out
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProfileUsbGadget {
    pub vid: String,
    pub pid: String,
    pub functions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawProfileJson {
    pub id: String,
    pub display_name: String,
    pub soc: String,
    #[serde(default)]
    pub extends: Option<String>,
    #[serde(default)]
    pub maskrom_pids: Vec<String>,
    #[serde(default)]
    pub chip_info_tokens: Vec<String>,
    #[serde(default)]
    pub board_compatibles: Vec<String>,
    #[serde(default)]
    pub usb471: Option<String>,
    #[serde(default)]
    pub usb472: Option<String>,
    #[serde(default)]
    pub rescue_itb: Option<String>,
    #[serde(default)]
    pub usb_gadget: Option<ProfileUsbGadget>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileZipInfo {
    pub profile: RawProfileJson,
    pub prefix: String,
    pub entries: Vec<String>,
}

fn normalize_zip_entry_name(name: &str) -> String {
    let mut s = name.replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while let Some(rest) = s.strip_prefix('/') {
        s = rest.to_string();
    }
    s
}

pub fn inspect_profile_zip_bytes(zip_bytes: &[u8]) -> Result<ProfileZipInfo, String> {
    let cursor = Cursor::new(zip_bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| format!("无法解析 Profile ZIP: {e}"))?;

    let mut entries = Vec::new();
    let mut profile_entry: Option<(usize, String, String)> = None; // (idx, full_name, prefix)

    for i in 0..archive.len() {
        let f = archive
            .by_index_raw(i)
            .map_err(|e| format!("读取 ZIP 目录项失败: {e}"))?;
        let norm = normalize_zip_entry_name(f.name());
        if f.is_dir() || norm.ends_with('/') || norm.is_empty() {
            continue;
        }
        // Ignore macOS metadata artifacts
        if norm.starts_with("__MACOSX/") || norm.ends_with("/.DS_Store") || norm == ".DS_Store" {
            continue;
        }
        if norm == "profile.json" {
            profile_entry = Some((i, norm.clone(), String::new()));
        } else if profile_entry.is_none() {
            if let Some((dir, file)) = norm.rsplit_once('/') {
                if file == "profile.json" && !dir.contains('/') {
                    profile_entry = Some((i, norm.clone(), format!("{dir}/")));
                }
            }
        }
        entries.push(norm);
    }

    let (idx, _full_name, prefix) =
        profile_entry.ok_or_else(|| "ZIP 中未找到根目录或一级子目录下的 profile.json".to_string())?;
    let text = {
        let mut mf = archive
            .by_index(idx)
            .map_err(|e| format!("读取 profile.json 失败: {e}"))?;
        let mut s = String::new();
        mf.read_to_string(&mut s)
            .map_err(|e| format!("读取 profile.json 内容失败: {e}"))?;
        s
    };
    let profile: RawProfileJson =
        serde_json::from_str(&text).map_err(|e| format!("解析 profile.json 失败: {e}"))?;
    if profile.id.trim().is_empty()
        || profile.display_name.trim().is_empty()
        || profile.soc.trim().is_empty()
    {
        return Err("profile.json 缺少必填字段 (id / display_name / soc)".to_string());
    }

    let relative_entries = entries
        .into_iter()
        .filter_map(|e| {
            if prefix.is_empty() {
                Some(e)
            } else {
                e.strip_prefix(&prefix).map(|s| s.to_string())
            }
        })
        .collect();

    Ok(ProfileZipInfo {
        profile,
        prefix,
        entries: relative_entries,
    })
}

pub fn extract_zip_entry_bytes(zip_bytes: &[u8], entry_name: &str) -> Result<Vec<u8>, String> {
    let target = normalize_zip_entry_name(entry_name);
    if target.is_empty() || target.split('/').any(|c| c == "..") {
        return Err(format!("非法 ZIP 条目路径: {entry_name}"));
    }
    let cursor = Cursor::new(zip_bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| format!("无法解析 ZIP: {e}"))?;
    for i in 0..archive.len() {
        let mut f = archive
            .by_index(i)
            .map_err(|e| format!("读取 ZIP 条目失败: {e}"))?;
        if f.is_dir() {
            continue;
        }
        let norm = normalize_zip_entry_name(f.name());
        if norm == target {
            let mut out = Vec::with_capacity(f.size() as usize);
            f.read_to_end(&mut out)
                .map_err(|e| format!("解压 ZIP 条目 {target} 失败: {e}"))?;
            return Ok(out);
        }
    }
    Err(format!("ZIP 中未找到条目: {target}"))
}

// ---- C-ABI Exports for WebAssembly ----

#[no_mangle]
pub extern "C" fn pen_wasm_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` must have been returned by `pen_wasm_alloc(len)` with the exact same `len`.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    let _ = Vec::from_raw_parts(ptr, 0, len.max(1));
}

#[no_mangle]
pub extern "C" fn pen_wasm_result_ptr() -> *const u8 {
    RESULT_BUF.with(|b| b.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn pen_wasm_result_len() -> usize {
    RESULT_BUF.with(|b| b.borrow().len())
}

/// Inspects raw `.amr` ZIP bytes in memory and stores JSON response in RESULT_BUF.
/// Returns 1 on success, 0 on error.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_inspect_amr(ptr: *const u8, len: usize) -> i32 {
    let data = slice_from_raw(ptr, len);
    let cursor = Cursor::new(data);
    match pen_pm_core::inspect_amr_reader(cursor, data.len() as u64) {
        Ok(prev) => set_json_ok(&prev),
        Err(e) => set_json_err(&e),
    }
}

/// Returns built-in paid app install blacklist as JSON in RESULT_BUF.
#[no_mangle]
pub extern "C" fn pen_wasm_list_blacklist() -> i32 {
    let list = pen_pm_core::list_blacklist();
    set_json_ok(&list)
}

/// Computes Rockchip BootROM CRC-16-CCITT over `[ptr, ptr+len)`.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_crc16_rk(ptr: *const u8, len: usize) -> u32 {
    let data = slice_from_raw(ptr, len);
    crc16_ccitt_rk(data) as u32
}

/// Prepares a Maskrom payload (4096-boundary padding + BE CRC16) into RESULT_BUF.
/// Returns 1 on success.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_prepare_maskrom(ptr: *const u8, len: usize) -> i32 {
    let data = slice_from_raw(ptr, len);
    let out = prepare_maskrom_payload(data);
    set_result_bytes(out);
    1
}

/// Creates a streaming SHA-256 hasher and returns its handle ID.
#[no_mangle]
pub extern "C" fn pen_wasm_sha256_new() -> u32 {
    let id = NEXT_SHA_ID.with(|c| {
        let cur = c.get();
        c.set(cur.wrapping_add(1).max(1));
        cur
    });
    SHA_MAP.with(|m| {
        m.borrow_mut().insert(id, Sha256::new());
    });
    id
}

/// Updates a streaming SHA-256 hasher. Returns 1 on success, 0 if handle invalid.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_sha256_update(id: u32, ptr: *const u8, len: usize) -> i32 {
    let data = slice_from_raw(ptr, len);
    SHA_MAP.with(|m| {
        if let Some(h) = m.borrow_mut().get_mut(&id) {
            h.update(data);
            1
        } else {
            0
        }
    })
}

/// Finalizes and removes a streaming SHA-256 hasher, writing lowercase hex digest to RESULT_BUF.
/// Returns 1 on success, 0 if handle invalid.
#[no_mangle]
pub extern "C" fn pen_wasm_sha256_finalize(id: u32) -> i32 {
    let hasher = SHA_MAP.with(|m| m.borrow_mut().remove(&id));
    let Some(h) = hasher else {
        set_result_bytes(Vec::new());
        return 0;
    };
    let digest = h.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    set_result_bytes(hex.into_bytes());
    1
}

/// Drops a streaming SHA-256 hasher without finalizing.
#[no_mangle]
pub extern "C" fn pen_wasm_sha256_drop(id: u32) {
    SHA_MAP.with(|m| {
        m.borrow_mut().remove(&id);
    });
}

/// Inspects a custom profile `.zip` file and writes JSON response to RESULT_BUF.
/// Returns 1 on success, 0 on error.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_inspect_profile_zip(ptr: *const u8, len: usize) -> i32 {
    let data = slice_from_raw(ptr, len);
    match inspect_profile_zip_bytes(data) {
        Ok(info) => set_json_ok(&info),
        Err(e) => set_json_err(&e),
    }
}

/// Extracts a named entry from a ZIP buffer and writes raw bytes to RESULT_BUF.
/// Returns 1 on success, 0 on error (error UTF-8 string written to RESULT_BUF).
///
/// # Safety
/// Pointers must be valid for their respective lengths.
#[no_mangle]
pub unsafe extern "C" fn pen_wasm_extract_zip_entry(
    zip_ptr: *const u8,
    zip_len: usize,
    entry_ptr: *const u8,
    entry_len: usize,
) -> i32 {
    let zip_bytes = slice_from_raw(zip_ptr, zip_len);
    let entry_bytes = slice_from_raw(entry_ptr, entry_len);
    let Ok(entry_name) = std::str::from_utf8(entry_bytes) else {
        set_result_bytes(b"Invalid UTF-8 entry name".to_vec());
        return 0;
    };
    match extract_zip_entry_bytes(zip_bytes, entry_name) {
        Ok(bytes) => {
            set_result_bytes(bytes);
            1
        }
        Err(e) => {
            set_result_bytes(e.into_bytes());
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for &(name, content) in files {
                zw.start_file(name, opts).unwrap();
                zw.write_all(content).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn read_result() -> Vec<u8> {
        RESULT_BUF.with(|b| b.borrow().clone())
    }

    #[test]
    fn rk_crc16_and_maskrom_padding() {
        assert_eq!(crc16_ccitt_rk(b"123456789"), 0x29B1);

        let edge_4094 = vec![0xAAu8; 4094];
        let p = prepare_maskrom_payload(&edge_4094);
        assert_eq!(p.len(), 4098);
        assert_eq!(&p[4094..4096], &[0, 0]);
        let expected_crc = crc16_ccitt_rk(&p[..4096]);
        assert_eq!(u16::from_be_bytes([p[4096], p[4097]]), expected_crc);

        let edge_4095 = vec![0x55u8; 4095];
        let p2 = prepare_maskrom_payload(&edge_4095);
        assert_eq!(p2.len(), 4098);
        assert_eq!(p2[4095], 0);
    }

    #[test]
    fn streaming_sha256_matches_known_vector() {
        let id = pen_wasm_sha256_new();
        assert!(id > 0);
        unsafe {
            assert_eq!(pen_wasm_sha256_update(id, b"hel".as_ptr(), 3), 1);
            assert_eq!(pen_wasm_sha256_update(id, b"lo".as_ptr(), 2), 1);
        }
        assert_eq!(pen_wasm_sha256_finalize(id), 1);
        let hex = String::from_utf8(read_result()).unwrap();
        assert_eq!(
            hex,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        // Second finalize on dropped ID returns 0
        assert_eq!(pen_wasm_sha256_finalize(id), 0);
    }

    #[test]
    fn blacklist_and_amr_inspection_via_abi() {
        assert_eq!(pen_wasm_list_blacklist(), 1);
        let bl: serde_json::Value = serde_json::from_slice(&read_result()).unwrap();
        assert_eq!(bl["ok"], true);
        assert_eq!(bl["data"][0]["appid"], "8001782559140681");

        // Paid blacklisted app
        let paid_zip = make_zip(&[(
            "manifest.json",
            r#"{"appid":"8001782559140681","appName":"学习计划","version":"1.2.3"}"#.as_bytes(),
        )]);
        let rc = unsafe { pen_wasm_inspect_amr(paid_zip.as_ptr(), paid_zip.len()) };
        assert_eq!(rc, 1);
        let val: serde_json::Value = serde_json::from_slice(&read_result()).unwrap();
        assert_eq!(val["ok"], true);
        assert_eq!(val["data"]["blacklisted"], true);
        assert_eq!(val["data"]["appid"], "8001782559140681");

        // Normal third-party app with icon and arm64 ELF header
        let mut fake_elf = vec![0u8; 24];
        fake_elf[0..4].copy_from_slice(b"\x7fELF");
        fake_elf[4] = 2; // ELF64
        fake_elf[5] = 1; // LE
        fake_elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
        let normal_zip = make_zip(&[
            (
                "manifest.json",
                r#"{"appid":"1234567890","appName":"测试应用","version":"2.0.0","icon":"icon.png"}"#.as_bytes(),
            ),
            ("icon.png", b"\x89PNG\r\n\x1a\nfake"),
            ("libs/arm64-v8a/libdemo.so", &fake_elf),
        ]);
        let rc2 = unsafe { pen_wasm_inspect_amr(normal_zip.as_ptr(), normal_zip.len()) };
        assert_eq!(rc2, 1);
        let val2: serde_json::Value = serde_json::from_slice(&read_result()).unwrap();
        assert_eq!(val2["ok"], true);
        assert_eq!(val2["data"]["blacklisted"], false);
        assert_eq!(val2["data"]["coreProtected"], false);
        assert_eq!(val2["data"]["detectedAbis"][0], "arm64");
        assert!(val2["data"]["iconBase64"].as_str().is_some());
    }

    #[test]
    fn custom_profile_zip_inspect_and_extract() {
        let prof_json = br#"{"id":"my-board","display_name":"My RK3566 Board","soc":"rk3566","extends":"generic-rk3566","usb471":"usb471.bin"}"#;
        let payload = b"\x01\x02\x03\x04DDR";
        let z = make_zip(&[
            ("my-board/profile.json", prof_json),
            ("my-board/usb471.bin", payload),
            ("__MACOSX/my-board/._profile.json", b"junk"),
        ]);
        let info = inspect_profile_zip_bytes(&z).unwrap();
        assert_eq!(info.profile.id, "my-board");
        assert_eq!(info.prefix, "my-board/");
        assert!(info.entries.contains(&"usb471.bin".to_string()));
        assert!(!info.entries.iter().any(|e| e.contains("__MACOSX")));

        let extracted = extract_zip_entry_bytes(&z, &format!("{}usb471.bin", info.prefix)).unwrap();
        assert_eq!(extracted, payload);
    }
}
