use crate::ops::{
    cmd_mtp_ls, cmd_mtp_pull, fetch_installed_apps, find_flag, find_rescue_dev,
    install_amr_on_device, run_interactive_shell, set_amr_desktop_on_device,
    uninstall_amr_on_device,
};
use crate::webui::{self, WebUiHandle};
use pen_pm_core::{inspect_amr_file, list_blacklist};
use rk_rescue_core::profile::{default_profiles_dir, ProfileStore};
use rk_rescue_core::protocol::adb_helper;
use rk_rescue_core::usb::{DeviceMode, UsbDeviceInfo};
use std::collections::HashSet;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

fn prompt_line(prompt: &str) -> Result<Option<String>, String> {
    print!("{prompt}");
    io::stdout()
        .flush()
        .map_err(|e| format!("flush stdout: {e}"))?;
    let mut line = String::new();
    let n = io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("read stdin: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn wait_for_enter_if(should_pause: bool, msg: &str) {
    if should_pause && io::stdin().is_terminal() {
        let _ = prompt_line(msg);
    }
}

pub(crate) fn clean_input_path(raw: &str) -> Option<PathBuf> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('&') {
        let after = rest.trim_start();
        if after.starts_with('\'') || after.starts_with('"') {
            s = after;
        }
    }
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s = &s[1..s.len() - 1];
    }
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub(crate) fn parse_multi_selection(input: &str, max_len: usize) -> Option<Result<Vec<usize>, String>> {
    if max_len == 0 {
        return None;
    }
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("all") || trimmed == "*" {
        return Some(Ok((0..max_len).collect()));
    }
    let tokens: Vec<&str> = trimmed
        .split(|c: char| c == ',' || c == '，' || c.is_ascii_whitespace())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() || !tokens.iter().all(|t| t.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for t in tokens {
        let idx = match t.parse::<usize>() {
            Ok(n) if n >= 1 && n <= max_len => n - 1,
            _ => {
                return Some(Err(format!(
                    "序号 '{t}' 超出范围（请输入 1~{max_len} 或 all）"
                )));
            }
        };
        if seen.insert(idx) {
            out.push(idx);
        }
    }
    Some(Ok(out))
}

pub(crate) fn scan_local_amr_files(search_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for dir in search_dirs {
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let is_amr = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("amr"))
                .unwrap_or(false);
            if !is_amr {
                continue;
            }
            let key = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if seen.insert(key) {
                files.push(p);
            }
        }
    }
    files.sort_by(|a, b| {
        let an = a
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let bn = b
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        an.cmp(&bn).then_with(|| a.cmp(b))
    });
    files
}

fn default_amr_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("amr"));
        dirs.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("amr"));
            dirs.push(parent.to_path_buf());
        }
    }
    dirs
}

fn mode_label_zh(mode: DeviceMode) -> &'static str {
    match mode {
        DeviceMode::StockAdb => "原厂系统 ADB",
        DeviceMode::Loader => "Rockusb Loader (可切 Maskrom)",
        DeviceMode::Maskrom => "BootROM Maskrom (就绪可引导)",
        DeviceMode::Fastboot => "RAM Fastboot (U-Boot 就绪)",
        DeviceMode::RescueMtpAdb => "内存救援模式 (MTP + Root ADB)",
    }
}

fn print_banner() {
    println!("============================================================");
    println!(
        "  YoudaoPenToolbox v{} · 有道词典笔内存救援与 AMR 管理向导",
        env!("CARGO_PKG_VERSION")
    );
    println!("  纯内存运行 · 零 eMMC 引导改动 · 支持 RK3566 / RK3562");
    println!("------------------------------------------------------------");
    println!("  [!! 严肃风险警告：变砖、数据丢失与官方保修影响 !!]");
    println!("  非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、");
    println!("  增加耗电、引发异常或影响官方保修，请确认由设备所有权人知情自愿操作。");
    println!("  进行内存救援引导、安装第三方 .amr 应用、挂载读写系统分区或切换");
    println!("  A/B 槽位均存在系统损坏（变砖）、数据丢失及丧失原厂官方保修的严肃");
    println!("  风险！操作前请务必先导出关键分区镜像，一切后果由操作者自行承担。");
    println!("------------------------------------------------------------");
    println!("  [重要声明] 独立第三方开源项目 (MIT License) · 非网易有道官方");
    println!("  • 与网易有道及瑞芯微无隶属/授权关系，型号名仅作兼容性说明。");
    println!("  • 仅走芯片标准 USB 内存引导，零漏洞利用，零有道闭源二进制。");
    println!("  • 仅供本人合法所有设备离线维护与救砖，禁商用破解，风险自担。");
    println!("  • 随时在菜单中输入 [a] 查看免责声明、MIT 许可与开源溯源全文。");
    println!("============================================================");
}

fn flow_show_legal_and_provenance() -> Result<(), String> {
    println!();
    println!("================ 免责声明、MIT 许可与二进制组件溯源 ================");
    println!("版本: YoudaoPenToolbox v{}", env!("CARGO_PKG_VERSION"));
    println!("开源协议: MIT License (Copyright (c) 2026-2027 CodingXiaoheng)");
    println!("[严肃风险警告] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有");
    println!("          体验、增加耗电、引发异常或影响官方保修，请确认由设备所有权人知情");
    println!("          自愿操作。引导、装包、改分区或切槽位均存在变砖、数据丢失与丧失");
    println!("          原厂官方保修的严肃风险，请务必提前备份关键分区镜像。");
    println!("独立声明: 与网易 / 网易有道及瑞芯微（Rockchip）无任何隶属、合作或授权");
    println!("          关系；产品名称与型号仅作硬件兼容性说明 (Nominative Fair Use)。");
    println!("合规边界: 零固件漏洞利用、零云端鉴权绕过、零改写 eMMC 引导分区；");
    println!("          内置付费黑名单双端拦截 (8001782559140681, 退出码 52)，");
    println!("          不提供 .amr 提取导出。仅供本人合法所有设备维护，风险自担。");
    println!("开源溯源: 不含任何有道闭源二进制（如 libfalcon.so）或私钥。");
    println!("          rescue.itb / usb471.bin / usb472.bin 仅集成开源上游组件");
    println!("          (Linux 6.1.172 GPL-2.0, U-Boot GPL-2.0+, BusyBox GPL-2.0,");
    println!("          adbd Apache-2.0, e2fsprogs, glibc LGPL-2.1, zlib) 与公开");
    println!("          Rockchip rkbin 启动固件，详情见 THIRD_PARTY_NOTICES.md。");
    println!("--------------------------------------------------------------------");
    println!("  [n] 在终端显示完整 THIRD_PARTY_NOTICES.md（二进制开源溯源全文）");
    println!("  [l] 在终端显示完整 LICENSE（MIT License 全文）");
    println!("  [回车] 返回主菜单");
    if let Some(ans) = prompt_line("请选择: ")? {
        match ans.to_ascii_lowercase().as_str() {
            "n" => {
                println!();
                println!("{}", webui::ASSET_NOTICES);
                let _ = prompt_line("按回车键返回...");
            }
            "l" => {
                println!();
                println!("{}", webui::ASSET_LICENSE);
                let _ = prompt_line("按回车键返回...");
            }
            _ => {}
        }
    }
    Ok(())
}

fn print_device_summary(devs: &[UsbDeviceInfo]) {
    if devs.is_empty() {
        println!("当前 USB 状态: 未检测到已连接的词典笔设备");
        return;
    }
    println!("当前 USB 状态: 检测到 {} 个设备", devs.len());
    for d in devs {
        let prod = d.product.as_deref().unwrap_or("-");
        println!(
            "  - {:04x}:{:04x}  {}  (product={})",
            d.vid,
            d.pid,
            mode_label_zh(d.mode),
            prod
        );
    }
}

fn print_blacklist_summary() {
    let bl = list_blacklist();
    println!("内置付费应用安装黑名单 ({}):", bl.len());
    for e in bl {
        println!("  - {}  {}  ({})", e.appid, e.name, e.reason);
    }
}

fn print_amr_preview_detail(path: &Path) {
    match inspect_amr_file(path) {
        Ok(prev) => {
            println!("------------------------------------------------------------");
            println!("文件:       {}", path.display());
            println!("应用名称:   {}", prev.app_name);
            println!("appID:      {}", prev.appid);
            println!("版本:       {}", prev.version);
            if !prev.category.is_empty() {
                println!("分类:       {}", prev.category);
            }
            println!(
                "大小:       {} B ({:.2} MiB)",
                prev.file_size,
                prev.file_size as f64 / 1_048_576.0
            );
            println!(
                "检测架构:   {}",
                if prev.detected_abis.is_empty() {
                    "纯 JS / 无原生 .so".to_string()
                } else {
                    prev.detected_abis.join(", ")
                }
            );
            if !prev.lib_subdirs.is_empty() {
                println!("原生库目录: {}", prev.lib_subdirs.join(", "));
            }
            println!("cert 校验:  {} 个文件", prev.cert_file_count);
            if prev.blacklisted {
                println!(
                    "状态:       [黑名单禁止安装] {}",
                    prev.blacklist_reason.unwrap_or_default()
                );
            } else if prev.core_protected {
                println!(
                    "状态:       [系统核心保护] {}",
                    prev.core_protected_reason.unwrap_or_default()
                );
            } else {
                println!("状态:       [可安装]");
            }
            println!("------------------------------------------------------------");
        }
        Err(e) => {
            println!("[错误] 无法解析 {}: {e}", path.display());
        }
    }
}

fn print_local_amr_candidates(candidates: &[PathBuf]) {
    if candidates.is_empty() {
        println!("（未在当前目录/程序目录/amr 目录中发现 .amr 文件，可直接拖入文件或文件夹路径）");
        return;
    }
    println!("自动发现本地 .amr 应用包 ({}):", candidates.len());
    for (i, p) in candidates.iter().enumerate() {
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| p.display().to_string());
        match inspect_amr_file(p) {
            Ok(prev) => {
                let abi = if prev.detected_abis.is_empty() {
                    "js".to_string()
                } else {
                    prev.detected_abis.join("/")
                };
                let status = if prev.blacklisted {
                    " [付费黑名单]"
                } else if prev.core_protected {
                    " [系统核心保护]"
                } else {
                    ""
                };
                println!(
                    "  [{}] {}  — {} v{} ({}, {}){}",
                    i + 1,
                    name,
                    prev.app_name,
                    prev.version,
                    prev.appid,
                    abi,
                    status
                );
            }
            Err(e) => {
                println!("  [{}] {}  — [解析失败: {e}]", i + 1, name);
            }
        }
    }
}

fn flow_offline_inspect() -> Result<(), String> {
    println!();
    print_blacklist_summary();
    let candidates = scan_local_amr_files(&default_amr_search_dirs());
    println!();
    print_local_amr_candidates(&candidates);
    println!();
    let Some(input) = prompt_line("输入序号、或拖入 .amr 文件路径预检（直接回车返回）: ")? else {
        return Ok(());
    };
    if input.is_empty() {
        return Ok(());
    }
    if let Some(res) = parse_multi_selection(&input, candidates.len()) {
        match res {
            Ok(idxs) => {
                for idx in idxs {
                    print_amr_preview_detail(&candidates[idx]);
                }
            }
            Err(e) => println!("[提示] {e}"),
        }
        return Ok(());
    }
    if let Some(p) = clean_input_path(&input) {
        if p.is_dir() {
            let sub = scan_local_amr_files(&[p]);
            if sub.is_empty() {
                println!("[提示] 该目录中未发现 .amr 文件。");
            } else {
                for f in sub {
                    print_amr_preview_detail(&f);
                }
            }
        } else {
            print_amr_preview_detail(&p);
        }
    }
    Ok(())
}

fn choose_profile(store: &ProfileStore) -> Result<Option<String>, String> {
    println!();
    println!("可选机型配置:");
    println!("  [0] 自动智能识别（推荐）");
    for (i, p) in store.profiles.iter().enumerate() {
        println!("  [{}] {}  [{}] ({})", i + 1, p.display_name, p.id, p.soc);
    }
    let Some(ans) = prompt_line("请输入序号（直接回车=自动识别）: ")? else {
        return Ok(None);
    };
    if ans.is_empty() || ans == "0" {
        return Ok(None);
    }
    match ans.parse::<usize>() {
        Ok(n) if n >= 1 && n <= store.profiles.len() => {
            Ok(Some(store.profiles[n - 1].id.clone()))
        }
        _ => {
            println!("[提示] 无效序号，已取消本次手动选择。");
            Err("cancelled".to_string())
        }
    }
}

fn wait_and_boot_to_rescue(
    pdir: &Path,
    explicit_profile: Option<&str>,
) -> Result<Option<UsbDeviceInfo>, String> {
    println!();
    let cur = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        rk_rescue_core::detect_primary_mode()?
    };
    let target = match cur {
        Some(d) => Some(d),
        None => {
            println!("正在等待词典笔 USB 连接（请按住【功能键】插线，最长等待 60 秒）...");
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                if Instant::now() > deadline {
                    return Err(
                        "等待设备连接超时。请确认数据线支持数据传输，并检查词典笔是否已关机后按住【功能键】插入。"
                            .to_string(),
                    );
                }
                let detected = {
                    let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
                    rk_rescue_core::detect_primary_mode()?
                };
                if let Some(d) = detected {
                    println!(
                        "  [发现] {:04x}:{:04x} {}",
                        d.vid,
                        d.pid,
                        mode_label_zh(d.mode)
                    );
                    break Some(d);
                }
                thread::sleep(Duration::from_millis(400));
            }
        }
    };

    if let Some(d) = target {
        if d.mode == DeviceMode::RescueMtpAdb {
            return Ok(Some(d));
        }
    }

    println!(
        "开始引导内存救援环境 (Profile: {})...",
        explicit_profile.unwrap_or("自动智能识别")
    );
    let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
    let prof = rk_rescue_core::boot_to_rescue(pdir, explicit_profile, |prog| {
        println!("  [{:>3}%] {}", prog.percent, prog.message);
    })?;
    println!(
        "[成功] 内存救援环境启动完成: {} ({})",
        prof.display_name, prof.id
    );
    let dev = rk_rescue_core::scan_devices()?
        .into_iter()
        .find(|d| d.mode == DeviceMode::RescueMtpAdb);
    Ok(dev)
}

fn phase_connect_and_boot(
    pdir: &Path,
    store: &ProfileStore,
    webui_handle: Option<&WebUiHandle>,
) -> Result<Option<UsbDeviceInfo>, String> {
    loop {
        println!();
        let scan_res = {
            let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            rk_rescue_core::scan_devices()
        };
        match scan_res {
            Ok(devs) => {
                if let Some(rescue) = devs
                    .iter()
                    .find(|d| d.mode == DeviceMode::RescueMtpAdb)
                    .cloned()
                {
                    println!(
                        "[已连接] 检测到词典笔已处于内存救援模式 ({:04x}:{:04x})！",
                        rescue.vid, rescue.pid
                    );
                    return Ok(Some(rescue));
                }
                println!("---------------- 第 1 步：连接词典笔并进入救援模式 ----------------");
                println!("  1. 将词典笔彻底关机（先拔下数据线）；");
                println!("  2. 按住侧边【功能键】不放，插入 USB 数据线连接电脑，2~3 秒后松开；");
                println!("  3. Windows 驱动提示: Loader/Maskrom 兼容官方 DriverAssitant (rockusb.sys)");
                println!("     或 Zadig (WinUSB)；进入救援模式后 Win10/11 通过 MSFT100 免驱枚举。");
                println!();
                print_device_summary(&devs);
            }
            Err(e) => {
                println!("[错误] 扫描 USB 设备失败: {e}");
            }
        }

        println!();
        println!("  [回车 / 1] 等待连接并一键启动内存救援环境（自动识别机型，推荐）");
        println!("  [2]        手动选择机型 Profile 后启动内存救援");
        if let Some(w) = webui_handle {
            println!("  [w]        在浏览器中打开图形化 WebUI ({})", w.url);
        }
        println!("  [r]        重新扫描 USB 设备");
        println!("  [l]        离线预检本地 .amr 包 & 查看内置付费黑名单（无需连接设备）");
        println!("  [a]        查看免责声明、MIT 开源许可与二进制组件开源溯源");
        println!("  [q]        退出向导");

        let Some(choice) = prompt_line("请选择操作 [1]: ")? else {
            return Ok(None);
        };
        let key = choice.to_ascii_lowercase();
        match key.as_str() {
            "" | "1" => match wait_and_boot_to_rescue(pdir, None) {
                Ok(Some(dev)) => return Ok(Some(dev)),
                Ok(None) => {
                    println!("[提示] 引导已结束，但暂未枚举到救援设备，请按 [r] 重扫重试。");
                }
                Err(e) => {
                    println!("[引导失败] {e}");
                    println!("提示：请检查 USB 数据线、是否按住【功能键】插线，以及 Windows 驱动状态后重试。");
                }
            },
            "2" => {
                let profile_id = match choose_profile(store) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                match wait_and_boot_to_rescue(pdir, profile_id.as_deref()) {
                    Ok(Some(dev)) => return Ok(Some(dev)),
                    Ok(None) => {
                        println!("[提示] 引导已结束，但暂未枚举到救援设备，请按 [r] 重扫重试。");
                    }
                    Err(e) => {
                        println!("[引导失败] {e}");
                        println!("提示：请检查 USB 数据线、机型 Profile 选择及驱动状态后重试。");
                    }
                }
            }
            "w" if webui_handle.is_some() => {
                if let Some(w) = webui_handle {
                    w.open_in_browser();
                    println!("已在默认浏览器中打开图形化 WebUI: {}", w.url);
                }
            }
            "r" => continue,
            "l" => flow_offline_inspect()?,
            "a" => flow_show_legal_and_provenance()?,
            "q" | "exit" | "quit" => return Ok(None),
            _ => println!("[提示] 无效选项 '{choice}'，请重新输入。"),
        }
    }
}

fn print_installed_apps_table(apps: &[pen_pm_core::InstalledAppInfo], show_index: bool) {
    if apps.is_empty() {
        println!("（列表为空）");
        return;
    }
    for (i, a) in apps.iter().enumerate() {
        let tag = if a.is_blacklisted {
            "黑名单"
        } else if a.is_system {
            "系统  "
        } else {
            "第三方"
        };
        let desk = if a.show_on_desktop { "显示" } else { "隐藏" };
        if show_index {
            println!(
                "  [{:>2}] [{}] {:<16} v{:<10} 槽位:{:<4} 桌面:{}  ({})",
                i + 1,
                tag,
                a.name,
                a.version,
                a.active_slot,
                desk,
                a.appid
            );
        } else {
            println!(
                "  [{}] {:<16} v{:<10} 槽位:{:<4} 桌面:{}  ({})",
                tag, a.name, a.version, a.active_slot, desk, a.appid
            );
        }
    }
}

fn flow_list_apps(dev: &UsbDeviceInfo) -> Result<(), String> {
    println!();
    let list = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        fetch_installed_apps(dev, false, false)?
    };
    println!(
        "机型: {} ({}) | 布局: {} | 注册表: {}",
        list.device_model,
        list.platform_id,
        if list.is_two_tier {
            "双层 (RK3562)"
        } else {
            "单层 (RK3566)"
        },
        list.registry_path
    );
    println!("已安装应用 ({}):", list.apps.len());
    print_installed_apps_table(&list.apps, false);
    if let Some(ans) = prompt_line("输入 h 查看含隐藏系统组件在内的完整列表（直接回车返回）: ")?
    {
        if ans.eq_ignore_ascii_case("h") {
            let full = {
                let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
                fetch_installed_apps(dev, false, true)?
            };
            println!();
            println!("完整应用列表（含隐藏系统组件，共 {}）:", full.apps.len());
            print_installed_apps_table(&full.apps, false);
        }
    }
    Ok(())
}

fn flow_install_amr(dev: &UsbDeviceInfo) -> Result<(), String> {
    println!();
    println!("[! 严肃风险警告] 非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发系统异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。");
    println!();
    let candidates = scan_local_amr_files(&default_amr_search_dirs());
    print_local_amr_candidates(&candidates);
    println!();
    println!("提示：支持输入序号多选（如 1 或 1,2 或 all），也支持直接从资源管理器拖入 .amr 文件或文件夹路径。");
    let Some(input) = prompt_line("请选择要安装的 .amr 包（直接回车取消）: ")? else {
        return Ok(());
    };
    if input.is_empty() {
        return Ok(());
    }

    let targets: Vec<PathBuf> = if let Some(res) = parse_multi_selection(&input, candidates.len()) {
        match res {
            Ok(idxs) => idxs.into_iter().map(|i| candidates[i].clone()).collect(),
            Err(e) => {
                println!("[提示] {e}");
                return Ok(());
            }
        }
    } else {
        let Some(p) = clean_input_path(&input) else {
            return Ok(());
        };
        if !p.exists() {
            println!("[错误] 路径不存在: {}", p.display());
            return Ok(());
        }
        if p.is_dir() {
            let found = scan_local_amr_files(&[p]);
            if found.is_empty() {
                println!("[提示] 该目录中未找到 .amr 文件。");
                return Ok(());
            }
            found
        } else {
            vec![p]
        }
    };

    let mut ok_count = 0usize;
    let mut skip_or_fail = 0usize;
    for path in &targets {
        println!();
        let prev = match inspect_amr_file(path) {
            Ok(p) => p,
            Err(e) => {
                println!("[跳过] 解析失败 {}: {e}", path.display());
                skip_or_fail += 1;
                continue;
            }
        };
        println!(
            "准备安装: {} ({}) v{}  [{}]",
            prev.app_name,
            prev.appid,
            prev.version,
            path.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        if prev.blacklisted {
            println!(
                "[拦截] {}",
                prev.blacklist_reason
                    .unwrap_or_else(|| "命中内置付费应用黑名单，禁止安装".to_string())
            );
            skip_or_fail += 1;
            continue;
        }
        if prev.core_protected {
            println!(
                "[拦截] {}",
                prev.core_protected_reason
                    .unwrap_or_else(|| "核心系统应用受保护，禁止覆盖安装".to_string())
            );
            skip_or_fail += 1;
            continue;
        }

        let mut force_arch = false;
        if !prev.detected_abis.is_empty() && !prev.detected_abis.iter().any(|a| a == "arm64") {
            println!(
                "[警告] 检测到原生库架构为 {:?}，不包含 arm64，可能无法在词典笔上正常运行。",
                prev.detected_abis
            );
            let Some(ans) = prompt_line("是否强制继续安装 (--force-arch)？[y/N]: ")? else {
                return Ok(());
            };
            if ans.eq_ignore_ascii_case("y") || ans.eq_ignore_ascii_case("yes") {
                force_arch = true;
            } else {
                println!("[跳过] 已取消安装 {}", prev.app_name);
                skip_or_fail += 1;
                continue;
            }
        }

        let inst_res = {
            let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            install_amr_on_device(dev, path, force_arch)
        };
        match inst_res {
            Ok((resp, _)) => {
                println!("[成功] {}", resp.message);
                ok_count += 1;
            }
            Err(e) => {
                println!("[失败] {}: {e}", prev.app_name);
                skip_or_fail += 1;
            }
        }
    }

    println!();
    println!("本次批量操作汇总: 成功 {ok_count}，失败/跳过 {skip_or_fail}");
    Ok(())
}

fn flow_uninstall_app(dev: &UsbDeviceInfo) -> Result<(), String> {
    println!();
    let list = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        fetch_installed_apps(dev, false, false)?
    };
    let removable: Vec<_> = list.apps.into_iter().filter(|a| a.can_uninstall).collect();
    if removable.is_empty() {
        println!("当前没有可卸载的第三方应用。");
        return Ok(());
    }
    println!("可卸载的第三方应用 ({}):", removable.len());
    print_installed_apps_table(&removable, true);
    let Some(ans) = prompt_line("请输入要卸载的序号或 appID（直接回车取消）: ")? else {
        return Ok(());
    };
    if ans.is_empty() {
        return Ok(());
    }
    let chosen = if let Ok(n) = ans.parse::<usize>() {
        if n >= 1 && n <= removable.len() {
            Some(&removable[n - 1])
        } else {
            None
        }
    } else {
        removable.iter().find(|a| a.appid == ans)
    };
    let (appid, display_name) = match chosen {
        Some(a) => (a.appid.as_str(), a.name.as_str()),
        None => {
            println!("[提示] 未找到匹配的可卸载应用 '{ans}'。");
            return Ok(());
        }
    };

    let Some(purge_ans) = prompt_line("是否同时清除该应用的用户数据 (--purge-data)？[y/N]: ")?
    else {
        return Ok(());
    };
    let purge_data =
        purge_ans.eq_ignore_ascii_case("y") || purge_ans.eq_ignore_ascii_case("yes");

    let confirm_prompt = format!(
        "确认卸载 {} ({}){}？[y/N]: ",
        display_name,
        appid,
        if purge_data {
            "【并清除数据】"
        } else {
            "（保留数据）"
        }
    );
    let Some(confirm) = prompt_line(&confirm_prompt)? else {
        return Ok(());
    };
    if !confirm.eq_ignore_ascii_case("y") && !confirm.eq_ignore_ascii_case("yes") {
        println!("已取消卸载。");
        return Ok(());
    }

    let (resp, _) = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        uninstall_amr_on_device(dev, appid, purge_data)?
    };
    println!("[成功] {}", resp.message);
    Ok(())
}

fn flow_toggle_desktop(dev: &UsbDeviceInfo) -> Result<(), String> {
    println!();
    let list = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        fetch_installed_apps(dev, false, false)?
    };
    let toggleable: Vec<_> = list
        .apps
        .into_iter()
        .filter(|a| a.can_toggle_desktop)
        .collect();
    if toggleable.is_empty() {
        println!("当前没有可切换桌面显隐的第三方应用。");
        return Ok(());
    }
    println!("可切换桌面显隐的应用 ({}):", toggleable.len());
    print_installed_apps_table(&toggleable, true);
    let Some(ans) = prompt_line("请输入要切换的序号或 appID（直接回车取消）: ")? else {
        return Ok(());
    };
    if ans.is_empty() {
        return Ok(());
    }
    let chosen = if let Ok(n) = ans.parse::<usize>() {
        if n >= 1 && n <= toggleable.len() {
            Some(&toggleable[n - 1])
        } else {
            None
        }
    } else {
        toggleable.iter().find(|a| a.appid == ans)
    };
    let Some(app) = chosen else {
        println!("[提示] 未找到匹配的应用 '{ans}'。");
        return Ok(());
    };
    let new_show = !app.show_on_desktop;
    {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        set_amr_desktop_on_device(dev, &app.appid, new_show)?;
    }
    println!(
        "[成功] {} ({}) 已设置为桌面{}",
        app.name,
        app.appid,
        if new_show { "显示" } else { "隐藏" }
    );
    Ok(())
}

fn flow_slot_info(dev: &UsbDeviceInfo) -> Result<(), String> {
    println!();
    let info = {
        let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
        adb_helper::rescue_shell(dev, "rescue-ctl slot-info")?
    };
    println!("---------------- A/B 启动槽位状态 ----------------");
    print!("{info}");
    if !info.ends_with('\n') {
        println!();
    }
    println!("--------------------------------------------------");
    let Some(ans) = prompt_line("输入 a 或 b 可切换活动槽位（直接回车返回）: ")? else {
        return Ok(());
    };
    let target = ans.to_ascii_lowercase();
    if target == "a" || target == "b" {
        let out = {
            let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            adb_helper::rescue_shell(dev, &format!("rescue-ctl switch-slot {target}"))?
        };
        print!("{out}");
        if !out.ends_with('\n') {
            println!();
        }
        println!("[成功] 已切换活动槽位至 {target}。");
    }
    Ok(())
}

fn flow_mtp_backup(prog: &str) -> Result<(), String> {
    println!();
    #[cfg(target_os = "windows")]
    {
        let _ = prog;
        println!("在 Windows 10/11 下，救援设备的两个 MTP 存储会自动挂载到「此电脑」:");
        println!("  - Partitions                               (各分区目录，可读写)");
        println!("  - Firmware Backup & Logs (Read-Only)       (诊断日志与 64 位流式镜像备份)");
        let Some(ans) = prompt_line("是否打开「此电脑 / 文件资源管理器」？[Y/n]: ")? else {
            return Ok(());
        };
        if ans.is_empty()
            || ans.eq_ignore_ascii_case("y")
            || ans.eq_ignore_ascii_case("yes")
        {
            use std::process::Command;
            let _ = Command::new("explorer.exe")
                .arg("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
                .spawn();
            println!("已打开文件资源管理器。");
        }
        return Ok(());
    }

    #[cfg(not(target_os = "windows"))]
    {
        cmd_mtp_ls(None, prog)?;
        println!();
        let Some(remote) = prompt_line("如需导出镜像/文件，请输入远端路径（直接回车返回）: ")?
        else {
            return Ok(());
        };
        if remote.is_empty() {
            return Ok(());
        }
        let Some(local) = prompt_line("请输入本地保存路径: ")? else {
            return Ok(());
        };
        let Some(local_path) = clean_input_path(&local) else {
            return Ok(());
        };
        cmd_mtp_pull(&[remote, local_path.to_string_lossy().to_string()], prog)?;
        Ok(())
    }
}

fn phase_manage_rescue(
    prog: &str,
    pause_on_exit: bool,
    webui_handle: Option<&WebUiHandle>,
) -> Result<bool, String> {
    loop {
        let (dev, apps_res) = {
            let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            let d = match find_rescue_dev(prog) {
                Ok(d) => d,
                Err(_) => {
                    println!();
                    println!("[提示] 救援设备连接已断开，返回连接向导...");
                    return Ok(true);
                }
            };
            let apps = fetch_installed_apps(&d, false, false);
            (d, apps)
        };

        println!();
        println!("================ 第 2 步：救援环境与 AMR 应用管理 ================");
        match apps_res {
            Ok(list) => {
                let third_party = list.apps.iter().filter(|a| !a.is_system).count();
                println!(
                    "【内存救援已就绪】机型: {} ({}, {}布局) | 已安装应用: {} (第三方: {})",
                    list.device_model,
                    list.platform_id,
                    if list.is_two_tier { "双层" } else { "单层" },
                    list.apps.len(),
                    third_party
                );
            }
            Err(_) => {
                println!(
                    "【内存救援已就绪】USB {:04x}:{:04x} ({})",
                    dev.vid,
                    dev.pid,
                    dev.product.as_deref().unwrap_or("Rockchip Rescue")
                );
            }
        }
        println!("------------------------------------------------------------------");
        println!("  [1] 查看已安装应用列表");
        println!("  [2] 安装 / 升级本地 .amr 应用（支持序号多选或直接拖入文件/文件夹）");
        println!("  [3] 卸载已安装的第三方应用");
        println!("  [4] 切换第三方应用「桌面显示 / 隐藏」");
        println!("  [5] 本地 .amr 包预检 & 查看内置付费应用黑名单");
        println!("  [6] 进入救援模式 Root Shell 终端（输入 exit 返回向导）");
        println!("  [7] 查看 / 切换系统 A/B 启动槽位");
        println!("  [8] MTP 分区浏览与固件备份");
        if let Some(w) = webui_handle {
            println!("  [w] 在浏览器中打开图形化 WebUI ({})", w.url);
        }
        println!("  [0] 安全重启回词典笔原系统并退出（推荐）");
        println!("  [a] 查看免责声明、MIT 开源许可与二进制组件开源溯源");
        println!("  [q] 保持救援状态，仅退出本向导");
        println!("------------------------------------------------------------------");

        let Some(choice) = prompt_line("请选择操作: ")? else {
            return Ok(false);
        };
        let key = choice.to_ascii_lowercase();

        let action_res: Result<(), String> = match key.as_str() {
            "1" => flow_list_apps(&dev),
            "2" => flow_install_amr(&dev),
            "3" => flow_uninstall_app(&dev),
            "4" => flow_toggle_desktop(&dev),
            "5" => flow_offline_inspect(),
            "6" => {
                println!();
                println!("提示：输入 exit 并回车即可返回向导菜单。");
                run_interactive_shell(&dev, prog)
            }
            "7" => flow_slot_info(&dev),
            "8" => flow_mtp_backup(prog),
            "w" if webui_handle.is_some() => {
                if let Some(w) = webui_handle {
                    w.open_in_browser();
                    println!("已在默认浏览器中打开图形化 WebUI: {}", w.url);
                }
                Ok(())
            }
            "0" => {
                let rb_res = {
                    let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
                    adb_helper::rescue_reboot(&dev, "normal")
                };
                match rb_res {
                    Ok(()) => {
                        println!();
                        println!("[完成] 已发送安全卸载分区并重启回词典笔原系统指令，现在可以拔下数据线。");
                    }
                    Err(e) => {
                        println!("[错误] 发送重启指令失败: {e}");
                        continue;
                    }
                }
                wait_for_enter_if(pause_on_exit, "按回车键关闭窗口...");
                return Ok(false);
            }
            "a" => flow_show_legal_and_provenance(),
            "q" | "exit" | "quit" => {
                println!();
                println!(
                    "已退出向导（词典笔仍保持在内存救援模式，稍后可运行 `{prog} reboot normal` 重启回原系统）。"
                );
                return Ok(false);
            }
            "" => Ok(()),
            _ => {
                println!("[提示] 无效选项 '{choice}'，请输入菜单中的序号。");
                Ok(())
            }
        };

        if let Err(e) = action_res {
            println!("[错误] {e}");
            let disconnected = {
                let _g = webui::usb_op_lock().lock().unwrap_or_else(|e| e.into_inner());
                find_rescue_dev(prog).is_err()
            };
            if disconnected {
                println!("[提示] 救援设备连接已断开，返回连接向导...");
                return Ok(true);
            }
        }
    }
}

pub fn run_wizard(args: &[String], prog: &str, pause_on_exit: bool) -> Result<(), String> {
    print_banner();

    let pdir = find_flag(args, "--profiles-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_profiles_dir);
    let store = match ProfileStore::load(&pdir) {
        Ok(s) => {
            println!("[就绪] 已加载 {} 个机型固件配置 ({})", s.profiles.len(), pdir.display());
            s
        }
        Err(e) => {
            println!();
            println!(
                "[错误] 未找到 profiles 机型固件目录 ({})：请确保已将压缩包完整解压到文件夹后再运行，切勿直接在压缩包预览窗口中双击单文件。",
                pdir.display()
            );
            println!("详细信息: {e}");
            wait_for_enter_if(pause_on_exit, "按回车键关闭窗口...");
            return Err(e);
        }
    };

    let no_webui = args.iter().any(|a| a == "--no-webui");
    let webui_port = find_flag(args, "--port").and_then(|s| s.parse::<u16>().ok());
    let auto_open_browser =
        (pause_on_exit && cfg!(target_os = "windows")) || args.iter().any(|a| a == "--open-webui");
    let webui_handle = if no_webui {
        None
    } else {
        match webui::start_webui_background(pdir.clone(), webui_port, auto_open_browser) {
            Ok(h) => {
                if auto_open_browser {
                    println!(
                        "[WebUI] 本地图形化控制台已启动并在默认浏览器打开: {} （输入 w 可重新打开）",
                        h.url
                    );
                } else {
                    println!(
                        "[WebUI] 本地图形化控制台已在后台就绪: {} （输入 w 可在浏览器打开）",
                        h.url
                    );
                }
                Some(h)
            }
            Err(e) => {
                println!("[提示] 本地 WebUI 启动跳过: {e}");
                None
            }
        }
    };

    loop {
        let Some(_rescue_dev) = phase_connect_and_boot(&pdir, &store, webui_handle.as_ref())?
        else {
            return Ok(());
        };
        let reconnect = phase_manage_rescue(prog, pause_on_exit, webui_handle.as_ref())?;
        if !reconnect {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), id));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn clean_input_path_strips_quotes_whitespace_and_ps_operator() {
        assert_eq!(clean_input_path("   "), None);
        assert_eq!(
            clean_input_path("  \"C:\\path with spaces\\app.amr\"  "),
            Some(PathBuf::from("C:\\path with spaces\\app.amr"))
        );
        assert_eq!(
            clean_input_path("'D:\\词典笔\\应用.amr'"),
            Some(PathBuf::from("D:\\词典笔\\应用.amr"))
        );
        assert_eq!(
            clean_input_path("& 'C:\\Program Files\\demo.amr'"),
            Some(PathBuf::from("C:\\Program Files\\demo.amr"))
        );
        assert_eq!(
            clean_input_path("/home/user/demo.amr"),
            Some(PathBuf::from("/home/user/demo.amr"))
        );
    }

    #[test]
    fn parse_multi_selection_handles_indices_all_and_paths() {
        assert_eq!(parse_multi_selection("1", 0), None);
        assert_eq!(parse_multi_selection("all", 3), Some(Ok(vec![0, 1, 2])));
        assert_eq!(parse_multi_selection("*", 2), Some(Ok(vec![0, 1])));
        assert_eq!(
            parse_multi_selection("2, 1, 2 3", 4),
            Some(Ok(vec![1, 0, 2]))
        );
        assert_eq!(
            parse_multi_selection("1，3", 3),
            Some(Ok(vec![0, 2]))
        );
        assert!(parse_multi_selection("0", 3).unwrap().is_err());
        assert!(parse_multi_selection("4", 3).unwrap().is_err());
        assert_eq!(parse_multi_selection("C:\\apps\\demo.amr", 3), None);
        assert_eq!(parse_multi_selection("./demo.amr", 3), None);
    }

    #[test]
    fn scan_local_amr_files_discovers_case_insensitive_and_dedups() {
        let tmp = TempDir::new("wizard_scan");
        let sub = tmp.path().join("amr");
        fs::create_dir_all(&sub).unwrap();
        let f1 = tmp.path().join("b_app.AMR");
        let f2 = sub.join("a_app.amr");
        let f3 = tmp.path().join("readme.txt");
        fs::write(&f1, b"1").unwrap();
        fs::write(&f2, b"2").unwrap();
        fs::write(&f3, b"3").unwrap();

        let found = scan_local_amr_files(&[
            tmp.path().to_path_buf(),
            sub.clone(),
            tmp.path().to_path_buf(),
        ]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].file_name().unwrap(), "a_app.amr");
        assert_eq!(found[1].file_name().unwrap(), "b_app.AMR");
    }
}
