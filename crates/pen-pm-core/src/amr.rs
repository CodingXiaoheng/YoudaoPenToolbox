use crate::blacklist::{check_install_blacklist, is_core_non_overwritable_system_app};
use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use zip::ZipArchive;

#[cfg(unix)]
fn set_unix_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_unix_mode(_path: &Path, _mode: u32) {}

const MAX_ICON_BYTES: u64 = 256 * 1024;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmrPackagePreview {
    pub appid: String,
    pub app_name: String,
    pub version: String,
    pub category: String,
    pub support_uninstall: bool,
    pub file_size: u64,
    pub icon_base64: Option<String>,
    pub detected_abis: Vec<String>,
    pub lib_subdirs: Vec<String>,
    pub cert_file_count: usize,
    pub blacklisted: bool,
    pub blacklist_reason: Option<String>,
    pub core_protected: bool,
    pub core_protected_reason: Option<String>,
}

pub fn validate_appid(appid: &str) -> Result<(), String> {
    if appid.is_empty() {
        return Err("manifest.json 中缺少有效的 appid".to_string());
    }
    if appid.starts_with('.')
        || appid.contains('/')
        || appid.contains('\\')
        || appid.contains("..")
        || appid.chars().any(|c| c.is_control())
    {
        return Err(format!("非法的 appid: {appid}"));
    }
    Ok(())
}

pub(crate) fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

pub(crate) fn extract_category(manifest: &Value) -> String {
    let c = json_str(manifest, "category");
    if !c.is_empty() {
        return c;
    }
    let c = json_str(manifest, "Category");
    if !c.is_empty() {
        return c;
    }
    if let Some(props) = manifest.get("props") {
        let c = json_str(props, "Category");
        if !c.is_empty() {
            return c;
        }
        let c = json_str(props, "category");
        if !c.is_empty() {
            return c;
        }
    }
    String::new()
}

fn normalize_zip_name(name: &str) -> String {
    let mut s = name.replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while let Some(rest) = s.strip_prefix('/') {
        s = rest.to_string();
    }
    s
}

fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') {
        return false;
    }
    for comp in rel.split('/') {
        if comp == ".." {
            return false;
        }
    }
    true
}

fn classify_elf_abi(header: &[u8]) -> Option<&'static str> {
    if header.len() < 20 || &header[0..4] != b"\x7fELF" {
        return None;
    }
    let ei_data = header[5];
    let e_machine = if ei_data == 1 {
        u16::from_le_bytes([header[18], header[19]])
    } else if ei_data == 2 {
        u16::from_be_bytes([header[18], header[19]])
    } else {
        return None;
    };
    match e_machine {
        183 => Some("arm64"),
        40 => Some("arm32"),
        62 => Some("x86_64"),
        _ => None,
    }
}

fn icon_candidates_from_manifest(manifest: &Value) -> Vec<String> {
    let mut cands = Vec::new();
    let raw_icon = json_str(manifest, "icon");
    if !raw_icon.is_empty() {
        cands.push(normalize_zip_name(&raw_icon));
    }
    if let Some(icons) = manifest.get("props").and_then(|p| p.get("Icons")).and_then(|v| v.as_object()) {
        for key in [
            "almond_platform",
            "x3s_platform",
            "popcorn_platform",
            "y02_1_platform",
            "orange_platform",
            "olive_platform",
            "melon_pro_platform",
            "default",
        ] {
            if let Some(p) = icons.get(key).and_then(|v| v.as_str()) {
                if !p.is_empty() {
                    let norm = normalize_zip_name(p);
                    if !cands.contains(&norm) {
                        cands.push(norm);
                    }
                }
            }
        }
    }
    for fb in ["icon.png", "app_icon.png", "assets/icon.png", "assets/app_icon.png", "logo.png"] {
        let s = fb.to_string();
        if !cands.contains(&s) {
            cands.push(s);
        }
    }
    cands
}

pub fn inspect_amr_reader<R: Read + Seek>(mut reader: R, known_file_size: u64) -> Result<AmrPackagePreview, String> {
    let file_size = if known_file_size > 0 {
        known_file_size
    } else {
        let cur = reader.stream_position().unwrap_or(0);
        let end = reader.seek(std::io::SeekFrom::End(0)).unwrap_or(0);
        let _ = reader.seek(std::io::SeekFrom::Start(cur));
        end
    };

    let mut archive = ZipArchive::new(reader)
        .map_err(|e| format!("无法解析 .amr ZIP 包: {e}"))?;

    let mut manifest_idx: Option<usize> = None;
    let mut normalized_names: Vec<(usize, String, bool)> = Vec::with_capacity(archive.len());
    let mut abis: BTreeSet<String> = BTreeSet::new();
    let mut lib_subdirs: BTreeSet<String> = BTreeSet::new();

    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(|e| format!("读取 ZIP 目录项失败: {e}"))?;
        let norm = normalize_zip_name(f.name());
        let is_dir = f.is_dir() || norm.ends_with('/');
        if !is_dir && norm == "manifest.json" && manifest_idx.is_none() {
            manifest_idx = Some(i);
        }
        normalized_names.push((i, norm, is_dir));
    }

    let m_idx = manifest_idx.ok_or_else(|| ".amr 包中缺少根目录 manifest.json".to_string())?;
    let manifest_text = {
        let mut mf = archive.by_index(m_idx).map_err(|e| format!("读取 manifest.json 失败: {e}"))?;
        if mf.size() > MAX_MANIFEST_BYTES {
            return Err("manifest.json 体积异常过大".to_string());
        }
        let mut text = String::new();
        mf.read_to_string(&mut text)
            .map_err(|e| format!("读取 manifest.json 内容失败: {e}"))?;
        text
    };
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|e| format!("解析 manifest.json JSON 失败: {e}"))?;
    if !manifest.is_object() {
        return Err("manifest.json 根节点不是 JSON 对象".to_string());
    }

    let appid = json_str(&manifest, "appid");
    validate_appid(&appid)?;
    let app_name = {
        let n = json_str(&manifest, "appName");
        if !n.is_empty() {
            n
        } else {
            let n2 = json_str(&manifest, "name");
            if !n2.is_empty() { n2 } else { appid.clone() }
        }
    };
    let version = {
        let v = json_str(&manifest, "version");
        if v.is_empty() { "1.0.0".to_string() } else { v }
    };
    let category = extract_category(&manifest);
    let support_uninstall = manifest
        .get("props")
        .and_then(|p| p.get("supportUnInstall"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let cert_file_count = manifest
        .get("cert")
        .and_then(|v| v.as_object())
        .map(|m| m.len())
        .unwrap_or(0);

    // Inspect libs/**/*.so ELF headers
    for (idx, norm, is_dir) in &normalized_names {
        if *is_dir || !norm.starts_with("libs/") || !norm.ends_with(".so") {
            continue;
        }
        let rest = &norm["libs/".len()..];
        if let Some((sub, _)) = rest.split_once('/') {
            if !sub.is_empty() {
                lib_subdirs.insert(sub.to_string());
            }
        } else {
            lib_subdirs.insert(".".to_string());
        }
        if let Ok(mut entry) = archive.by_index(*idx) {
            let mut hdr = [0u8; 20];
            let mut got = 0usize;
            while got < hdr.len() {
                match entry.read(&mut hdr[got..]) {
                    Ok(0) => break,
                    Ok(n) => got += n,
                    Err(_) => break,
                }
            }
            if let Some(abi) = classify_elf_abi(&hdr[..got]) {
                abis.insert(abi.to_string());
            }
        }
    }

    // Extract icon bytes if present and small enough
    let mut icon_base64: Option<String> = None;
    for cand in icon_candidates_from_manifest(&manifest) {
        if let Some((idx, _, _)) = normalized_names.iter().find(|(_, n, d)| !*d && *n == cand) {
            if let Ok(mut entry) = archive.by_index(*idx) {
                if entry.size() > 0 && entry.size() <= MAX_ICON_BYTES {
                    let mut buf = Vec::with_capacity(entry.size() as usize);
                    if entry.read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                        icon_base64 = Some(BASE64_STD.encode(&buf));
                        break;
                    }
                }
            }
        }
    }

    let bl = check_install_blacklist(&appid, &app_name);
    let core_prot = is_core_non_overwritable_system_app(&appid, &category);

    Ok(AmrPackagePreview {
        appid,
        app_name,
        version,
        category,
        support_uninstall,
        file_size,
        icon_base64,
        detected_abis: abis.into_iter().collect(),
        lib_subdirs: lib_subdirs.into_iter().collect(),
        cert_file_count,
        blacklisted: bl.is_some(),
        blacklist_reason: bl.map(|b| b.reason.to_string()),
        core_protected: core_prot,
        core_protected_reason: if core_prot {
            Some("核心系统应用（桌面/下拉栏/输入法/引导）受保护，禁止覆盖安装".to_string())
        } else {
            None
        },
    })
}

pub fn inspect_amr_file(path: &Path) -> Result<AmrPackagePreview, String> {
    let f = File::open(path).map_err(|e| format!("无法打开 {}: {e}", path.display()))?;
    let sz = f.metadata().map(|m| m.len()).unwrap_or(0);
    inspect_amr_reader(f, sz)
}

pub fn extract_amr_to_dir(amr_path: &Path, stage_dir: &Path) -> Result<Value, String> {
    if stage_dir.exists() {
        fs::remove_dir_all(stage_dir)
            .map_err(|e| format!("清理临时解压目录 {} 失败: {e}", stage_dir.display()))?;
    }
    fs::create_dir_all(stage_dir)
        .map_err(|e| format!("创建临时解压目录 {} 失败: {e}", stage_dir.display()))?;

    let f = File::open(amr_path).map_err(|e| format!("无法打开 {}: {e}", amr_path.display()))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("无法解析 .amr ZIP: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("读取 ZIP 条目失败: {e}"))?;
        let norm = normalize_zip_name(entry.name());
        if norm.is_empty() || !is_safe_rel_path(&norm) {
            continue;
        }
        // Skip symlinks for safety
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                continue;
            }
        }
        let target = stage_dir.join(&norm);
        if entry.is_dir() || norm.ends_with('/') {
            fs::create_dir_all(&target)
                .map_err(|e| format!("创建目录 {} 失败: {e}", target.display()))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建父目录 {} 失败: {e}", parent.display()))?;
        }
        let mut out = File::create(&target)
            .map_err(|e| format!("创建文件 {} 失败: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("解压写入 {} 失败: {e}", target.display()))?;
        if norm.ends_with(".so") {
            set_unix_mode(&target, 0o755);
        } else if let Some(mode) = entry.unix_mode() {
            let perm = mode & 0o777;
            if perm != 0 {
                set_unix_mode(&target, perm);
            }
        }
    }

    let mf_path = stage_dir.join("manifest.json");
    let mf_text = fs::read_to_string(&mf_path)
        .map_err(|e| format!("解压后缺少或无法读取 manifest.json: {e}"))?;
    let manifest: Value = serde_json::from_str(&mf_text)
        .map_err(|e| format!("解析 manifest.json 失败: {e}"))?;
    if !manifest.is_object() {
        return Err("manifest.json 格式无效".to_string());
    }
    verify_amr_cert(stage_dir, &manifest)?;
    Ok(manifest)
}

pub fn verify_amr_cert(stage_dir: &Path, manifest: &Value) -> Result<(), String> {
    let Some(cert_obj) = manifest.get("cert").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    if cert_obj.is_empty() {
        return Ok(());
    }
    for (rel_raw, meta) in cert_obj {
        let rel = normalize_zip_name(rel_raw);
        if !is_safe_rel_path(&rel) {
            return Err(format!("[PMS] cert 含非法相对路径: {rel_raw}"));
        }
        let full = stage_dir.join(&rel);
        if !full.is_file() {
            return Err(format!("[PMS] cert 校验失败，缺少文件: {rel}"));
        }
        let expected_size = meta.get("size").and_then(|v| v.as_u64());
        let expected_md5 = meta.get("md5").and_then(|v| v.as_str());
        let bytes = fs::read(&full)
            .map_err(|e| format!("[PMS] cert 校验读取 {rel} 失败: {e}"))?;
        if let Some(sz) = expected_size {
            if bytes.len() as u64 != sz {
                return Err(format!(
                    "[PMS] cert 大小不匹配 {rel}: 实际 {} B != 期望 {} B",
                    bytes.len(),
                    sz
                ));
            }
        }
        if let Some(md5_hex) = expected_md5 {
            let mut hasher = Md5::new();
            hasher.update(&bytes);
            let digest = hasher.finalize();
            let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            if !actual.eq_ignore_ascii_case(md5_hex.trim()) {
                return Err(format!(
                    "[PMS] cert MD5 不匹配 {rel}: 实际 {actual} != 期望 {md5_hex}"
                ));
            }
        }
    }
    Ok(())
}

pub fn read_icon_base64(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(BASE64_STD.encode(&bytes))
}
