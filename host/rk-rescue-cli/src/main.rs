mod ops;
mod webui;
mod wizard;

use ops::{
    cmd_amr_blacklist, cmd_amr_info, cmd_amr_install, cmd_amr_list, cmd_amr_set_desktop,
    cmd_amr_uninstall, cmd_boot, cmd_mtp_ls, cmd_mtp_pull, cmd_profiles, cmd_reboot, cmd_shell,
    cmd_status, find_flag,
};
use rk_rescue_core::profile::default_profiles_dir;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

fn prog_name(args: &[String]) -> &str {
    args.first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("pen-toolbox")
}

fn print_usage(prog: &str) {
    println!("YoudaoPenToolbox CLI");
    println!("Usage:");
    println!(
        "  {prog} [wizard] [--profiles-dir <dir>]   (run with no args or double-click to launch wizard + WebUI)"
    );
    println!("  {prog} webui [--port <port>] [--no-open] [--profiles-dir <dir>]");
    println!("  {prog} status");
    println!("  {prog} profiles [--profiles-dir <dir>]");
    println!("  {prog} boot [--profile <id>] [--profiles-dir <dir>]");
    println!("  {prog} shell [command...]");
    println!("  {prog} mtp-ls [remote_path]");
    println!(
        "  {prog} mtp-pull <remote_path_or_handle> <local_file> [--offset <N> --length <N>]"
    );
    println!("  {prog} reboot [normal|loader|recovery|fastboot]");
    println!("  {prog} amr-blacklist");
    println!("  {prog} amr-info <local.amr>");
    println!("  {prog} amr-list [--include-icons] [--include-hidden]");
    println!("  {prog} amr-install <local.amr> [--force-arch]");
    println!("  {prog} amr-uninstall <appID> [--purge-data]");
    println!("  {prog} amr-set-desktop <appID> <on|off>");
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let prog = prog_name(&args);

    if args.len() == 1 {
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            return wizard::run_wizard(&[], prog, true);
        }
        #[cfg(target_os = "windows")]
        {
            return webui::run_webui_blocking(default_profiles_dir(), None, true);
        }
        #[cfg(not(target_os = "windows"))]
        {
            print_usage(prog);
            return Ok(());
        }
    }

    let cmd = args[1].as_str();
    match cmd {
        "wizard" => wizard::run_wizard(&args[2..], prog, false),
        "webui" | "web" | "gui" => cmd_webui(&args[2..]),
        "help" | "-h" | "--help" => {
            print_usage(prog);
            Ok(())
        }
        "status" => cmd_status(),
        "profiles" => cmd_profiles(&args[2..]),
        "boot" => cmd_boot(&args[2..]),
        "shell" => cmd_shell(&args[2..], prog),
        "mtp-ls" => cmd_mtp_ls(args.get(2).map(|s| s.as_str()), prog),
        "mtp-pull" => cmd_mtp_pull(&args[2..], prog),
        "reboot" => cmd_reboot(args.get(2).map(|s| s.as_str()).unwrap_or("normal"), prog),
        "amr-blacklist" => cmd_amr_blacklist(),
        "amr-info" => cmd_amr_info(&args[2..], prog),
        "amr-list" => cmd_amr_list(&args[2..], prog),
        "amr-install" => cmd_amr_install(&args[2..], prog),
        "amr-uninstall" => cmd_amr_uninstall(&args[2..], prog),
        "amr-set-desktop" => cmd_amr_set_desktop(&args[2..], prog),
        _ => {
            print_usage(prog);
            Ok(())
        }
    }
}

fn cmd_webui(args: &[String]) -> Result<(), String> {
    let pdir = find_flag(args, "--profiles-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_profiles_dir);
    let port = match find_flag(args, "--port") {
        Some(s) => Some(
            s.parse::<u16>()
                .map_err(|e| format!("Invalid --port '{s}': {e}"))?,
        ),
        None => None,
    };
    let auto_open = !args.iter().any(|a| a == "--no-open");
    webui::run_webui_blocking(pdir, port, auto_open)
}
