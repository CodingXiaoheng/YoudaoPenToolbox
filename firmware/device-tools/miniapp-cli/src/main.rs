use pen_pm_core::{
    install_amr, inspect_amr_file, list_blacklist, list_installed_packages,
    set_desktop_visibility, uninstall_package, PenLayout,
};
use serde_json::json;
use std::path::{Path, PathBuf};

fn print_usage() {
    eprintln!(
        "Usage: miniapp_cli <command> [args]\n\
         Offline Youdao Dictionary Pen MiniApp manager (Rescue Mode / direct filesystem).\n\
         [严肃警告 / WARNING] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。\n\
         Commands:\n\
           list [--include-icons] [--include-hidden] [--root <dir>] [--json]\n\
           info <path.amr> [--json]\n\
           install <path.amr> [--force-arch] [--root <dir>] [--json]\n\
           uninstall <appID> [--purge-data] [--root <dir>] [--json]\n\
           set-desktop <appID> <on|off> [--root <dir>] [--json]\n\
           blacklist [--json]\n\
         Exit codes:\n\
           0  success\n\
           1  invalid args / IO / archive / arch error\n\
           50 package not found\n\
           51 protected system app\n\
           52 blocked by built-in paid app blacklist"
    );
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn find_opt(args: &[String], opt: &str) -> Option<String> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == opt {
            return Some(args[i + 1].clone());
        }
        i += 1;
    }
    None
}

fn positional_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--root" {
            i += 2;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    out
}

fn main() {
    let all_args: Vec<String> = std::env::args().collect();
    if all_args.len() < 2 {
        print_usage();
        std::process::exit(1);
    }
    let cmd = all_args[1].as_str();
    let rest = &all_args[2..];
    let as_json = has_flag(rest, "--json");
    let explicit_root = find_opt(rest, "--root").map(PathBuf::from);
    let pos = positional_args(rest);

    let fail = |msg: String, code: i32| -> ! {
        if as_json {
            println!("{}", json!({ "ret": -1, "code": code, "message": msg }));
        } else {
            eprintln!("Error ({code}): {msg}");
        }
        std::process::exit(code);
    };

    match cmd {
        "help" | "-h" | "--help" => {
            print_usage();
        }
        "blacklist" => {
            let bl = list_blacklist();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ret": 0, "blacklist": bl })).unwrap()
                );
            } else {
                println!("Built-in paid app install blacklist ({}):", bl.len());
                for item in bl {
                    println!("  {}  {}  - {}", item.appid, item.name, item.reason);
                }
            }
        }
        "info" => {
            let Some(path) = pos.first() else {
                fail("missing .amr path".to_string(), 1);
            };
            match inspect_amr_file(Path::new(path)) {
                Ok(prev) => {
                    if as_json {
                        println!("{}", serde_json::to_string(&prev).unwrap());
                    } else {
                        println!("appID:    {}", prev.appid);
                        println!("name:     {}", prev.app_name);
                        println!("version:  {}", prev.version);
                        println!("size:     {} B", prev.file_size);
                        println!("abis:     {:?}", prev.detected_abis);
                        println!("subdirs:  {:?}", prev.lib_subdirs);
                        println!("cert:     {} files", prev.cert_file_count);
                        if prev.blacklisted {
                            println!("STATUS:   BLACKLISTED - {}", prev.blacklist_reason.unwrap_or_default());
                        } else if prev.core_protected {
                            println!("STATUS:   PROTECTED - {}", prev.core_protected_reason.unwrap_or_default());
                        } else {
                            println!("STATUS:   OK");
                        }
                    }
                }
                Err(e) => fail(e, 1),
            }
        }
        "list" => {
            let include_icons = has_flag(rest, "--include-icons");
            let include_hidden = has_flag(rest, "--include-hidden");
            let layout = match PenLayout::detect(explicit_root.as_deref()) {
                Ok(l) => l,
                Err(e) => fail(e, 1),
            };
            match list_installed_packages(&layout, include_icons, include_hidden) {
                Ok(resp) => {
                    if as_json {
                        println!("{}", serde_json::to_string(&resp).unwrap());
                    } else {
                        println!(
                            "Device: {} ({})  layout={}  registry={}",
                            resp.device_model,
                            resp.platform_id,
                            if resp.is_two_tier { "two-tier" } else { "single-tier" },
                            resp.registry_path
                        );
                        println!("Apps ({}):", resp.apps.len());
                        for a in &resp.apps {
                            let tag = if a.is_blacklisted {
                                "PAID-BL"
                            } else if a.is_system {
                                "SYS"
                            } else {
                                "3RD"
                            };
                            println!(
                                "  [{:<7}] {:<20} v{:<10} slot={:<4} desk={}  {}",
                                tag,
                                a.appid,
                                a.version,
                                a.active_slot,
                                if a.show_on_desktop { "on " } else { "off" },
                                a.name
                            );
                        }
                    }
                }
                Err(e) => fail(e, 1),
            }
        }
        "install" => {
            let Some(path) = pos.first() else {
                fail("missing .amr path".to_string(), 1);
            };
            let force_arch = has_flag(rest, "--force-arch");
            if !as_json {
                eprintln!("[严肃警告] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常（变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。");
            }
            let layout = match PenLayout::detect(explicit_root.as_deref()) {
                Ok(l) => l,
                Err(e) => fail(e, 1),
            };
            match install_amr(&layout, Path::new(path), force_arch) {
                Ok((resp, exit_code)) => {
                    if as_json {
                        println!("{}", serde_json::to_string(&resp).unwrap());
                    } else if exit_code == 0 {
                        println!("{}", resp.message);
                    } else {
                        eprintln!("Error ({exit_code}): {}", resp.message);
                    }
                    std::process::exit(exit_code);
                }
                Err(e) => fail(e, 1),
            }
        }
        "uninstall" => {
            let Some(appid) = pos.first() else {
                fail("missing appID".to_string(), 1);
            };
            let purge_data = has_flag(rest, "--purge-data");
            let layout = match PenLayout::detect(explicit_root.as_deref()) {
                Ok(l) => l,
                Err(e) => fail(e, 1),
            };
            match uninstall_package(&layout, appid, purge_data) {
                Ok((resp, exit_code)) => {
                    if as_json {
                        println!("{}", serde_json::to_string(&resp).unwrap());
                    } else if exit_code == 0 {
                        println!("{}", resp.message);
                    } else {
                        eprintln!("Error ({exit_code}): {}", resp.message);
                    }
                    std::process::exit(exit_code);
                }
                Err(e) => fail(e, 1),
            }
        }
        "set-desktop" => {
            if pos.len() < 2 {
                fail("usage: miniapp_cli set-desktop <appID> <on|off>".to_string(), 1);
            }
            let appid = &pos[0];
            let show = match pos[1].as_str() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                other => fail(format!("invalid visibility value '{other}', expected on|off"), 1),
            };
            let layout = match PenLayout::detect(explicit_root.as_deref()) {
                Ok(l) => l,
                Err(e) => fail(e, 1),
            };
            match set_desktop_visibility(&layout, appid, show) {
                Ok(()) => {
                    if as_json {
                        println!(
                            "{}",
                            json!({ "ret": 0, "code": 0, "appid": appid, "showOnDesktop": show })
                        );
                    } else {
                        println!("Updated desktop visibility: {appid} -> {}", if show { "on" } else { "off" });
                    }
                }
                Err(e) => fail(e, 1),
            }
        }
        other => {
            fail(format!("unknown command: {other}"), 1);
        }
    }
}
