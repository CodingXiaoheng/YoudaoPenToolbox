use pen_pm_core::{inspect_amr_file, list_blacklist};
use rk_rescue_core::profile::{default_profiles_dir, ProfileStore};
use rk_rescue_core::protocol::adb_helper;
use rk_rescue_core::protocol::mtp_client::MtpClient;
use rk_rescue_core::usb::DeviceMode;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const STORAGE_PARTS_ID: u32 = 0x0001_0001;
const ROOT_PARENT: u32 = 0xFFFF_FFFF;

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("help");

    match cmd {
        "status" => cmd_status(),
        "profiles" => cmd_profiles(&args[2..]),
        "boot" => cmd_boot(&args[2..]),
        "shell" => cmd_shell(&args[2..]),
        "mtp-ls" => cmd_mtp_ls(args.get(2).map(|s| s.as_str())),
        "mtp-pull" => cmd_mtp_pull(&args[2..]),
        "reboot" => cmd_reboot(args.get(2).map(|s| s.as_str()).unwrap_or("normal")),
        "amr-blacklist" => cmd_amr_blacklist(),
        "amr-info" => cmd_amr_info(&args[2..]),
        "amr-list" => cmd_amr_list(&args[2..]),
        "amr-install" => cmd_amr_install(&args[2..]),
        "amr-uninstall" => cmd_amr_uninstall(&args[2..]),
        _ => {
            println!("YoudaoPenToolbox CLI");
            println!("Usage:");
            println!("  rk-rescue status");
            println!("  rk-rescue profiles [--profiles-dir <dir>]");
            println!("  rk-rescue boot [--profile <id>] [--profiles-dir <dir>]");
            println!("  rk-rescue shell [command...]");
            println!("  rk-rescue mtp-ls [remote_path]");
            println!(
                "  rk-rescue mtp-pull <remote_path_or_handle> <local_file> [--offset <N> --length <N>]"
            );
            println!("  rk-rescue reboot [normal|loader|recovery|fastboot]");
            println!("  rk-rescue amr-blacklist");
            println!("  rk-rescue amr-info <local.amr>");
            println!("  rk-rescue amr-list [--include-icons] [--include-hidden]");
            println!("  rk-rescue amr-install <local.amr> [--force-arch]");
            println!("  rk-rescue amr-uninstall <appID> [--purge-data]");
            Ok(())
        }
    }
}

fn find_flag(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn cmd_status() -> Result<(), String> {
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

fn cmd_profiles(args: &[String]) -> Result<(), String> {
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

fn cmd_boot(args: &[String]) -> Result<(), String> {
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

fn find_rescue_dev() -> Result<rk_rescue_core::usb::UsbDeviceInfo, String> {
    let devs = rk_rescue_core::scan_devices()?;
    devs.into_iter()
        .find(|d| d.mode == DeviceMode::RescueMtpAdb)
        .ok_or_else(|| {
            "No device in Rescue MTP+ADB mode found (run `rk-rescue boot` first)".to_string()
        })
}

fn cmd_shell(args: &[String]) -> Result<(), String> {
    let dev = find_rescue_dev()?;
    if !args.is_empty() {
        let out = adb_helper::rescue_shell(&dev, &args.join(" "))?;
        print!("{out}");
        if !out.ends_with('\n') {
            println!();
        }
        return Ok(());
    }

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
        let cur_dev = find_rescue_dev().unwrap_or_else(|_| dev.clone());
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

fn cmd_mtp_ls(path: Option<&str>) -> Result<(), String> {
    let dev = find_rescue_dev()?;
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

fn cmd_mtp_pull(args: &[String]) -> Result<(), String> {
    if args.len() < 2 {
        return Err(
            "Usage: rk-rescue mtp-pull <remote_path_or_handle> <local_file> [--offset <N> --length <N>]"
                .into(),
        );
    }
    let target = &args[0];
    let dest = &args[1];
    let offset = find_flag(&args[2..], "--offset")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let length = find_flag(&args[2..], "--length").and_then(|s| s.parse::<u64>().ok());

    let dev = find_rescue_dev()?;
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

fn cmd_reboot(mode: &str) -> Result<(), String> {
    let dev = find_rescue_dev()?;
    adb_helper::rescue_reboot(&dev, mode)?;
    println!("Reboot command ('{mode}') sent to rescue device.");
    Ok(())
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn cmd_amr_blacklist() -> Result<(), String> {
    let bl = list_blacklist();
    println!("Built-in paid app install blacklist ({}):", bl.len());
    for e in bl {
        println!("  {}  {}  - {}", e.appid, e.name, e.reason);
    }
    Ok(())
}

fn cmd_amr_info(args: &[String]) -> Result<(), String> {
    let Some(path) = args.first() else {
        return Err("Usage: rk-rescue amr-info <local.amr>".into());
    };
    let prev = inspect_amr_file(Path::new(path))?;
    println!("{}", serde_json::to_string_pretty(&prev).map_err(|e| e.to_string())?);
    Ok(())
}

fn cmd_amr_list(args: &[String]) -> Result<(), String> {
    let dev = find_rescue_dev()?;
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

fn cmd_amr_install(args: &[String]) -> Result<(), String> {
    let Some(local_path_str) = args.iter().find(|a| !a.starts_with("--")) else {
        return Err("Usage: rk-rescue amr-install <local.amr> [--force-arch]".into());
    };
    let force_arch = args.iter().any(|a| a == "--force-arch");
    let local_path = Path::new(local_path_str);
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

    let dev = find_rescue_dev()?;
    let mut mtp = MtpClient::connect(&dev)?;
    let root_entries = mtp.list_children(STORAGE_PARTS_ID, ROOT_PARENT)?;
    let part = root_entries
        .iter()
        .find(|e| e.is_dir && e.name == "userdisk" && !e.read_only)
        .or_else(|| {
            root_entries
                .iter()
                .find(|e| e.is_dir && e.name == "userdata" && !e.read_only)
        })
        .ok_or_else(|| "No writable userdisk/userdata partition found on rescue device".to_string())?;

    let tmp_dir_name = ".pentoolbox_tmp";
    let part_children = mtp.list_children(STORAGE_PARTS_ID, part.handle)?;
    let tmp_handle = if let Some(existing) = part_children
        .iter()
        .find(|e| e.is_dir && e.name == tmp_dir_name)
    {
        existing.handle
    } else {
        mtp.mkdir(STORAGE_PARTS_ID, part.handle, tmp_dir_name)?
    };

    let file_name = local_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| format!("{}.amr", prev.appid));
    let mut f = File::open(local_path).map_err(|e| format!("open {local_path_str}: {e}"))?;
    let total = f.metadata().map_err(|e| e.to_string())?.len();
    println!(
        "Uploading {} ({} B) to /{}/{}/{}...",
        prev.app_name, total, part.name, tmp_dir_name, file_name
    );
    let _uploaded = mtp.upload_from_reader(
        STORAGE_PARTS_ID,
        tmp_handle,
        &file_name,
        total,
        &mut f,
        None,
        |_, _| {},
    )?;
    drop(mtp);

    let remote_amr = format!("/mnt/rescue_root/{}/{}/{}", part.name, tmp_dir_name, file_name);
    let force_flag = if force_arch { " --force-arch" } else { "" };
    let shell_cmd = format!(
        "miniapp_cli install --json{force_flag} {}; rc=$?; rm -f {}; exit $rc",
        sh_quote(&remote_amr),
        sh_quote(&remote_amr)
    );
    let out = adb_helper::rescue_shell(&dev, &shell_cmd)?;
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(out.trim()) {
        if val.get("ret").and_then(|v| v.as_i64()) != Some(0) {
            let msg = val
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("offline install failed");
            return Err(msg.to_string());
        }
    }
    Ok(())
}

fn cmd_amr_uninstall(args: &[String]) -> Result<(), String> {
    let Some(appid) = args.iter().find(|a| !a.starts_with("--")) else {
        return Err("Usage: rk-rescue amr-uninstall <appID> [--purge-data]".into());
    };
    let purge = args.iter().any(|a| a == "--purge-data");
    let dev = find_rescue_dev()?;
    let cmd = format!(
        "miniapp_cli uninstall --json{} {}",
        if purge { " --purge-data" } else { "" },
        sh_quote(appid)
    );
    let out = adb_helper::rescue_shell(&dev, &cmd)?;
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(out.trim()) {
        if val.get("ret").and_then(|v| v.as_i64()) != Some(0) {
            let msg = val
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("offline uninstall failed");
            return Err(msg.to_string());
        }
    }
    Ok(())
}
