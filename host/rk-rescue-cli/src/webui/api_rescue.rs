use super::http::{write_err, write_json, HttpRequest};
use super::{usb_op_lock, DeviceSummaryDto, RuntimeState, ServerContext};
use crate::ops::sh_quote;
use pen_pm_core::list_blacklist;
use rk_rescue_core::profile::ProfileStore;
use rk_rescue_core::protocol::adb_helper;
use rk_rescue_core::protocol::mtp_client::MtpClient;
use rk_rescue_core::usb::{DeviceMode, UsbDeviceInfo};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::TcpStream;
#[cfg(target_os = "windows")]
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn mode_name_and_label(mode: DeviceMode) -> (&'static str, &'static str) {
    match mode {
        DeviceMode::StockAdb => ("StockAdb", "原厂系统 ADB"),
        DeviceMode::Loader => ("Loader", "Rockusb Loader (可切 Maskrom)"),
        DeviceMode::Maskrom => ("Maskrom", "BootROM Maskrom (就绪可引导)"),
        DeviceMode::Fastboot => ("Fastboot", "RAM Fastboot (U-Boot 就绪)"),
        DeviceMode::RescueMtpAdb => ("RescueMtpAdb", "内存救援模式 (MTP + Root ADB)"),
    }
}

pub(super) fn to_device_dto(d: &UsbDeviceInfo) -> DeviceSummaryDto {
    let (mode, mode_label) = mode_name_and_label(d.mode);
    DeviceSummaryDto {
        vid: d.vid,
        pid: d.pid,
        vid_pid_hex: format!("{:04x}:{:04x}", d.vid, d.pid),
        bcd_usb_hex: format!("0x{:04x}", d.bcd_usb),
        mode: mode.to_string(),
        mode_label: mode_label.to_string(),
        product: d.product.clone(),
        serial: d.serial.clone(),
        driver_path: d.sysfs_path.clone(),
    }
}

pub(super) fn now_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let s = secs % 86400;
    format!("{:02}:{:02}:{:02}", (s / 3600 + 8) % 24, (s % 3600) / 60, s % 60)
}

pub(super) fn push_log(rt: &mut RuntimeState, msg: &str) {
    rt.boot_logs.push(format!("[{}] {}", now_hms(), msg));
    if rt.boot_logs.len() > 300 {
        let drop_n = rt.boot_logs.len() - 300;
        rt.boot_logs.drain(..drop_n);
    }
}

pub(super) fn require_rescue_dev() -> Result<UsbDeviceInfo, String> {
    let devs = rk_rescue_core::scan_devices()?;
    devs.into_iter()
        .find(|d| d.mode == DeviceMode::RescueMtpAdb)
        .ok_or_else(|| "尚未检测到处于内存救援模式 (2207:0019) 的设备".to_string())
}

pub(super) fn api_init(stream: &mut TcpStream, ctx: &ServerContext) -> Result<(), String> {
    let store = match ProfileStore::load(&ctx.profiles_dir) {
        Ok(s) => s,
        Err(e) => return write_err(stream, 500, format!("加载 profiles 目录失败: {e}")),
    };
    let profiles: Vec<Value> = store
        .profiles
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "display_name": p.display_name,
                "soc": p.soc,
            })
        })
        .collect();
    let bl: Vec<Value> = list_blacklist()
        .into_iter()
        .map(|b| json!({ "appid": b.appid, "name": b.name, "reason": b.reason }))
        .collect();
    let platform = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    write_json(
        stream,
        200,
        &json!({
            "platform": platform,
            "profiles": profiles,
            "blacklist": bl,
        }),
    )
}

pub(super) fn api_status(stream: &mut TcpStream, ctx: &ServerContext) -> Result<(), String> {
    if let Ok(_usb_guard) = usb_op_lock().try_lock() {
        if let Ok(primary) = rk_rescue_core::detect_primary_mode() {
            let mut rescue_info: Option<(String, Option<Value>, String)> = None;
            if let Some(ref d) = primary {
                if d.mode == DeviceMode::RescueMtpAdb {
                    let key = format!(
                        "{:04x}:{:04x}:{}",
                        d.vid,
                        d.pid,
                        d.serial.as_deref().unwrap_or("")
                    );
                    let already_cached = ctx
                        .runtime
                        .lock()
                        .ok()
                        .map(|rt| {
                            rt.cached_rescue_key.as_deref() == Some(key.as_str())
                                && rt.cached_rescue_state.is_some()
                        })
                        .unwrap_or(false);
                    if !already_cached {
                        let parsed =
                            adb_helper::rescue_shell(d, "cat /run/rescue_device.json 2>/dev/null")
                                .ok()
                                .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
                        let transport = if d
                            .interfaces
                            .iter()
                            .any(|i| i.class == 0x06 && i.subclass == 0x01 && i.protocol == 0x01)
                            && MtpClient::connect(d).is_ok()
                        {
                            "MTP".to_string()
                        } else {
                            "ADB".to_string()
                        };
                        rescue_info = Some((key, parsed, transport));
                    }
                }
            }

            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_device = primary.as_ref().map(to_device_dto);
                match primary {
                    Some(ref d) if d.mode == DeviceMode::RescueMtpAdb => {
                        if let Some((k, st, tr)) = rescue_info {
                            rt.cached_rescue_key = Some(k);
                            rt.cached_rescue_state = st;
                            rt.cached_transport = tr;
                        }
                    }
                    _ => {
                        rt.cached_rescue_key = None;
                        rt.cached_rescue_state = None;
                    }
                }
            }
        }
    }

    let rt = ctx.runtime.lock().map_err(|_| "Mutex poisoned")?;
    write_json(
        stream,
        200,
        &json!({
            "booting": rt.booting,
            "boot_percent": rt.boot_percent,
            "boot_message": rt.boot_message,
            "boot_error": rt.boot_error,
            "boot_logs": rt.boot_logs,
            "data_transport": rt.cached_transport,
            "device": rt.last_device,
            "rescue_state": rt.cached_rescue_state,
        }),
    )
}

#[derive(Deserialize)]
struct BootReq {
    profile_id: Option<String>,
}

pub(super) fn api_boot(
    stream: &mut TcpStream,
    ctx: &Arc<ServerContext>,
    req: &HttpRequest,
) -> Result<(), String> {
    let parsed: BootReq = serde_json::from_slice(&req.body).unwrap_or(BootReq { profile_id: None });
    {
        let mut rt = ctx.runtime.lock().map_err(|_| "Mutex poisoned")?;
        if rt.booting {
            return write_err(stream, 409, "引导任务已在运行中");
        }
        rt.booting = true;
        rt.boot_percent = 5;
        rt.boot_message = "正在等待并扫描词典笔 USB 连接…".to_string();
        rt.boot_error = None;
        let label = parsed.profile_id.as_deref().unwrap_or("自动智能探测");
        push_log(&mut rt, &format!("开始一键启动内存救援环境 (Profile: {label})"));
    }

    let ctx_bg = Arc::clone(ctx);
    let explicit_profile = parsed.profile_id.filter(|s| !s.trim().is_empty());
    thread::spawn(move || {
        let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        let pdir = ctx_bg.profiles_dir.clone();
        let res = rk_rescue_core::boot_to_rescue(
            &pdir,
            explicit_profile.as_deref(),
            |prog| {
                if let Ok(mut rt) = ctx_bg.runtime.lock() {
                    rt.boot_percent = prog.percent;
                    rt.boot_message = prog.message.clone();
                    push_log(&mut rt, &format!("[{:>3}%] {}", prog.percent, prog.message));
                }
            },
        );
        if let Ok(mut rt) = ctx_bg.runtime.lock() {
            rt.booting = false;
            match res {
                Ok(prof) => {
                    rt.boot_percent = 100;
                    rt.boot_message =
                        format!("内存救援已就绪: {} ({})", prof.display_name, prof.id);
                    push_log(
                        &mut rt,
                        &format!("[完成] 内存救援启动成功: {} ({})", prof.display_name, prof.id),
                    );
                }
                Err(e) => {
                    rt.boot_error = Some(e.clone());
                    push_log(&mut rt, &format!("[失败] {e}"));
                }
            }
        }
    });

    write_json(stream, 200, &json!({ "started": true }))
}

#[derive(Deserialize)]
struct RescueActionReq {
    action: String,
    #[serde(default)]
    target: String,
}

pub(super) fn api_rescue_action(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    req: &HttpRequest,
) -> Result<(), String> {
    let body: RescueActionReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;

    if body.action == "clear_logs" {
        if let Ok(mut rt) = ctx.runtime.lock() {
            rt.boot_logs.clear();
        }
        return write_json(stream, 200, &json!({ "output": "" }));
    }

    if body.action == "open_explorer" {
        #[cfg(target_os = "windows")]
        {
            let _ = Command::new("explorer.exe")
                .arg("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
                .spawn();
        }
        return write_json(stream, 200, &json!({ "output": "ok" }));
    }

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let res = match body.action.as_str() {
        "slot_info" => adb_helper::rescue_shell(&dev, "rescue-ctl slot-info"),
        "switch_slot" => {
            let t = body.target.trim().to_ascii_lowercase();
            if t != "a" && t != "b" {
                return write_err(stream, 400, "槽位必须是 a 或 b");
            }
            let r = adb_helper::rescue_shell(&dev, &format!("rescue-ctl switch-slot {t}"));
            if let (Ok(ref out), Ok(mut rt)) = (&r, ctx.runtime.lock()) {
                push_log(&mut rt, &format!("[槽位切换 -> {t}] {}", out.trim()));
            }
            r
        }
        "remount" => {
            let m = body.target.trim().to_ascii_lowercase();
            if m != "rw" && m != "ro" {
                return write_err(stream, 400, "挂载模式必须是 rw 或 ro");
            }
            let r = adb_helper::rescue_shell(&dev, &format!("rescue-ctl remount {m} all"));
            if let (Ok(ref out), Ok(mut rt)) = (&r, ctx.runtime.lock()) {
                push_log(&mut rt, &format!("[重新挂载 {m}] {}", out.trim()));
            }
            r
        }
        "reboot" => {
            let m = match body.target.trim() {
                "normal" | "loader" | "recovery" | "fastboot" => body.target.trim(),
                _ => "normal",
            };
            let _ = adb_helper::rescue_reboot(&dev, m);
            if let Ok(mut rt) = ctx.runtime.lock() {
                rt.last_device = None;
                rt.cached_rescue_key = None;
                rt.cached_rescue_state = None;
                rt.boot_percent = 0;
                push_log(&mut rt, &format!("[重启] 已发送重启指令 ({m})"));
            }
            Ok(format!("reboot:{m}"))
        }
        other => return write_err(stream, 400, format!("未知操作: {other}")),
    };

    match res {
        Ok(out) => write_json(stream, 200, &json!({ "output": out })),
        Err(e) => write_err(stream, 500, e),
    }
}

#[derive(Deserialize)]
struct TerminalExecReq {
    #[serde(default)]
    cwd: String,
    command: String,
}

pub(super) fn api_terminal_exec(stream: &mut TcpStream, req: &HttpRequest) -> Result<(), String> {
    let body: TerminalExecReq =
        serde_json::from_slice(&req.body).map_err(|e| format!("invalid JSON: {e}"))?;
    let cur_cwd = if body.cwd.trim().is_empty() {
        "/"
    } else {
        body.cwd.trim()
    };
    let trimmed = body.command.trim();
    if trimmed.is_empty() {
        return write_json(stream, 200, &json!({ "output": "", "cwd": cur_cwd }));
    }

    let _usb_guard = usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dev = match require_rescue_dev() {
        Ok(d) => d,
        Err(e) => return write_err(stream, 400, e),
    };

    let wrapped = format!(
        "cd {} 2>/dev/null || cd /; {}; printf '\\n__RK_CWD__:%s\\n' \"$(pwd)\"",
        sh_quote(cur_cwd),
        trimmed
    );
    match adb_helper::rescue_shell(&dev, &wrapped) {
        Ok(resp) => {
            if let Some((out_body, rest)) = resp.rsplit_once("__RK_CWD__:") {
                let next_cwd = rest.trim();
                let final_cwd = if next_cwd.is_empty() { cur_cwd } else { next_cwd };
                let clean = out_body.strip_suffix('\n').unwrap_or(out_body);
                let clean = clean.strip_suffix('\r').unwrap_or(clean);
                write_json(stream, 200, &json!({ "output": clean, "cwd": final_cwd }))
            } else {
                write_json(stream, 200, &json!({ "output": resp, "cwd": cur_cwd }))
            }
        }
        Err(e) => write_err(stream, 500, e),
    }
}
