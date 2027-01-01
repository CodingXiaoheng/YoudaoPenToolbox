mod api_apps;
mod api_backup;
mod api_explorer;
mod api_rescue;
mod http;

use api_apps::{
    api_amr_inspect, api_apps_desktop, api_apps_install, api_apps_list, api_apps_uninstall,
};
use api_backup::{api_backup_catalog, api_backup_last_checksum, api_backup_stream};
use api_explorer::{
    api_explorer_delete, api_explorer_list, api_explorer_mkdir, api_explorer_read_text,
    api_explorer_rename, api_explorer_upload, api_explorer_write_text,
};
use api_rescue::{api_boot, api_init, api_rescue_action, api_status, api_terminal_exec, now_hms};
use http::{
    generate_session_token, read_http_request, validate_host_header, validate_token, write_err,
    write_response,
};
use rk_rescue_core::profile::ProfileStore;
use serde::Serialize;
use serde_json::Value;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const ASSET_HTML: &str = include_str!("../../../../web/webui/index.html");
const ASSET_JS: &str = include_str!("../../../../web/webui/app.js");
const ASSET_CSS: &str = include_str!("../../../../web/src/styles.css");
const ASSET_FAVICON: &str = include_str!("../../../../web/src/favicon.svg");
pub const ASSET_LICENSE: &str = include_str!("../../../../LICENSE");
pub const ASSET_NOTICES: &str = include_str!("../../../../THIRD_PARTY_NOTICES.md");

static USB_OP_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn usb_op_lock() -> &'static Mutex<()> {
    USB_OP_LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Clone)]
pub struct WebUiHandle {
    #[cfg(test)]
    pub port: u16,
    pub url: String,
}

impl WebUiHandle {
    pub fn open_in_browser(&self) {
        open_browser_url(&self.url);
    }
}

pub fn open_browser_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let ok = Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .is_ok();
        if !ok {
            let _ = Command::new("cmd.exe")
                .args(["/C", "start", "", url])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct DeviceSummaryDto {
    pub vid: u16,
    pub pid: u16,
    pub vid_pid_hex: String,
    pub bcd_usb_hex: String,
    pub mode: String,
    pub mode_label: String,
    pub product: Option<String>,
    pub serial: Option<String>,
    pub driver_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct BackupChecksumDto {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

pub(super) struct RuntimeState {
    pub booting: bool,
    pub boot_percent: u8,
    pub boot_message: String,
    pub boot_error: Option<String>,
    pub boot_logs: Vec<String>,
    pub last_device: Option<DeviceSummaryDto>,
    pub cached_rescue_key: Option<String>,
    pub cached_rescue_state: Option<Value>,
    pub cached_transport: String,
    pub last_checksum: Option<BackupChecksumDto>,
}

pub(super) struct ServerContext {
    pub port: u16,
    pub token: String,
    pub profiles_dir: PathBuf,
    pub runtime: Mutex<RuntimeState>,
}

fn bind_loopback_listener(preferred_port: Option<u16>) -> Result<TcpListener, String> {
    if let Some(p) = preferred_port {
        return TcpListener::bind(("127.0.0.1", p))
            .map_err(|e| format!("无法绑定本地端口 127.0.0.1:{p}: {e}"));
    }
    for port in 17890..=17899 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", port)) {
            return Ok(l);
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("无法绑定本地回环端口 127.0.0.1: {e}"))
}

pub fn start_webui_background(
    profiles_dir: PathBuf,
    preferred_port: Option<u16>,
    auto_open: bool,
) -> Result<WebUiHandle, String> {
    let listener = bind_loopback_listener(preferred_port)?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?
        .port();
    let token = generate_session_token();
    let ctx = Arc::new(ServerContext {
        port,
        token,
        profiles_dir,
        runtime: Mutex::new(RuntimeState {
            booting: false,
            boot_percent: 0,
            boot_message: String::new(),
            boot_error: None,
            boot_logs: vec![format!(
                "[{}] 本地 WebUI 服务已就绪 (127.0.0.1:{port})。",
                now_hms()
            )],
            last_device: None,
            cached_rescue_key: None,
            cached_rescue_state: None,
            cached_transport: "ADB".to_string(),
            last_checksum: None,
        }),
    });

    thread::spawn(move || {
        for incoming in listener.incoming() {
            if let Ok(stream) = incoming {
                let ctx_clone = Arc::clone(&ctx);
                thread::spawn(move || {
                    let _ = handle_connection(stream, &ctx_clone);
                });
            }
        }
    });

    let handle = WebUiHandle {
        #[cfg(test)]
        port,
        url: format!("http://127.0.0.1:{port}/"),
    };
    if auto_open {
        handle.open_in_browser();
    }
    Ok(handle)
}

pub fn run_webui_blocking(
    profiles_dir: PathBuf,
    preferred_port: Option<u16>,
    auto_open: bool,
) -> Result<(), String> {
    let _store = ProfileStore::load(&profiles_dir)?;
    let handle = start_webui_background(profiles_dir, preferred_port, auto_open)?;
    println!("YoudaoPenToolbox 本地 WebUI 已启动: {}", handle.url);
    println!("按 Ctrl+C 停止服务。");
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

fn handle_connection(mut stream: TcpStream, ctx: &Arc<ServerContext>) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    let req = read_http_request(&mut stream)?;

    if !validate_host_header(&req, ctx.port) {
        return write_err(&mut stream, 403, "Forbidden Host header");
    }

    if !req.path.starts_with("/api/") {
        return match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/" | "/index.html") => {
                let html = ASSET_HTML.replace("__PEN_WEBUI_TOKEN__", &ctx.token);
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    "text/html; charset=utf-8",
                    html.as_bytes(),
                )
            }
            ("GET", "/styles.css") => write_response(
                &mut stream,
                200,
                "OK",
                "text/css; charset=utf-8",
                ASSET_CSS.as_bytes(),
            ),
            ("GET", "/app.js") => write_response(
                &mut stream,
                200,
                "OK",
                "application/javascript; charset=utf-8",
                ASSET_JS.as_bytes(),
            ),
            ("GET", "/favicon.svg") => write_response(
                &mut stream,
                200,
                "OK",
                "image/svg+xml",
                ASSET_FAVICON.as_bytes(),
            ),
            ("GET", "/LICENSE") => write_response(
                &mut stream,
                200,
                "OK",
                "text/plain; charset=utf-8",
                ASSET_LICENSE.as_bytes(),
            ),
            ("GET", "/THIRD_PARTY_NOTICES.md") => write_response(
                &mut stream,
                200,
                "OK",
                "text/plain; charset=utf-8",
                ASSET_NOTICES.as_bytes(),
            ),
            _ => write_err(&mut stream, 404, "Not found"),
        };
    }

    if !validate_token(&req, &ctx.token) {
        return write_err(&mut stream, 403, "Invalid or missing WebUI session token");
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/init") => api_init(&mut stream, ctx),
        ("GET", "/api/status") => api_status(&mut stream, ctx),
        ("POST", "/api/boot") => api_boot(&mut stream, ctx, &req),
        ("POST", "/api/rescue/action") => api_rescue_action(&mut stream, ctx, &req),
        ("GET", "/api/apps") => api_apps_list(&mut stream, &req),
        ("POST", "/api/amr/inspect") => api_amr_inspect(&mut stream, &req),
        ("POST", "/api/apps/install") => api_apps_install(&mut stream, ctx, &req),
        ("POST", "/api/apps/uninstall") => api_apps_uninstall(&mut stream, ctx, &req),
        ("POST", "/api/apps/desktop") => api_apps_desktop(&mut stream, &req),
        ("GET", "/api/backup/catalog") => api_backup_catalog(&mut stream, ctx),
        ("GET", "/api/backup/stream") => api_backup_stream(&mut stream, ctx, &req),
        ("GET", "/api/backup/last-checksum") => api_backup_last_checksum(&mut stream, ctx),
        ("GET", "/api/explorer/list") => api_explorer_list(&mut stream, &req),
        ("GET", "/api/explorer/read-text") => api_explorer_read_text(&mut stream, &req),
        ("POST", "/api/explorer/write-text") => api_explorer_write_text(&mut stream, &req),
        ("POST", "/api/explorer/upload") => api_explorer_upload(&mut stream, &req),
        ("POST", "/api/explorer/mkdir") => api_explorer_mkdir(&mut stream, &req),
        ("POST", "/api/explorer/rename") => api_explorer_rename(&mut stream, &req),
        ("POST", "/api/explorer/delete") => api_explorer_delete(&mut stream, &req),
        ("POST", "/api/terminal/exec") => api_terminal_exec(&mut stream, &req),
        _ => write_err(&mut stream, 404, format!("Unknown API endpoint {}", req.path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_explorer::{validate_rescue_read_path, validate_rescue_write_path};
    use rk_rescue_core::profile::default_profiles_dir;
    use std::io::{Read, Write};

    #[test]
    fn rescue_path_validation_confines_traversal_and_mountpoints() {
        assert_eq!(
            validate_rescue_read_path("/mnt/rescue_root/userdata/miniapp").unwrap(),
            "/mnt/rescue_root/userdata/miniapp"
        );
        assert_eq!(
            validate_rescue_read_path("/run/device_logs/rk_rescue_boot.log").unwrap(),
            "/run/device_logs/rk_rescue_boot.log"
        );
        assert!(validate_rescue_read_path("/mnt/rescue_root/../etc/passwd").is_err());
        assert!(validate_rescue_read_path("/etc/shadow").is_err());

        // Cannot delete/rename top-level mountpoints (/mnt/rescue_root/userdata)
        assert!(validate_rescue_write_path("/mnt/rescue_root", false).is_err());
        assert!(validate_rescue_write_path("/mnt/rescue_root/userdata", false).is_err());
        assert!(validate_rescue_write_path("/mnt/rescue_root/userdata", true).is_ok());
        assert_eq!(
            validate_rescue_write_path("/mnt/rescue_root/userdata/test.txt", false).unwrap(),
            "/mnt/rescue_root/userdata/test.txt"
        );
    }

    #[test]
    fn webui_server_serves_assets_enforces_token_and_host_and_inspects_blacklist() {
        let pdir = default_profiles_dir();
        let handle = start_webui_background(pdir, None, false).unwrap();

        // 1. Fetch index.html and extract embedded session token
        let mut s = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            handle.port
        )
        .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
        let marker = "<meta name=\"pen-token\" content=\"";
        let pos = resp.find(marker).expect("token meta tag present") + marker.len();
        let token = &resp[pos..pos + 32];
        assert_eq!(token.len(), 32);

        // 2. Host header DNS-rebinding rejection
        let mut s_evil = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s_evil,
            "GET /api/init HTTP/1.1\r\nHost: evil.example.com\r\nX-Pen-Token: {token}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut resp_evil = String::new();
        s_evil.read_to_string(&mut resp_evil).unwrap();
        assert!(resp_evil.starts_with("HTTP/1.1 403 Forbidden"));

        // 3. Missing token rejection on /api/init
        let mut s_unauth = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s_unauth,
            "GET /api/init HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            handle.port
        )
        .unwrap();
        let mut resp_unauth = String::new();
        s_unauth.read_to_string(&mut resp_unauth).unwrap();
        assert!(resp_unauth.starts_with("HTTP/1.1 403 Forbidden"));

        // 4. Valid token on /api/init returns profiles & blacklist
        let mut s_ok = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s_ok,
            "GET /api/init HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Pen-Token: {token}\r\nConnection: close\r\n\r\n",
            handle.port
        )
        .unwrap();
        let mut resp_ok = String::new();
        s_ok.read_to_string(&mut resp_ok).unwrap();
        assert!(resp_ok.starts_with("HTTP/1.1 200 OK"));
        let (_, json_body) = resp_ok.split_once("\r\n\r\n").unwrap();
        let val: Value = serde_json::from_str(json_body).unwrap();
        assert!(val["profiles"].as_array().unwrap().len() >= 2);
        assert!(!val["blacklist"].as_array().unwrap().is_empty());

        // 5. Public legal & provenance documents served as text/plain
        let mut s_lic = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s_lic,
            "GET /LICENSE HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            handle.port
        )
        .unwrap();
        let mut resp_lic = String::new();
        s_lic.read_to_string(&mut resp_lic).unwrap();
        assert!(resp_lic.starts_with("HTTP/1.1 200 OK"));
        assert!(resp_lic.contains("MIT License"));

        let mut s_not = TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        write!(
            s_not,
            "GET /THIRD_PARTY_NOTICES.md HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            handle.port
        )
        .unwrap();
        let mut resp_not = String::new();
        s_not.read_to_string(&mut resp_not).unwrap();
        assert!(resp_not.starts_with("HTTP/1.1 200 OK"));
        assert!(resp_not.contains("开源溯源"));
    }
}
