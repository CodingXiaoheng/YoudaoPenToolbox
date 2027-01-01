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
    println!("YoudaoPenToolbox v{} (MIT License · 独立第三方开源工具，非有道官方)", env!("CARGO_PKG_VERSION"));
    println!("Notice: Not affiliated with NetEase/Youdao or Rockchip. Standard RAM USB boot only; zero proprietary Youdao binaries.");
    println!("[严肃风险警告] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。");
    println!("WARNING: Unofficial third-party software carries risks of bricking, data loss, altered experience, increased battery drain, and voiding official warranty. Owner's informed consent required.");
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
    println!("  {prog} about [--full]                    (disclaimer, MIT license & binary OSS provenance)");
}

fn cmd_about(args: &[String]) {
    let full = args.iter().any(|a| a == "--full");
    println!("============================================================");
    println!("  YoudaoPenToolbox v{} · 免责声明与开源溯源说明", env!("CARGO_PKG_VERSION"));
    println!("============================================================");
    println!("开源协议: MIT License (Copyright (c) 2026-2027 CodingXiaoheng)");
    println!("风险警告: 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、");
    println!("          增加耗电、引发异常或影响官方保修，请确认由设备所有权人知情自愿操作。");
    println!("          引导、装包、改分区或切槽位均存在系统损坏（变砖）、数据丢失及丧失");
    println!("          原厂官方保修的严肃风险，请务必提前备份关键分区镜像，后果自负。");
    println!("独立声明: 本项目为独立社区开源研究工具，与网易 / 网易有道及瑞芯微");
    println!("          无任何隶属、合作或官方授权关系；提及的产品名称与型号仅作");
    println!("          硬件兼容性说明 (Nominative Fair Use)。");
    println!("合规边界: 不利用任何固件漏洞，不绕过云端鉴权，不改写 eMMC 引导分区；");
    println!("          双端拦截付费应用黑名单 (8001782559140681, 退出码 52)，");
    println!("          不提供 .amr 提取导出。仅供本人合法所有设备维护与救砖，");
    println!("          严禁用于商业收费刷机或侵权传播，操作风险自担。");
    println!("二进制溯源: 不含任何有道闭源二进制（如 libfalcon.so）或私钥。");
    println!("          rescue.itb / usb471.bin / usb472.bin 仅集成公开上游开源组件");
    println!("          (Linux 6.1.172 GPL-2.0, U-Boot GPL-2.0+, BusyBox GPL-2.0,");
    println!("          adbd Apache-2.0, e2fsprogs, glibc LGPL-2.1, zlib 等) 与");
    println!("          公开 Rockchip rkbin 启动固件，详见 THIRD_PARTY_NOTICES.md。");
    if full {
        println!();
        println!("----- THIRD_PARTY_NOTICES.md -----");
        print!("{}", webui::ASSET_NOTICES);
        println!();
        println!("----- LICENSE -----");
        print!("{}", webui::ASSET_LICENSE);
    } else {
        println!();
        println!("提示: 运行 `pen-toolbox about --full` 查看完整文档，或查阅同目录 LICENSE 与 THIRD_PARTY_NOTICES.md。");
    }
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
        "about" | "license" | "notice" | "--version" | "-V" => {
            cmd_about(&args[2..]);
            Ok(())
        }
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
