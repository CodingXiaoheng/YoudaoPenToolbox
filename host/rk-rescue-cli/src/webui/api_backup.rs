use super::api_explorer::validate_rescue_read_path;
use super::api_rescue::require_rescue_dev;
use super::http::{write_err, write_json, HttpRequest};
use super::{usb_op_lock, BackupChecksumDto, ServerContext};
use rk_rescue_core::protocol::adb_helper;
use rk_rescue_core::protocol::mtp_client::MtpClient;
use rk_rescue_core::usb::UsbDeviceInfo;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Write};
use std::net::TcpStream;

const STORAGE_BACKUP_ID: u32 = 0x0002_0001;
const ROOT_PARENT: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, Serialize)]
pub(super) struct BackupItemDto {
    kind: String, // "block" | "file" | "mtp" | "manifest"
    name: String,
    full_path: String,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    dev_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mtp_handle: Option<u32>,
}

pub(super) fn build_adb_backup_manifest_and_items(
    rescue_state: &Value,
    log_entries: &[adb_helper::AdbDirEntry],
) -> (
    String,
    Vec<BackupItemDto>,
    Vec<BackupItemDto>,
    Vec<BackupItemDto>,
) {
    let mut logs = Vec::new();
    let mut whole_images = Vec::new();
    let mut part_images = Vec::new();
    let mut manifest_entries = Vec::new();

    for lf in log_entries {
        if lf.is_dir {
            continue;
        }
        logs.push(BackupItemDto {
            kind: "file".into(),
            name: lf.name.clone(),
            full_path: format!("00_Device_Logs/{}", lf.name),
            size: lf.size,
            dev_path: None,
            remote_path: Some(format!("/run/device_logs/{}", lf.name)),
            mtp_handle: None,
        });
    }

    let disk_dev = rescue_state
        .get("disk_dev")
        .and_then(|v| v.as_str())
        .unwrap_or("/dev/mmcblk0")
        .to_string();
    let disk_size = rescue_state
        .get("disk_size_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let partitions = rescue_state
        .get("partitions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let boot_parts = rescue_state
        .get("boot_parts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut add_slice = |target: &mut Vec<BackupItemDto>, rel: &str, name: &str, dev_p: &str, len: u64| {
        if len == 0 {
            return;
        }
        target.push(BackupItemDto {
            kind: "block".into(),
            name: name.into(),
            full_path: rel.into(),
            size: len,
            dev_path: Some(dev_p.into()),
            remote_path: None,
            mtp_handle: None,
        });
        manifest_entries.push(json!({
            "path": rel,
            "source": dev_p,
            "offset": 0,
            "size_bytes": len,
        }));
    };

    let head_len = disk_size.min(4 * 1024 * 1024);
    if head_len > 0 {
        add_slice(
            &mut whole_images,
            "01_gpt_and_loader_4MB.img",
            "01_gpt_and_loader_4MB.img",
            &disk_dev,
            head_len,
        );
    }

    let bootchain_end_sec = partitions
        .iter()
        .find(|p| {
            matches!(
                p.get("name").and_then(|v| v.as_str()),
                Some("system_a" | "system" | "rootfs" | "super")
            )
        })
        .and_then(|p| p.get("start_sector").and_then(|v| v.as_u64()))
        .unwrap_or(262_144);
    let bootchain_len = (bootchain_end_sec * 512).min(disk_size);
    if bootchain_len > head_len {
        add_slice(
            &mut whole_images,
            "02_bootchain_backup.img",
            "02_bootchain_backup.img",
            &disk_dev,
            bootchain_len,
        );
    }

    let non_ud_end_sec = partitions
        .iter()
        .filter(|p| p.get("name").and_then(|v| v.as_str()) != Some("userdisk"))
        .filter_map(|p| {
            let st = p.get("start_sector")?.as_u64()?;
            let sc = p.get("sectors")?.as_u64()?;
            Some(st + sc)
        })
        .max()
        .unwrap_or(0);
    let no_ud_len = if non_ud_end_sec > 0 {
        (non_ud_end_sec * 512).min(disk_size)
    } else {
        (disk_size / 512) * 512
    };
    if no_ud_len > 0 && no_ud_len < disk_size {
        add_slice(
            &mut whole_images,
            "03_firmware_without_userdisk.img",
            "03_firmware_without_userdisk.img",
            &disk_dev,
            no_ud_len,
        );
    }

    if disk_size > 0 {
        add_slice(
            &mut whole_images,
            "04_full_emmc_raw.img",
            "04_full_emmc_raw.img",
            &disk_dev,
            disk_size,
        );
    }

    for p in &partitions {
        let Some(name) = p.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(dev_name) = p.get("dev_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let sz = p.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
        let fname = format!("{name}.img");
        add_slice(
            &mut part_images,
            &format!("Partitions/{fname}"),
            &fname,
            &format!("/dev/{dev_name}"),
            sz,
        );
    }

    for bp in &boot_parts {
        let Some(dev_name) = bp.get("dev_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let sz = bp.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
        let fname = format!("{dev_name}.img");
        add_slice(
            &mut part_images,
            &format!("Partitions/{fname}"),
            &fname,
            &format!("/dev/{dev_name}"),
            sz,
        );
    }

    let manifest_json =
        serde_json::to_string_pretty(&manifest_entries).unwrap_or_else(|_| "[]".into());
    logs.insert(
        0,
        BackupItemDto {
            kind: "manifest".into(),
            name: "00_backup_manifest.json".into(),
            full_path: "00_backup_manifest.json".into(),
            size: manifest_json.len() as u64,
            dev_path: None,
            remote_path: None,
            mtp_handle: None,
        },
    );

    (manifest_json, logs, whole_images, part_images)
}

pub(super) fn fetch_rescue_state_json(dev: &UsbDeviceInfo) -> Value {
    adb_helper::rescue_shell(dev, "cat /run/rescue_device.json 2>/dev/null")
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
        .unwrap_or_else(|| json!({}))
}

pub(super) fn api_backup_catalog(stream: &mut TcpStream, ctx: &ServerContext) -> Result<(), String> {
    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    if let Ok(mut mtp) = MtpClient::connect(&dev) {
        if let Ok(root_entries) = mtp.list_children(STORAGE_BACKUP_ID, ROOT_PARENT) {
            let mut logs = Vec::new();
            let mut whole_images = Vec::new();
            let mut part_images = Vec::new();
            for item in root_entries {
                if !item.is_dir {
                    let dto = BackupItemDto {
                        kind: "mtp".into(),
                        name: item.name.clone(),
                        full_path: item.name.clone(),
                        size: item.size,
                        dev_path: None,
                        remote_path: None,
                        mtp_handle: Some(item.handle),
                    };
                    if item.name.ends_with(".img") {
                        whole_images.push(dto);
                    } else {
                        logs.push(dto);
                    }
                } else if item.name == "00_Device_Logs" {
                    if let Ok(kids) = mtp.list_children(STORAGE_BACKUP_ID, item.handle) {
                        for k in kids.into_iter().filter(|x| !x.is_dir) {
                            logs.push(BackupItemDto {
                                kind: "mtp".into(),
                                full_path: format!("00_Device_Logs/{}", k.name),
                                name: k.name,
                                size: k.size,
                                dev_path: None,
                                remote_path: Some(format!("/run/device_logs/{}", k.full_path)),
                                mtp_handle: Some(k.handle),
                            });
                        }
                    }
                } else if item.name == "Partitions" {
                    if let Ok(kids) = mtp.list_children(STORAGE_BACKUP_ID, item.handle) {
                        for k in kids.into_iter().filter(|x| !x.is_dir) {
                            part_images.push(BackupItemDto {
                                kind: "mtp".into(),
                                full_path: format!("Partitions/{}", k.name),
                                name: k.name,
                                size: k.size,
                                dev_path: None,
                                remote_path: None,
                                mtp_handle: Some(k.handle),
                            });
                        }
                    }
                }
            }
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.cached_transport = "MTP".into();
            }
            return write_json(
                stream,
                200,
                &json!({
                    "transport": "MTP",
                    "logs": logs,
                    "whole_images": whole_images,
                    "part_images": part_images,
                }),
            );
        }
    }

    let rstate = fetch_rescue_state_json(&dev);
    let log_files = adb_helper::rescue_sync_list(&dev, "/run/device_logs").unwrap_or_default();
    let (_manifest, logs, whole_images, part_images) =
        build_adb_backup_manifest_and_items(&rstate, &log_files);
    if let Ok(mut rt) = ctx.runtime.lock() {
        rt.cached_transport = "ADB".into();
    }
    write_json(
        stream,
        200,
        &json!({
            "transport": "ADB",
            "logs": logs,
            "whole_images": whole_images,
            "part_images": part_images,
        }),
    )
}

fn sanitize_download_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("download.bin");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '\\' | '/') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if clean.is_empty() {
        "download.bin".into()
    } else {
        clean
    }
}

pub(super) fn api_backup_stream(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    req: &HttpRequest,
) -> Result<(), String> {
    let kind = req.query.get("kind").map(|s| s.as_str()).unwrap_or("");
    let name = sanitize_download_filename(
        req.query
            .get("name")
            .map(|s| s.as_str())
            .unwrap_or("backup.img"),
    );

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let _ = stream.set_write_timeout(None);

    match kind {
        "manifest" => {
            let rstate = fetch_rescue_state_json(&dev);
            let log_files =
                adb_helper::rescue_sync_list(&dev, "/run/device_logs").unwrap_or_default();
            let (manifest_json, _, _, _) = build_adb_backup_manifest_and_items(&rstate, &log_files);
            let data = manifest_json.as_bytes();
            let mut hasher = Sha256::new();
            hasher.update(data);
            let sha: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_checksum = Some(BackupChecksumDto {
                    name: name.clone(),
                    bytes: data.len() as u64,
                    sha256: sha,
                });
            }
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                data.len()
            );
            stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
            stream.write_all(data).map_err(|e| e.to_string())?;
            stream.flush().map_err(|e| e.to_string())
        }
        "mtp" => {
            let handle = req
                .query
                .get("mtp_handle")
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| "Missing mtp_handle".to_string());
            let Ok(h) = handle else {
                return write_err(stream, 400, "缺少 mtp_handle 参数");
            };
            let expected_size = req
                .query
                .get("size")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let mut mtp = match MtpClient::connect(&dev) {
                Ok(m) => m,
                Err(e) => return write_err(stream, 500, e),
            };
            let len_hdr = if expected_size > 0 {
                format!("Content-Length: {expected_size}\r\n")
            } else {
                String::new()
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n{len_hdr}Content-Disposition: attachment; filename=\"{name}\"\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
            let mut bw = BufWriter::with_capacity(256 * 1024, stream);
            let (bytes, sha) = mtp.pull_to_writer(h, 0, None, &mut bw)?;
            bw.flush().map_err(|e| e.to_string())?;
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_checksum = Some(BackupChecksumDto {
                    name,
                    bytes,
                    sha256: sha,
                });
            }
            Ok(())
        }
        "block" => {
            let Some(dev_path) = req.query.get("dev_path") else {
                return write_err(stream, 400, "缺少 dev_path 参数");
            };
            let Some(size_bytes) = req.query.get("size").and_then(|s| s.parse::<u64>().ok()) else {
                return write_err(stream, 400, "缺少有效的 size 参数");
            };
            if !dev_path.starts_with("/dev/") || size_bytes == 0 {
                return write_err(stream, 400, "非法的块设备参数");
            }
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size_bytes}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
            let mut bw = BufWriter::with_capacity(256 * 1024, stream);
            let (bytes, sha) =
                adb_helper::rescue_pull_block_to_writer(&dev, dev_path, size_bytes, &mut bw)?;
            bw.flush().map_err(|e| e.to_string())?;
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_checksum = Some(BackupChecksumDto {
                    name,
                    bytes,
                    sha256: sha,
                });
            }
            Ok(())
        }
        "file" => {
            let Some(remote_path) = req.query.get("remote_path") else {
                return write_err(stream, 400, "缺少 remote_path 参数");
            };
            let clean_path = match validate_rescue_read_path(remote_path) {
                Ok(p) => p,
                Err(e) => return write_err(stream, 403, e),
            };
            let expected_size = req
                .query
                .get("size")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let len_hdr = if expected_size > 0 {
                format!("Content-Length: {expected_size}\r\n")
            } else {
                String::new()
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n{len_hdr}Content-Disposition: attachment; filename=\"{name}\"\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
            let mut bw = BufWriter::with_capacity(128 * 1024, stream);
            let (bytes, sha) =
                adb_helper::rescue_sync_pull_to_writer(&dev, &clean_path, &mut bw)?;
            bw.flush().map_err(|e| e.to_string())?;
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_checksum = Some(BackupChecksumDto {
                    name,
                    bytes,
                    sha256: sha,
                });
            }
            Ok(())
        }
        other => write_err(stream, 400, format!("不支持的导出类型: {other}")),
    }
}

pub(super) fn api_backup_last_checksum(
    stream: &mut TcpStream,
    ctx: &ServerContext,
) -> Result<(), String> {
    let rt = ctx.runtime.lock().map_err(|_| "Mutex poisoned")?;
    match &rt.last_checksum {
        Some(cs) => {
            let val = serde_json::to_value(cs).map_err(|e| e.to_string())?;
            write_json(stream, 200, &val)
        }
        None => write_json(stream, 200, &json!({})),
    }
}
