use super::api_rescue::{push_log, require_rescue_dev};
use super::http::{write_err, write_json, HttpRequest};
use super::{usb_op_lock, ServerContext};
use crate::ops::{
    fetch_installed_apps, parse_miniapp_json_value, set_amr_desktop_on_device, sh_quote,
    uninstall_amr_on_device,
};
use pen_pm_core::inspect_amr_reader;
use rk_rescue_core::protocol::adb_helper;
use serde::Deserialize;
use serde_json::json;
use std::io::Cursor;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU32, Ordering};

static WEB_UPLOAD_SEQ: AtomicU32 = AtomicU32::new(1);

pub(super) fn api_apps_list(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    let include_icons = req
        .query
        .get("include_icons")
        .map(|v| v == "1")
        .unwrap_or(true);
    let include_hidden = req
        .query
        .get("include_hidden")
        .map(|v| v == "1")
        .unwrap_or(false);
    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match fetch_installed_apps(&dev, include_icons, include_hidden) {
        Ok(resp) => {
            let val = serde_json::to_value(resp).map_err(|e| e.to_string())?;
            write_json(stream, 200, &val)
        }
        Err(e) => write_err(stream, 500, e),
    }
}

pub(super) fn api_amr_inspect(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    if req.body.is_empty() {
        return write_err(stream, 400, "上传的 .amr 文件为空");
    }
    let cursor = Cursor::new(&req.body);
    match inspect_amr_reader(cursor, req.body.len() as u64) {
        Ok(prev) => {
            let val = serde_json::to_value(prev).map_err(|e| e.to_string())?;
            write_json(stream, 200, &val)
        }
        Err(e) => write_err(stream, 400, e),
    }
}

pub(super) fn api_apps_install(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    req: &HttpRequest,
) -> Result<(), String> {
    if req.body.is_empty() {
        return write_err(stream, 400, "上传的 .amr 数据为空");
    }
    let force_arch = req
        .query
        .get("force_arch")
        .map(|v| v == "1")
        .unwrap_or(false);
    let prev = match inspect_amr_reader(Cursor::new(&req.body), req.body.len() as u64) {
        Ok(p) => p,
        Err(e) => return write_err(stream, 400, e),
    };
    if prev.blacklisted {
        return write_err(
            stream,
            403,
            prev.blacklist_reason
                .unwrap_or_else(|| format!("付费应用 {} 命中内置黑名单，禁止安装", prev.appid)),
        );
    }
    if prev.core_protected {
        return write_err(
            stream,
            403,
            prev.core_protected_reason
                .unwrap_or_else(|| format!("核心系统应用 {} 受保护，禁止覆盖安装", prev.appid)),
        );
    }

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let pick_dir_cmd = "for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d \"$d\" ] && mkdir -p \"$d/.pentoolbox_tmp\" 2>/dev/null && [ -w \"$d/.pentoolbox_tmp\" ]; then printf '%s\\n' \"$d/.pentoolbox_tmp\"; exit 0; fi; done; rescue-ctl remount rw all >/dev/null 2>&1 || true; for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d \"$d\" ] && mkdir -p \"$d/.pentoolbox_tmp\" 2>/dev/null && [ -w \"$d/.pentoolbox_tmp\" ]; then printf '%s\\n' \"$d/.pentoolbox_tmp\"; exit 0; fi; done; exit 1";
    let stage_dir = match adb_helper::rescue_shell(&dev, pick_dir_cmd) {
        Ok(s) => s.trim().to_string(),
        Err(e) => return write_err(stream, 500, format!("探测救援临时目录失败: {e}")),
    };
    if !stage_dir.starts_with('/') {
        return write_err(stream, 500, "救援设备上未找到可写临时目录");
    }

    let seq = WEB_UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let remote_amr = format!("{stage_dir}/webui_{}_{}.amr", std::process::id(), seq);
    let mut reader = Cursor::new(&req.body);
    if let Err(e) = adb_helper::rescue_push_reader(&dev, &mut reader, &remote_amr, 0o644) {
        return write_err(stream, 500, format!("推送安装包失败: {e}"));
    }

    let force_flag = if force_arch { " --force-arch" } else { "" };
    let shell_cmd = format!(
        "miniapp_cli install --json{force_flag} {}; rc=$?; rm -f {}; exit $rc",
        sh_quote(&remote_amr),
        sh_quote(&remote_amr)
    );
    let out = match adb_helper::rescue_shell(&dev, &shell_cmd) {
        Ok(s) => s,
        Err(e) => return write_err(stream, 500, format!("离线安装命令执行失败: {e}")),
    };
    match parse_miniapp_json_value(&out, "offline install") {
        Ok(val) => {
            if let Ok(mut rt) = ctx.runtime.lock() {
                push_log(
                    &mut rt,
                    &format!("[安装成功] {} ({}) v{}", prev.app_name, prev.appid, prev.version),
                );
            }
            write_json(stream, 200, &val)
        }
        Err(e) => write_err(stream, 400, e),
    }
}

#[derive(Deserialize)]
struct UninstallReq {
    appid: String,
    #[serde(default)]
    purge_data: bool,
}

pub(super) fn api_apps_uninstall(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    req: &HttpRequest,
) -> Result<(), String> {
    let body: UninstallReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match uninstall_amr_on_device(&dev, &body.appid, body.purge_data) {
        Ok((resp, _)) => {
            if let Ok(mut rt) = ctx.runtime.lock() {
                push_log(&mut rt, &format!("[卸载成功] {}", body.appid));
            }
            let val = serde_json::to_value(resp).map_err(|e| e.to_string())?;
            write_json(stream, 200, &val)
        }
        Err(e) => write_err(stream, 400, e),
    }
}

#[derive(Deserialize)]
struct DesktopReq {
    appid: String,
    show: bool,
}

pub(super) fn api_apps_desktop(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    let body: DesktopReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };
    match set_amr_desktop_on_device(&dev, &body.appid, body.show) {
        Ok(_) => write_json(stream, 200, &json!({ "ok": true })),
        Err(e) => write_err(stream, 400, e),
    }
}
