use crate::amr::{extract_amr_to_dir, extract_category, inspect_amr_file, json_str, read_icon_base64};
use crate::blacklist::{
    check_install_blacklist, is_core_non_overwritable_system_app, is_stock_system_category,
    is_system_non_desktop_category, is_system_shell_or_overlay_appid,
};
use crate::device_layout::PenLayout;
use crate::elf_rpath::{patch_libs_rpath, process_arch_libs};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub const EXIT_NOT_FOUND: i32 = 50;
pub const EXIT_SYSTEM_PROTECTED: i32 = 51;
pub const EXIT_BLACKLISTED: i32 = 52;

static INSTALL_SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAppInfo {
    pub appid: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub flag: u32,
    pub is_system: bool,
    pub can_uninstall: bool,
    pub can_toggle_desktop: bool,
    pub show_on_desktop: bool,
    pub is_blacklisted: bool,
    pub active_slot: String,
    pub install_path: String,
    pub package_dir: String,
    pub icon_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledListResponse {
    pub ret: i32,
    pub device_model: String,
    pub platform_id: String,
    pub is_two_tier: bool,
    pub is_rescue_root: bool,
    pub registry_path: String,
    pub install_root: String,
    pub apps: Vec<InstalledAppInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResponse {
    pub ret: i32,
    pub code: i32,
    pub appid: String,
    pub name: String,
    pub version: String,
    pub install_path: String,
    pub package_dir: String,
    pub slot: String,
    pub upgraded: bool,
    pub arch_libs_selected: Option<String>,
    pub rpath_patched_count: usize,
    pub whitelist_flag_ensured: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallResponse {
    pub ret: i32,
    pub code: i32,
    pub appid: String,
    pub tombstoned: bool,
    pub purged_data: bool,
    pub message: String,
}

fn ensure_trailing_slash(p: &str) -> String {
    if p.is_empty() || p.ends_with('/') {
        p.to_string()
    } else {
        format!("{p}/")
    }
}

fn strip_trailing_slashes(p: &str) -> String {
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() && p.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_fs_write_err(action: &str, path: &Path, e: std::io::Error) -> String {
    if e.raw_os_error() == Some(30) {
        format!(
            "{action} {} 失败: 目标分区当前为只读挂载 (EROFS)，请先执行 `rescue-ctl remount rw all` 后重试",
            path.display()
        )
    } else {
        format!("{action} {} 失败: {e}", path.display())
    }
}

fn write_file_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format_fs_write_err("创建目录", parent, e))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    {
        let mut f = File::create(&tmp)
            .map_err(|e| format_fs_write_err("创建临时文件", &tmp, e))?;
        f.write_all(content)
            .map_err(|e| format_fs_write_err("写入", &tmp, e))?;
        let _ = f.flush();
        let _ = f.sync_all();
    }
    fs::rename(&tmp, path).map_err(|e| format_fs_write_err("原子替换", path, e))
}

fn load_registry_value(reg_path: &Path) -> Result<Value, String> {
    if !reg_path.is_file() {
        return Ok(json!({ "packages": [] }));
    }
    let txt = fs::read_to_string(reg_path)
        .map_err(|e| format!("读取注册表 {} 失败: {e}", reg_path.display()))?;
    let mut val: Value = serde_json::from_str(&txt)
        .map_err(|e| format!("解析注册表 {} JSON 失败: {e}", reg_path.display()))?;
    if !val.is_object() {
        return Err(format!("注册表 {} 根节点不是对象", reg_path.display()));
    }
    if !val.get("packages").map(|v| v.is_array()).unwrap_or(false) {
        val["packages"] = json!([]);
    }
    Ok(val)
}

fn backup_registry_once(reg_path: &Path) {
    if !reg_path.is_file() {
        return;
    }
    let bak = reg_path.with_file_name("packages.json.toolbox-bak");
    if !bak.exists() {
        let _ = fs::copy(reg_path, bak);
    }
}

fn sync_fs() {
    #[cfg(unix)]
    unsafe {
        libc::sync();
    }
}

fn eval_add_desktop(props: Option<&Value>, platform_id: &str, default_val: bool) -> bool {
    let Some(props) = props.and_then(|v| v.as_object()) else {
        return default_val;
    };
    if props.get("Invisible").and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    let Some(ad) = props.get("addDesktop") else {
        return default_val;
    };
    if let Some(b) = ad.as_bool() {
        return b;
    }
    if let Some(obj) = ad.as_object() {
        if let Some(b) = obj.get(platform_id).and_then(|v| v.as_bool()) {
            return b;
        }
        // Fallback keys for compatible platforms (note: stock X6P packages.json uses `melon_platform`)
        let fallbacks: &[&str] = if platform_id == "melon_pro_platform" {
            &["melon_platform", "melon_pro_platform", "olive_platform", "popcorn_platform", "almond_platform"]
        } else {
            &["melon_platform", "melon_pro_platform", "olive_platform", "almond_platform", "popcorn_platform", "y02_1_platform", "x3s_platform"]
        };
        for fb in fallbacks {
            if let Some(b) = obj.get(*fb).and_then(|v| v.as_bool()) {
                return b;
            }
        }
    }
    default_val
}

fn resolve_pkg_host_dir(layout: &PenLayout, appid: &str, install_path_runtime: &str, slot_b: bool) -> Option<PathBuf> {
    if !install_path_runtime.is_empty() {
        let clean = strip_trailing_slashes(install_path_runtime);
        let direct = layout.to_host_path(&clean);
        if direct.is_dir() {
            return Some(direct);
        }
        let pref = if slot_b { ["b", "a"] } else { ["a", "b"] };
        for s in pref {
            let sub = direct.join(s);
            if sub.is_dir() {
                return Some(sub);
            }
        }
    }
    let pref = if slot_b { ["/b", "/a", ""] } else { ["/a", "/b", ""] };
    for root in &layout.package_search_roots_runtime {
        for sub in pref {
            let cand = layout.to_host_path(&format!("{root}/{appid}{sub}"));
            if cand.join("manifest.json").is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn resolve_icon_host_path(pkg_dir: &Path, props: Option<&Value>, raw_icon: &str, platform_id: &str) -> Option<PathBuf> {
    if let Some(icons) = props.and_then(|p| p.get("Icons")).and_then(|v| v.as_object()) {
        for key in [platform_id, "melon_platform", "melon_pro_platform", "olive_platform", "almond_platform", "popcorn_platform", "default"] {
            if let Some(rel) = icons.get(key).and_then(|v| v.as_str()) {
                if !rel.is_empty() {
                    let p = if rel.starts_with('/') {
                        PathBuf::from(rel)
                    } else {
                        pkg_dir.join(rel)
                    };
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    if !raw_icon.is_empty() {
        let p = pkg_dir.join(raw_icon);
        if p.is_file() {
            return Some(p);
        }
    }
    for fb in ["icon.png", "app_icon.png", "assets/icon.png", "logo.png"] {
        let p = pkg_dir.join(fb);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn list_installed_packages(
    layout: &PenLayout,
    include_icons: bool,
    include_hidden: bool,
) -> Result<InstalledListResponse, String> {
    let reg_host = layout.writable_registry_host();
    let reg_val = load_registry_value(&reg_host)?;
    let arr = reg_val
        .get("packages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut by_id: BTreeMap<String, InstalledAppInfo> = BTreeMap::new();

    for item in arr {
        let appid = json_str(&item, "appid");
        if appid.is_empty() {
            continue;
        }
        let flag = item.get("flag").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if (flag & 0x1000) != 0 {
            // Tombstoned preset
            continue;
        }
        let raw_cat = {
            let c = json_str(&item, "category");
            if !c.is_empty() { c } else { json_str(&item, "Category") }
        };
        let preset_meta = layout.preset_meta.get(&appid);
        let category = if !raw_cat.is_empty() {
            raw_cat
        } else {
            preset_meta.map(|m| m.category.clone()).unwrap_or_default()
        };
        let props = item.get("props").filter(|v| v.is_object());
        let invisible_prop = props
            .and_then(|p| p.get("Invisible"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || preset_meta.map(|m| m.invisible).unwrap_or(false);

        if !include_hidden {
            if (flag & 0x2000) != 0
                || invisible_prop
                || is_system_non_desktop_category(&category)
                || is_system_shell_or_overlay_appid(&appid)
            {
                continue;
            }
        }

        let name = {
            let n = json_str(&item, "name");
            if !n.is_empty() {
                n
            } else {
                preset_meta.map(|m| m.name.clone()).unwrap_or_else(|| appid.clone())
            }
        };
        let version = {
            let v = json_str(&item, "version");
            if !v.is_empty() { v } else { "1.0.0".to_string() }
        };
        let install_path = json_str(&item, "installPath");
        let package_dir = json_str(&item, "packageDir");
        let slot_b = item.get("b").and_then(|v| v.as_bool()).unwrap_or(false);
        let clean_ip = strip_trailing_slashes(&install_path);
        let active_slot = if clean_ip.ends_with("/b") {
            "b".to_string()
        } else if clean_ip.ends_with("/a") {
            "a".to_string()
        } else {
            "flat".to_string()
        };

        let is_preset = layout.system_preset_ids.contains(&appid);
        let is_core = is_core_non_overwritable_system_app(&appid, &category);
        let support_uninstall_false = props
            .and_then(|p| p.get("supportUnInstall"))
            .and_then(|v| v.as_bool())
            == Some(false);
        let is_system = is_preset
            || is_core
            || (flag & 0x3) != 0
            || is_stock_system_category(&category)
            || support_uninstall_false;
        let can_uninstall = !is_core && (flag & 0x1) == 0 && !is_preset && !support_uninstall_false;

        let default_show = preset_meta.and_then(|m| m.add_desktop).unwrap_or(true);
        let show_on_desktop = if is_system_non_desktop_category(&category)
            || is_system_shell_or_overlay_appid(&appid)
        {
            false
        } else {
            eval_add_desktop(props, &layout.platform_id, default_show)
        };
        let can_toggle_desktop = !is_system && (flag & 0x3) == 0;
        let is_blacklisted = check_install_blacklist(&appid, &name).is_some();

        let icon_base64 = if include_icons {
            let raw_icon = json_str(&item, "icon");
            resolve_pkg_host_dir(layout, &appid, &install_path, slot_b)
                .and_then(|d| resolve_icon_host_path(&d, props, &raw_icon, &layout.platform_id))
                .and_then(|p| read_icon_base64(&p))
        } else {
            None
        };

        by_id.insert(
            appid.clone(),
            InstalledAppInfo {
                appid,
                name,
                version,
                category,
                flag,
                is_system,
                can_uninstall,
                can_toggle_desktop,
                show_on_desktop,
                is_blacklisted,
                active_slot,
                install_path,
                package_dir,
                icon_base64,
            },
        );
    }

    let mut apps: Vec<InstalledAppInfo> = by_id.into_values().collect();
    // Sort third-party apps first, then alphabetically by name
    apps.sort_by(|a, b| a.is_system.cmp(&b.is_system).then_with(|| a.name.cmp(&b.name)));

    Ok(InstalledListResponse {
        ret: 0,
        device_model: layout.device_model.clone(),
        platform_id: layout.platform_id.clone(),
        is_two_tier: layout.is_two_tier,
        is_rescue_root: layout.is_rescue_root,
        registry_path: layout.writable_registry_runtime.clone(),
        install_root: layout.install_pkg_root_runtime.clone(),
        apps,
    })
}

pub fn install_amr(
    layout: &PenLayout,
    amr_path: &Path,
    force_arch: bool,
) -> Result<(InstallResponse, i32), String> {
    let preview = inspect_amr_file(amr_path)?;

    if preview.blacklisted {
        let msg = preview
            .blacklist_reason
            .unwrap_or_else(|| format!("付费应用 {} 命中内置黑名单，禁止安装", preview.appid));
        return Ok((
            InstallResponse {
                ret: -1,
                code: EXIT_BLACKLISTED,
                appid: preview.appid,
                name: preview.app_name,
                version: preview.version,
                install_path: String::new(),
                package_dir: String::new(),
                slot: String::new(),
                upgraded: false,
                arch_libs_selected: None,
                rpath_patched_count: 0,
                whitelist_flag_ensured: false,
                message: msg,
            },
            EXIT_BLACKLISTED,
        ));
    }

    if preview.core_protected {
        return Ok((
            InstallResponse {
                ret: -1,
                code: EXIT_SYSTEM_PROTECTED,
                appid: preview.appid,
                name: preview.app_name,
                version: preview.version,
                install_path: String::new(),
                package_dir: String::new(),
                slot: String::new(),
                upgraded: false,
                arch_libs_selected: None,
                rpath_patched_count: 0,
                whitelist_flag_ensured: false,
                message: preview
                    .core_protected_reason
                    .unwrap_or_else(|| "核心系统应用受保护，禁止覆盖安装".to_string()),
            },
            EXIT_SYSTEM_PROTECTED,
        ));
    }

    if !force_arch && !preview.detected_abis.is_empty() && !preview.detected_abis.iter().any(|a| a == "arm64") {
        return Ok((
            InstallResponse {
                ret: -1,
                code: 1,
                appid: preview.appid,
                name: preview.app_name,
                version: preview.version,
                install_path: String::new(),
                package_dir: String::new(),
                slot: String::new(),
                upgraded: false,
                arch_libs_selected: None,
                rpath_patched_count: 0,
                whitelist_flag_ensured: false,
                message: format!(
                    "原生库架构不兼容: 检测到 {:?}，当前设备需要 arm64",
                    preview.detected_abis
                ),
            },
            1,
        ));
    }

    let pkg_root_host = layout.install_pkg_root_host();
    fs::create_dir_all(&pkg_root_host)
        .map_err(|e| format_fs_write_err("创建包根目录", &pkg_root_host, e))?;

    let seq = INSTALL_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_dir = pkg_root_host.join(format!(".installing_{}_{}", std::process::id(), seq));

    let extract_res = extract_amr_to_dir(amr_path, &stage_dir);
    let manifest = match extract_res {
        Ok(m) => m,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    let arch_libs_selected = match process_arch_libs(&stage_dir, &layout.arch, &layout.plat_stems) {
        Ok(sel) => sel,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    let reg_host = layout.writable_registry_host();
    let mut reg_val = load_registry_value(&reg_host).unwrap_or_else(|_| json!({ "packages": [] }));
    let arr = reg_val
        .get_mut("packages")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "packages.json 缺少 packages 数组".to_string())?;

    let mut existing_idx: Option<usize> = None;
    let mut existing_b = false;
    let mut existing_flag: u32 = 0;
    let mut existing_cat = String::new();
    let mut existing_install_path = String::new();
    let mut existing_package_dir = String::new();
    let mut existing_add_desktop: Option<Value> = None;

    for (idx, it) in arr.iter().enumerate() {
        if json_str(it, "appid") == preview.appid {
            existing_idx = Some(idx);
            existing_b = it.get("b").and_then(|v| v.as_bool()).unwrap_or(false);
            existing_flag = it.get("flag").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            existing_cat = {
                let c = json_str(it, "category");
                if !c.is_empty() { c } else { json_str(it, "Category") }
            };
            existing_install_path = json_str(it, "installPath");
            existing_package_dir = json_str(it, "packageDir");
            if let Some(ad) = it.get("props").and_then(|p| p.get("addDesktop")) {
                if ad.is_boolean() || ad.is_object() {
                    existing_add_desktop = Some(ad.clone());
                }
            }
            break;
        }
    }

    let mf_cat = extract_category(&manifest);
    let final_cat = if !mf_cat.is_empty() { mf_cat } else { existing_cat };
    let upgraded = existing_idx.is_some();

    // Determine runtime app base dir & A/B slot flip
    let clean_existing_ip = strip_trailing_slashes(&existing_install_path);
    let app_base_runtime = if !clean_existing_ip.is_empty()
        && !clean_existing_ip.starts_with("/etc/")
        && !clean_existing_ip.starts_with("/oem/")
        && !clean_existing_ip.starts_with("/usr/")
    {
        if clean_existing_ip.ends_with("/a") || clean_existing_ip.ends_with("/b") {
            clean_existing_ip[..clean_existing_ip.len() - 2].to_string()
        } else {
            clean_existing_ip.clone()
        }
    } else if !existing_package_dir.is_empty() {
        strip_trailing_slashes(&existing_package_dir)
    } else {
        format!("{}/{}", layout.install_pkg_root_runtime, preview.appid)
    };

    let next_b = if upgraded { !existing_b } else { false };
    let slot_name = if next_b { "b" } else { "a" };
    let install_target_runtime = ensure_trailing_slash(&format!("{app_base_runtime}/{slot_name}"));
    let package_dir_runtime = ensure_trailing_slash(&app_base_runtime);

    let app_base_host = layout.to_host_path(&app_base_runtime);
    let install_target_host = layout.to_host_path(strip_trailing_slashes(&install_target_runtime).as_str());
    let backup_target_host = app_base_host.join(format!("{slot_name}.old"));

    fs::create_dir_all(&app_base_host)
        .map_err(|e| format!("创建应用目录 {} 失败: {e}", app_base_host.display()))?;
    fs::create_dir_all(app_base_host.join("data"))
        .map_err(|e| format!("创建应用 data 目录失败: {e}"))?;
    let _ = fs::create_dir_all(layout.app_data_root_host().join(&preview.appid));

    if backup_target_host.exists() {
        let _ = fs::remove_dir_all(&backup_target_host);
    }
    if install_target_host.exists() {
        fs::rename(&install_target_host, &backup_target_host)
            .map_err(|e| format!("备份旧槽位 {} 失败: {e}", install_target_host.display()))?;
    }
    if let Err(e) = fs::rename(&stage_dir, &install_target_host) {
        if backup_target_host.exists() {
            let _ = fs::rename(&backup_target_host, &install_target_host);
        }
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("移动解压包至 {} 失败: {e}", install_target_host.display()));
    }
    if backup_target_host.exists() {
        let _ = fs::remove_dir_all(&backup_target_host);
    }

    // Patch ELF DT_RUNPATH for private sibling .so libraries (mirrors chrpathSoFiles/patchelf)
    let libs_host = install_target_host.join("libs");
    let runtime_libs_dir = format!("{install_target_runtime}libs/");
    let rpath_patched_count = patch_libs_rpath(&libs_host, &runtime_libs_dir).unwrap_or(0);

    // Compute flags (matching Stock libfalcon.so semantics)
    let is_system = layout.system_preset_ids.contains(&preview.appid)
        || (upgraded && (existing_flag & 0x3) != 0)
        || is_stock_system_category(&final_cat)
        || manifest
            .get("props")
            .and_then(|p| p.get("supportUnInstall"))
            .and_then(|v| v.as_bool())
            == Some(false);
    let mut final_flag: u32 = if is_system {
        if upgraded && existing_flag != 0 {
            (existing_flag & !0x1000) | 0x3
        } else {
            3
        }
    } else {
        (existing_flag & !0x1003) | 0x4000
    };
    if manifest
        .get("props")
        .and_then(|p| p.get("Invisible"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        final_flag |= 0x2000;
    }

    let mut final_props = manifest
        .get("props")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(prev_ad) = existing_add_desktop {
        final_props["addDesktop"] = prev_ad;
    }

    let icon_field = {
        let ic = json_str(&manifest, "icon");
        if !ic.is_empty() { ic } else { "icon.png".to_string() }
    };

    let new_entry = json!({
        "appid": preview.appid,
        "b": next_b,
        "category": final_cat,
        "flag": final_flag,
        "icon": icon_field,
        "installPath": install_target_runtime,
        "packageDir": package_dir_runtime,
        "name": preview.app_name,
        "props": final_props,
        "version": preview.version,
    });

    if let Some(idx) = existing_idx {
        arr[idx] = new_entry;
    } else {
        arr.push(new_entry);
    }

    backup_registry_once(&reg_host);
    let serialized = format!(
        "{}\n",
        serde_json::to_string_pretty(&reg_val).map_err(|e| format!("序列化 packages.json 失败: {e}"))?
    );
    write_file_atomic(&reg_host, serialized.as_bytes())?;

    // Ensure Stock firmware won't wipe sideloaded third-party apps on next boot
    let mut whitelist_flag_ensured = false;
    let userdata_host = layout.to_host_path("/userdata");
    if userdata_host.is_dir() {
        let flag_file = userdata_host.join(".disable_app_whitelist_clean");
        if !flag_file.exists() {
            if fs::write(&flag_file, b"").is_ok() {
                whitelist_flag_ensured = true;
            }
        } else {
            whitelist_flag_ensured = true;
        }
    }

    sync_fs();

    let msg = format!(
        "{}成功: {} ({}) v{} [槽位 {}]",
        if upgraded { "升级" } else { "安装" },
        preview.app_name,
        preview.appid,
        preview.version,
        slot_name
    );

    Ok((
        InstallResponse {
            ret: 0,
            code: 0,
            appid: preview.appid,
            name: preview.app_name,
            version: preview.version,
            install_path: install_target_runtime,
            package_dir: package_dir_runtime,
            slot: slot_name.to_string(),
            upgraded,
            arch_libs_selected,
            rpath_patched_count,
            whitelist_flag_ensured,
            message: msg,
        },
        0,
    ))
}

pub fn uninstall_package(
    layout: &PenLayout,
    appid: &str,
    purge_data: bool,
) -> Result<(UninstallResponse, i32), String> {
    if appid.is_empty()
        || appid.starts_with('.')
        || appid.contains('/')
        || appid.contains('\\')
        || appid.contains("..")
    {
        return Ok((
            UninstallResponse {
                ret: -1,
                code: EXIT_NOT_FOUND,
                appid: appid.to_string(),
                tombstoned: false,
                purged_data: false,
                message: format!("非法的 appID: {appid}"),
            },
            EXIT_NOT_FOUND,
        ));
    }

    if is_core_non_overwritable_system_app(appid, "") || layout.system_preset_ids.contains(appid) {
        return Ok((
            UninstallResponse {
                ret: -1,
                code: EXIT_SYSTEM_PROTECTED,
                appid: appid.to_string(),
                tombstoned: false,
                purged_data: false,
                message: format!("[PMS]remove package({appid}) failed, not allowed to remove system app."),
            },
            EXIT_SYSTEM_PROTECTED,
        ));
    }

    let reg_host = layout.writable_registry_host();
    let mut reg_val = load_registry_value(&reg_host)?;
    let arr = reg_val
        .get_mut("packages")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "packages.json 缺少 packages 数组".to_string())?;

    let pos = arr.iter().position(|it| json_str(it, "appid") == appid);
    let Some(idx) = pos else {
        return Ok((
            UninstallResponse {
                ret: -1,
                code: EXIT_NOT_FOUND,
                appid: appid.to_string(),
                tombstoned: false,
                purged_data: false,
                message: format!("package not installed: {appid}"),
            },
            EXIT_NOT_FOUND,
        ));
    };

    let entry = &arr[idx];
    let flag = entry.get("flag").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let category = {
        let c = json_str(entry, "category");
        if !c.is_empty() { c } else { json_str(entry, "Category") }
    };
    let support_uninstall_false = entry
        .get("props")
        .and_then(|p| p.get("supportUnInstall"))
        .and_then(|v| v.as_bool())
        == Some(false);

    if (flag & 0x1) != 0
        || is_core_non_overwritable_system_app(appid, &category)
        || is_stock_system_category(&category)
        || support_uninstall_false
    {
        return Ok((
            UninstallResponse {
                ret: -1,
                code: EXIT_SYSTEM_PROTECTED,
                appid: appid.to_string(),
                tombstoned: false,
                purged_data: false,
                message: format!("[PMS]remove package({appid}) failed, not allowed to remove system app."),
            },
            EXIT_SYSTEM_PROTECTED,
        ));
    }

    let install_path = json_str(entry, "installPath");
    let package_dir = json_str(entry, "packageDir");
    let tombstoned = (flag & 0x2) != 0 && (flag & 0x1) == 0;
    if tombstoned {
        arr[idx]["flag"] = json!(flag | 0x1000);
    } else {
        arr.remove(idx);
    }

    // Collect candidate package base dirs to clean safely (never touch /etc, /oem, /usr)
    let mut base_dirs: Vec<PathBuf> = Vec::new();
    for raw in [&package_dir, &install_path] {
        if raw.is_empty() {
            continue;
        }
        let mut clean = strip_trailing_slashes(raw);
        if clean.starts_with("/etc/") || clean.starts_with("/oem/") || clean.starts_with("/usr/") {
            continue;
        }
        if clean.ends_with("/a") || clean.ends_with("/b") {
            clean.truncate(clean.len() - 2);
        }
        let p = layout.to_host_path(&clean);
        if !base_dirs.contains(&p) {
            base_dirs.push(p);
        }
    }
    let default_base = layout.install_pkg_root_host().join(appid);
    if !base_dirs.contains(&default_base) {
        base_dirs.push(default_base);
    }

    for base in &base_dirs {
        if !base.exists() {
            continue;
        }
        if purge_data {
            let _ = fs::remove_dir_all(base);
        } else {
            // Remove code slots and flat files while keeping `data/`
            if let Ok(rd) = fs::read_dir(base) {
                for ent in rd.flatten() {
                    if ent.file_name() == "data" {
                        continue;
                    }
                    let p = ent.path();
                    if p.is_dir() {
                        let _ = fs::remove_dir_all(&p);
                    } else {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
    }

    if purge_data {
        let data_dir = layout.app_data_root_host().join(appid);
        if data_dir.exists() {
            let _ = fs::remove_dir_all(&data_dir);
        }
        let ud_data = layout.to_host_path(&format!("/userdisk/miniapp/data/mini_app/data/{appid}"));
        if ud_data.exists() {
            let _ = fs::remove_dir_all(&ud_data);
        }
    }

    backup_registry_once(&reg_host);
    let serialized = format!(
        "{}\n",
        serde_json::to_string_pretty(&reg_val).map_err(|e| format!("序列化 packages.json 失败: {e}"))?
    );
    write_file_atomic(&reg_host, serialized.as_bytes())?;
    sync_fs();

    Ok((
        UninstallResponse {
            ret: 0,
            code: 0,
            appid: appid.to_string(),
            tombstoned,
            purged_data: purge_data,
            message: format!(
                "已卸载 {appid}{}",
                if purge_data { "（并清除数据）" } else { "（保留数据）" }
            ),
        },
        0,
    ))
}

pub fn set_desktop_visibility(layout: &PenLayout, appid: &str, show: bool) -> Result<(), String> {
    if appid.is_empty() || is_system_shell_or_overlay_appid(appid) {
        return Err(format!("禁止修改核心系统应用 {appid} 的桌面显示状态"));
    }
    let reg_host = layout.writable_registry_host();
    let mut reg_val = load_registry_value(&reg_host)?;
    let arr = reg_val
        .get_mut("packages")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "packages.json 缺少 packages 数组".to_string())?;

    let pos = arr
        .iter()
        .position(|it| json_str(it, "appid") == appid)
        .ok_or_else(|| format!("未找到已安装应用: {appid}"))?;

    let flag = arr[pos].get("flag").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if (flag & 0x3) != 0 || layout.system_preset_ids.contains(appid) {
        return Err(format!("系统应用 {appid} 不支持修改原厂桌面显示开关"));
    }

    if !arr[pos].get("props").map(|v| v.is_object()).unwrap_or(false) {
        arr[pos]["props"] = json!({});
    }
    let props = arr[pos]["props"].as_object_mut().unwrap();
    if let Some(ad_obj) = props.get_mut("addDesktop").and_then(|v| v.as_object_mut()) {
        ad_obj.insert(layout.platform_id.clone(), json!(show));
    } else {
        props.insert("addDesktop".to_string(), json!(show));
    }

    backup_registry_once(&reg_host);
    let serialized = format!(
        "{}\n",
        serde_json::to_string_pretty(&reg_val).map_err(|e| format!("序列化 packages.json 失败: {e}"))?
    );
    write_file_atomic(&reg_host, serialized.as_bytes())?;
    sync_fs();
    Ok(())
}
