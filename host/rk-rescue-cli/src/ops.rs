use pen_pm_core::{
    inspect_amr_file, list_blacklist, InstallResponse, InstalledListResponse, UninstallResponse,
};
use rk_rescue_core::profile::{default_profiles_dir, ProfileStore};
use rk_rescue_core::protocol::adb_helper;
use rk_rescue_core::protocol::mtp_client::MtpClient;
use rk_rescue_core::usb::{DeviceMode, UsbDeviceInfo};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) const STORAGE_PARTS_ID: u32 = 0x0001_0001;
pub(crate) const ROOT_PARENT: u32 = 0xFFFF_FFFF;

static UPLOAD_SEQ: AtomicU32 = AtomicU32::new(1);

pub(crate) fn find_flag(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

pub(crate) fn cmd_status() -> Result<(), String> {
    let devs = rk_rescue_core::scan_devices()?;
    if devs.is_empty() {
        println!("No Rockchip or ADB device detected.");
        return Ok(());
    }
    for d in devs {
        println!(
            "{:04x}:{:04x} mode={:?} product={:?} serial={:?} ({})",
            d.vid, d.pid, d.mode, d.product, d.serial, d.sysfs_path
        );
    }
    Ok(())
}

pub(crate) fn cmd_profiles(args: &[String]) -> Result<(), String> {
    let pdir = find_flag(args, "--profiles-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_profiles_dir);
    let store = ProfileStore::load(&pdir)?;
    for p in &store.profiles {
        println!(
            "{:<22} soc={:<8} pids={:?} name={}",
            p.id, p.soc, p.maskrom_pids, p.display_name
        );
    }
    Ok(())
}

pub(crate) fn cmd_boot(args: &[String]) -> Result<(), String> {
    let pdir = find_flag(args, "--profiles-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_profiles_dir);
    let profile = find_flag(args, "--profile");
    let prof = rk_rescue_core::boot_to_rescue(&pdir, profile.as_deref(), |prog| {
        println!("[{:>3}%] {}", prog.percent, prog.message);
    })?;
    println!("Done! Active profile: {} ({})", prof.id, prof.display_name);
    Ok(())
}

pub(crate) fn find_rescue_dev(prog: &str) -> Result<UsbDeviceInfo, String> {
    let devs = rk_rescue_core::scan_devices()?;
    devs.into_iter()
        .find(|d| d.mode == DeviceMode::RescueMtpAdb)
        .ok_or_else(|| {
            format!("No device in Rescue MTP+ADB mode found (run `{prog} boot` first)")
        })
}

pub(crate) fn run_interactive_shell(dev: &UsbDeviceInfo, prog: &str) -> Result<(), String> {
    // Prefer interactive `adb shell` if host `adb` CLI is installed
    let mut adb = Command::new("adb");
    if let Some(serial) = &dev.serial {
        if !serial.is_empty() {
            adb.args(["-s", serial]);
        }
    }
    if let Ok(st) = adb.arg("shell").status() {
        if st.success() {
            return Ok(());
        }
    }

    println!(
        "Connected to Rescue Root Shell ({:04x}:{:04x}, {}). Type 'exit' to quit.",
        dev.vid,
        dev.pid,
        dev.product.as_deref().unwrap_or("Rockchip Rescue")
    );
    let mut cwd = String::from("/");
    let stdin = io::stdin();
    loop {
        print!("[rescue:{cwd}]# ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        let n = stdin.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "exit" | "quit") {
            break;
        }
        let wrapped = format!(
            "cd '{}' 2>/dev/null || cd /; {}; printf '\\n__RK_CWD__:%s\\n' \"$(pwd)\"",
            cwd.replace('\'', "'\\''"),
            trimmed
        );
        let cur_dev = find_rescue_dev(prog).unwrap_or_else(|_| dev.clone());
        match adb_helper::rescue_shell(&cur_dev, &wrapped) {
            Ok(resp) => {
                if let Some((body, rest)) = resp.rsplit_once("__RK_CWD__:") {
                    let new_cwd = rest.trim();
                    if !new_cwd.is_empty() {
                        cwd = new_cwd.to_string();
                    }
                    let clean = body.strip_suffix('\n').unwrap_or(body);
                    let clean = clean.strip_suffix('\r').unwrap_or(clean);
                    if !clean.is_empty() {
                        println!("{clean}");
                    }
                } else {
                    print!("{resp}");
                }
            }
            Err(e) => eprintln!("Error: {e}"),
        }
    }
    Ok(())
}

pub(crate) fn cmd_shell(args: &[String], prog: &str) -> Result<(), String> {
    let dev = find_rescue_dev(prog)?;
    if !args.is_empty() {
        let out = adb_helper::rescue_shell(&dev, &args.join(" "))?;
        print!("{out}");
        if !out.ends_with('\n') {
            println!();
        }
        return Ok(());
    }
    run_interactive_shell(&dev, prog)
}

pub(crate) fn cmd_mtp_ls(path: Option<&str>, prog: &str) -> Result<(), String> {
    let dev = find_rescue_dev(prog)?;
    let mut cli = MtpClient::connect(&dev)?;
    if let Some(p) = path {
        for e in cli.list_path(p)? {
            if e.is_dir {
                println!("  [0x{:08x}] DIR   {}/", e.handle, e.full_path);
            } else {
                println!("  [0x{:08x}] {:>12} B  {}", e.handle, e.size, e.full_path);
            }
        }
        return Ok(());
    }
    let storages = cli.list_storages()?;
    for st in storages {
        println!(
            "\n=== Storage 0x{:08x}: {} (cap={} B, free={} B) ===",
            st.storage_id, st.description, st.max_capacity, st.free_space
        );
        let entries = cli.list_entries(st.storage_id)?;
        for e in entries {
            if e.is_dir {
                println!("  [0x{:08x}] DIR   {}/", e.handle, e.full_path);
            } else {
                println!("  [0x{:08x}] {:>12} B  {}", e.handle, e.size, e.full_path);
            }
        }
    }
    Ok(())
}

pub(crate) fn cmd_mtp_pull(args: &[String], prog: &str) -> Result<(), String> {
    if args.len() < 2 {
        return Err(format!(
            "Usage: {prog} mtp-pull <remote_path_or_handle> <local_file> [--offset <N> --length <N>]"
        ));
    }
    let target = &args[0];
    let dest = &args[1];
    let offset = find_flag(&args[2..], "--offset")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let length = find_flag(&args[2..], "--length").and_then(|s| s.parse::<u64>().ok());

    let dev = find_rescue_dev(prog)?;
    let mut cli = MtpClient::connect(&dev)?;

    let handle = if let Some(hex) = target.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).map_err(|e| e.to_string())?
    } else if let Ok(num) = target.parse::<u32>() {
        num
    } else {
        let entry = cli
            .resolve_path(target)?
            .ok_or_else(|| format!("Remote MTP path '{target}' not found"))?;
        if entry.is_dir {
            return Err(format!("Remote MTP path '{target}' is a directory"));
        }
        entry.handle
    };

    let mut f = File::create(dest).map_err(|e| format!("create {dest}: {e}"))?;
    let (bytes, sha256) = cli.pull_to_writer(handle, offset, length, &mut f)?;
    println!("Pulled {bytes} bytes -> {dest} (sha256={sha256})");
    Ok(())
}

pub(crate) fn cmd_reboot(mode: &str, prog: &str) -> Result<(), String> {
    let dev = find_rescue_dev(prog)?;
    adb_helper::rescue_reboot(&dev, mode)?;
    println!("Reboot command ('{mode}') sent to rescue device.");
    Ok(())
}

pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub(crate) fn parse_miniapp_json_value(
    out: &str,
    op_label: &str,
) -> Result<serde_json::Value, String> {
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return Err(format!("{op_label} returned empty response"));
    }
    let val = serde_json::from_str::<serde_json::Value>(trimmed)
        .or_else(|e| {
            trimmed
                .lines()
                .rev()
                .find_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
                .ok_or(e)
        })
        .map_err(|e| format!("{op_label} returned invalid JSON: {e}"))?;
    if val.get("ret").and_then(|v| v.as_i64()) != Some(0) {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or(op_label);
        return Err(msg.to_string());
    }
    Ok(val)
}

pub(crate) fn fetch_installed_apps(
    dev: &UsbDeviceInfo,
    include_icons: bool,
    include_hidden: bool,
) -> Result<InstalledListResponse, String> {
    let mut cmd = String::from("miniapp_cli list --json");
    if include_icons {
        cmd.push_str(" --include-icons");
    }
    if include_hidden {
        cmd.push_str(" --include-hidden");
    }
    let out = adb_helper::rescue_shell(dev, &cmd)?;
    let val = parse_miniapp_json_value(&out, "miniapp_cli list")?;
    serde_json::from_value(val).map_err(|e| format!("parse miniapp_cli list JSON: {e}"))
}

pub(crate) fn install_amr_on_device(
    dev: &UsbDeviceInfo,
    local_path: &Path,
    force_arch: bool,
) -> Result<(InstallResponse, String), String> {
    let prev = inspect_amr_file(local_path)?;

    if prev.blacklisted {
        return Err(
            prev.blacklist_reason
                .unwrap_or_else(|| format!("付费应用 {} 命中内置黑名单，禁止安装", prev.appid)),
        );
    }
    if prev.core_protected {
        return Err(
            prev.core_protected_reason
                .unwrap_or_else(|| format!("核心系统应用 {} 受保护，禁止覆盖安装", prev.appid)),
        );
    }

    let tmp_dir_name = ".pentoolbox_tmp";
    let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_name = format!("upload_{}_{}.amr", std::process::id(), seq);
    let total = std::fs::metadata(local_path)
        .map_err(|e| format!("stat {}: {e}", local_path.display()))?
        .len();

    let try_mtp_upload = || -> Result<String, String> {
        let mut mtp = MtpClient::connect(dev)?;
        let root_entries = mtp.list_children(STORAGE_PARTS_ID, ROOT_PARENT)?;
        let part = root_entries
            .iter()
            .find(|e| e.is_dir && e.name == "userdisk" && !e.read_only)
            .or_else(|| {
                root_entries
                    .iter()
                    .find(|e| e.is_dir && e.name == "userdata" && !e.read_only)
            })
            .ok_or_else(|| {
                "No writable userdisk/userdata partition found on rescue device".to_string()
            })?;

        let part_children = mtp.list_children(STORAGE_PARTS_ID, part.handle)?;
        let tmp_handle = if let Some(existing) = part_children
            .iter()
            .find(|e| e.is_dir && e.name == tmp_dir_name)
        {
            existing.handle
        } else {
            mtp.mkdir(STORAGE_PARTS_ID, part.handle, tmp_dir_name)?
        };

        let mut f = File::open(local_path)
            .map_err(|e| format!("open {}: {e}", local_path.display()))?;
        println!(
            "Uploading {} ({} B) to /{}/{}/{} via MTP...",
            prev.app_name, total, part.name, tmp_dir_name, stage_name
        );
        let _uploaded = mtp.upload_from_reader(
            STORAGE_PARTS_ID,
            tmp_handle,
            &stage_name,
            total,
            &mut f,
            None,
            |_, _| {},
        )?;
        Ok(format!(
            "/mnt/rescue_root/{}/{}/{}",
            part.name, tmp_dir_name, stage_name
        ))
    };

    let remote_amr = match try_mtp_upload() {
        Ok(p) => p,
        Err(mtp_err) => {
            eprintln!("MTP upload unavailable ({mtp_err}), falling back to ADB push...");
            let pick_dir_cmd = "for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d \"$d\" ] && mkdir -p \"$d/.pentoolbox_tmp\" 2>/dev/null && [ -w \"$d/.pentoolbox_tmp\" ]; then printf '%s\\n' \"$d/.pentoolbox_tmp\"; exit 0; fi; done; rescue-ctl remount rw all >/dev/null 2>&1 || true; for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d \"$d\" ] && mkdir -p \"$d/.pentoolbox_tmp\" 2>/dev/null && [ -w \"$d/.pentoolbox_tmp\" ]; then printf '%s\\n' \"$d/.pentoolbox_tmp\"; exit 0; fi; done; exit 1";
            let stage_dir = adb_helper::rescue_shell(dev, pick_dir_cmd)?
                .trim()
                .to_string();
            if !stage_dir.starts_with('/') {
                return Err("No writable staging directory found on rescue device".to_string());
            }
            let target = format!("{stage_dir}/{stage_name}");
            println!(
                "Uploading {} ({} B) to {} via ADB...",
                prev.app_name, total, target
            );
            adb_helper::rescue_push_file(dev, local_path, &target)?;
            target
        }
    };

    let force_flag = if force_arch { " --force-arch" } else { "" };
    let shell_cmd = format!(
        "miniapp_cli install --json{force_flag} {}; rc=$?; rm -f {}; exit $rc",
        sh_quote(&remote_amr),
        sh_quote(&remote_amr)
    );
    let out = adb_helper::rescue_shell(dev, &shell_cmd)?;
    let val = parse_miniapp_json_value(&out, "offline install")?;
    let resp: InstallResponse =
        serde_json::from_value(val).map_err(|e| format!("parse install response JSON: {e}"))?;
    Ok((resp, out))
}

pub(crate) fn uninstall_amr_on_device(
    dev: &UsbDeviceInfo,
    appid: &str,
    purge_data: bool,
) -> Result<(UninstallResponse, String), String> {
    let cmd = format!(
        "miniapp_cli uninstall --json{} {}",
        if purge_data { " --purge-data" } else { "" },
        sh_quote(appid)
    );
    let out = adb_helper::rescue_shell(dev, &cmd)?;
    let val = parse_miniapp_json_value(&out, "offline uninstall")?;
    let resp: UninstallResponse =
        serde_json::from_value(val).map_err(|e| format!("parse uninstall response JSON: {e}"))?;
    Ok((resp, out))
}

pub(crate) fn set_amr_desktop_on_device(
    dev: &UsbDeviceInfo,
    appid: &str,
    show: bool,
) -> Result<String, String> {
    let on_off = if show { "on" } else { "off" };
    let cmd = format!("miniapp_cli set-desktop --json {} {on_off}", sh_quote(appid));
    let out = adb_helper::rescue_shell(dev, &cmd)?;
    let _ = parse_miniapp_json_value(&out, "set-desktop")?;
    Ok(out)
}

pub(crate) fn cmd_amr_blacklist() -> Result<(), String> {
    let bl = list_blacklist();
    println!("Built-in paid app install blacklist ({}):", bl.len());
    for e in bl {
        println!("  {}  {}  - {}", e.appid, e.name, e.reason);
    }
    Ok(())
}

pub(crate) fn cmd_amr_info(args: &[String], prog: &str) -> Result<(), String> {
    let Some(path) = args.first() else {
        return Err(format!("Usage: {prog} amr-info <local.amr>"));
    };
    let prev = inspect_amr_file(Path::new(path))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&prev).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(crate) fn cmd_amr_list(args: &[String], prog: &str) -> Result<(), String> {
    let dev = find_rescue_dev(prog)?;
    let mut cmd = String::from("miniapp_cli list");
    for a in args {
        if a == "--include-icons" || a == "--include-hidden" || a == "--json" {
            cmd.push(' ');
            cmd.push_str(a);
        }
    }
    let out = adb_helper::rescue_shell(&dev, &cmd)?;
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
    Ok(())
}

pub(crate) fn cmd_amr_install(args: &[String], prog: &str) -> Result<(), String> {
    let Some(local_path_str) = args.iter().find(|a| !a.starts_with("--")) else {
        return Err(format!("Usage: {prog} amr-install <local.amr> [--force-arch]"));
    };
    let force_arch = args.iter().any(|a| a == "--force-arch");
    let dev = find_rescue_dev(prog)?;
    eprintln!("[! 严肃风险警告] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发系统异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。");
    let (_resp, raw_out) = install_amr_on_device(&dev, Path::new(local_path_str), force_arch)?;
    print!("{raw_out}");
    if !raw_out.ends_with('\n') {
        println!();
    }
    Ok(())
}

pub(crate) fn cmd_amr_uninstall(args: &[String], prog: &str) -> Result<(), String> {
    let Some(appid) = args.iter().find(|a| !a.starts_with("--")) else {
        return Err(format!("Usage: {prog} amr-uninstall <appID> [--purge-data]"));
    };
    let purge = args.iter().any(|a| a == "--purge-data");
    let dev = find_rescue_dev(prog)?;
    let (_resp, raw_out) = uninstall_amr_on_device(&dev, appid, purge)?;
    print!("{raw_out}");
    if !raw_out.ends_with('\n') {
        println!();
    }
    Ok(())
}

pub(crate) fn cmd_amr_set_desktop(args: &[String], prog: &str) -> Result<(), String> {
    if args.len() < 2 {
        return Err(format!("Usage: {prog} amr-set-desktop <appID> <on|off>"));
    }
    let appid = &args[0];
    let show = match args[1].as_str() {
        "on" | "true" | "1" => true,
        "off" | "false" | "0" => false,
        other => {
            return Err(format!(
                "Invalid visibility value '{other}', expected on|off (Usage: {prog} amr-set-desktop <appID> <on|off>)"
            ));
        }
    };
    let dev = find_rescue_dev(prog)?;
    let raw_out = set_amr_desktop_on_device(&dev, appid, show)?;
    print!("{raw_out}");
    if !raw_out.ends_with('\n') {
        println!();
    }
    Ok(())
}
