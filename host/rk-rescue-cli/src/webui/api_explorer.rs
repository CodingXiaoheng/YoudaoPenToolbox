use super::api_backup::{build_adb_backup_manifest_and_items, fetch_rescue_state_json};
use super::api_rescue::require_rescue_dev;
use super::http::{write_err, write_json, HttpRequest};
use super::usb_op_lock;
use crate::ops::sh_quote;
use rk_rescue_core::protocol::adb_helper;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::io::{Cursor, Write};
use std::net::TcpStream;

#[derive(Debug, Clone, Serialize)]
struct ExplorerEntryDto {
    name: String,
    remote_path: String,
    is_dir: bool,
    read_only: bool,
    size: u64,
    mode: u32,
}

pub(super) fn normalize_posix_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() || !raw.starts_with('/') || raw.chars().any(|c| c.is_control()) {
        return Err("路径必须是以 '/' 开头的绝对路径".into());
    }
    let mut segs: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("路径不允许包含 '..'".into());
        }
        segs.push(seg);
    }
    Ok(format!("/{}", segs.join("/")))
}

pub(super) fn validate_rescue_read_path(raw: &str) -> Result<String, String> {
    let norm = normalize_posix_path(raw)?;
    if norm == "/mnt/rescue_root"
        || norm.starts_with("/mnt/rescue_root/")
        || norm.starts_with("/run/device_logs/")
    {
        Ok(norm)
    } else {
        Err(format!("不允许访问该设备路径: {norm}"))
    }
}

pub(super) fn validate_rescue_write_path(
    raw: &str,
    allow_part_root_dir: bool,
) -> Result<String, String> {
    let norm = normalize_posix_path(raw)?;
    let Some(rel) = norm.strip_prefix("/mnt/rescue_root/") else {
        return Err("只允许修改 /mnt/rescue_root/<分区>/ 下的文件".into());
    };
    if rel.is_empty() {
        return Err("不能直接修改 /mnt/rescue_root 根目录".into());
    }
    if !allow_part_root_dir && !rel.contains('/') {
        return Err("不能重命名或删除顶层分区挂载点目录".into());
    }
    Ok(norm)
}

fn validate_single_name(name: &str) -> Result<String, String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean == "."
        || clean == ".."
        || clean.contains('/')
        || clean.contains('\\')
        || clean.chars().any(|c| c.is_control())
    {
        return Err("非法的文件或文件夹名称".into());
    }
    Ok(clean.to_string())
}

pub(super) fn api_explorer_list(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    let raw_path = req
        .query
        .get("path")
        .map(|s| s.as_str())
        .unwrap_or("/mnt/rescue_root");
    let dir_path = match validate_rescue_read_path(raw_path) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let raw_entries = match adb_helper::rescue_sync_list(&dev, &dir_path) {
        Ok(list) => list,
        Err(e) => return write_err(stream, 500, e),
    };

    let mut ro_mounts = HashSet::new();
    if let Ok(mounts) = adb_helper::rescue_shell(&dev, "cat /proc/mounts") {
        for line in mounts.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 && parts[1].starts_with("/mnt/rescue_root/") {
                if parts[3].split(',').any(|o| o == "ro") {
                    ro_mounts.insert(parts[1].to_string());
                }
            }
        }
    }

    let is_ro = |full: &str| -> bool {
        if full == "/mnt/rescue_root" || full.starts_with("/run/device_logs/") {
            return true;
        }
        ro_mounts
            .iter()
            .any(|mp| full == mp || full.starts_with(&format!("{mp}/")))
    };

    let mut entries: Vec<ExplorerEntryDto> = raw_entries
        .into_iter()
        .map(|e| {
            let full = format!("{}/{}", dir_path.trim_end_matches('/'), e.name);
            ExplorerEntryDto {
                read_only: is_ro(&full),
                name: e.name,
                remote_path: full,
                is_dir: e.is_dir,
                size: e.size,
                mode: e.mode & 0o777,
            }
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));

    write_json(stream, 200, &json!({ "entries": entries }))
}

pub(super) fn api_explorer_read_text(
    stream: &mut TcpStream,
    req: &HttpRequest,
) -> Result<(), String> {
    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    if req.query.get("manifest").map(|s| s.as_str()) == Some("1") {
        let rstate = fetch_rescue_state_json(&dev);
        let log_files =
            adb_helper::rescue_sync_list(&dev, "/run/device_logs").unwrap_or_default();
        let (manifest_json, _, _, _) = build_adb_backup_manifest_and_items(&rstate, &log_files);
        return write_json(stream, 200, &json!({ "content": manifest_json }));
    }

    let Some(raw_path) = req.query.get("path") else {
        return write_err(stream, 400, "缺少 path 参数");
    };
    let clean_path = match validate_rescue_read_path(raw_path) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };

    struct CappedBuf {
        buf: Vec<u8>,
        max: usize,
    }
    impl Write for CappedBuf {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let remain = self.max.saturating_sub(self.buf.len());
            if remain > 0 {
                let take = data.len().min(remain);
                self.buf.extend_from_slice(&data[..take]);
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut capped = CappedBuf {
        buf: Vec::new(),
        max: 1024 * 1024,
    };
    if let Err(e) = adb_helper::rescue_sync_pull_to_writer(&dev, &clean_path, &mut capped) {
        return write_err(stream, 500, e);
    }
    let content = String::from_utf8_lossy(&capped.buf).to_string();
    write_json(stream, 200, &json!({ "content": content }))
}

#[derive(Deserialize)]
struct WriteTextReq {
    path: String,
    content: String,
    #[serde(default)]
    mode: u32,
}

pub(super) fn api_explorer_write_text(
    stream: &mut TcpStream,
    req: &HttpRequest,
) -> Result<(), String> {
    let body: WriteTextReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let clean_path = match validate_rescue_write_path(&body.path, false) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    let mut reader = Cursor::new(body.content.as_bytes());
    let perm = if body.mode == 0 {
        0o644
    } else {
        body.mode & 0o777
    };
    match adb_helper::rescue_push_reader(&dev, &mut reader, &clean_path, perm) {
        Ok(written) => write_json(stream, 200, &json!({ "written": written })),
        Err(e) => write_err(stream, 500, e),
    }
}

pub(super) fn api_explorer_upload(
    stream: &mut TcpStream,
    req: &HttpRequest,
) -> Result<(), String> {
    let Some(raw_dir) = req.query.get("dir") else {
        return write_err(stream, 400, "缺少 dir 参数");
    };
    let Some(raw_name) = req.query.get("name") else {
        return write_err(stream, 400, "缺少 name 参数");
    };
    let clean_dir = match validate_rescue_write_path(raw_dir, true) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };
    let clean_name = match validate_single_name(raw_name) {
        Ok(n) => n,
        Err(e) => return write_err(stream, 400, e),
    };
    let target = format!("{}/{clean_name}", clean_dir.trim_end_matches('/'));

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let mut reader = Cursor::new(&req.body);
    match adb_helper::rescue_push_reader(&dev, &mut reader, &target, 0o644) {
        Ok(written) => write_json(stream, 200, &json!({ "written": written })),
        Err(e) => write_err(stream, 500, e),
    }
}

#[derive(Deserialize)]
struct MkdirReq {
    dir: String,
    name: String,
}

pub(super) fn api_explorer_mkdir(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    let body: MkdirReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let clean_dir = match validate_rescue_write_path(&body.dir, true) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };
    let clean_name = match validate_single_name(&body.name) {
        Ok(n) => n,
        Err(e) => return write_err(stream, 400, e),
    };
    let target = format!("{}/{clean_name}", clean_dir.trim_end_matches('/'));

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match adb_helper::rescue_shell(&dev, &format!("mkdir -p {}", sh_quote(&target))) {
        Ok(_) => write_json(stream, 200, &json!({ "ok": true })),
        Err(e) => write_err(stream, 500, e),
    }
}

#[derive(Deserialize)]
struct RenameReq {
    path: String,
    new_name: String,
}

pub(super) fn api_explorer_rename(
    stream: &mut TcpStream,
    req: &HttpRequest,
) -> Result<(), String> {
    let body: RenameReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let clean_path = match validate_rescue_write_path(&body.path, false) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };
    let clean_name = match validate_single_name(&body.new_name) {
        Ok(n) => n,
        Err(e) => return write_err(stream, 400, e),
    };
    let (parent, _) = clean_path.rsplit_once('/').ok_or("Invalid path")?;
    let target = format!("{parent}/{clean_name}");

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match adb_helper::rescue_shell(
        &dev,
        &format!("mv {} {}", sh_quote(&clean_path), sh_quote(&target)),
    ) {
        Ok(_) => write_json(stream, 200, &json!({ "ok": true })),
        Err(e) => write_err(stream, 500, e),
    }
}

#[derive(Deserialize)]
struct DeleteReq {
    path: String,
}

pub(super) fn api_explorer_delete(
    stream: &mut TcpStream,
    req: &HttpRequest,
) -> Result<(), String> {
    let body: DeleteReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let clean_path = match validate_rescue_write_path(&body.path, false) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 403, e),
    };

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match adb_helper::rescue_shell(&dev, &format!("rm -rf {}", sh_quote(&clean_path))) {
        Ok(_) => write_json(stream, 200, &json!({ "ok": true })),
        Err(e) => write_err(stream, 500, e),
    }
}
