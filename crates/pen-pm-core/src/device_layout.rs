use crate::blacklist::is_stock_system_category;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PresetMetadata {
    pub appid: String,
    pub name: String,
    pub category: String,
    pub system_app: bool,
    pub important: bool,
    pub add_desktop: Option<bool>,
    pub invisible: bool,
}

#[derive(Debug, Clone)]
pub struct PenLayout {
    /// Filesystem root prefix (`/mnt/rescue_root` in rescue mode, `/` on live system, or test tempdir).
    pub host_root: PathBuf,
    pub is_rescue_root: bool,
    pub device_model: String,
    pub platform_id: String,
    pub arch: String,
    pub plat_stems: Vec<String>,
    pub is_two_tier: bool,
    /// Runtime path (without host_root prefix) to writable packages.json
    pub writable_registry_runtime: String,
    /// Runtime path (without trailing slash) to writable package installation root
    pub install_pkg_root_runtime: String,
    /// Runtime path (without trailing slash) to app data root
    pub app_data_root_runtime: String,
    /// Runtime path to extra package search roots
    pub package_search_roots_runtime: Vec<String>,
    /// System preset app IDs discovered from local_packages*.json and presetpkgs/*.amr
    pub system_preset_ids: HashSet<String>,
    /// Metadata from local_packages*.json indexed by appid
    pub preset_meta: HashMap<String, PresetMetadata>,
}

#[derive(Debug, Deserialize, Default)]
struct RescueDeviceJson {
    #[serde(default)]
    soc_compatible: String,
    #[serde(default)]
    detected_board_model: Option<String>,
    #[serde(default)]
    detected_board_compatible: Vec<String>,
    #[serde(default)]
    active_slot: Option<String>,
}

impl PenLayout {
    pub fn detect(explicit_root: Option<&Path>) -> Result<Self, String> {
        let (host_root, is_rescue_root) = match explicit_root {
            Some(p) => (p.to_path_buf(), p != Path::new("/")),
            None => {
                let rr = Path::new("/mnt/rescue_root");
                if is_non_empty_dir(&rr.join("userdisk"))
                    || is_non_empty_dir(&rr.join("userdata"))
                    || rr.join("userdisk/miniapp").is_dir()
                    || rr.join("userdata/miniapp").is_dir()
                {
                    (rr.to_path_buf(), true)
                } else {
                    (PathBuf::from("/"), false)
                }
            }
        };

        let rescue_json = read_rescue_device_json(&host_root, is_rescue_root);
        let (platform_id, plat_stems, device_model) =
            detect_platform_identity(&host_root, is_rescue_root, &rescue_json);

        let arch = "arm64".to_string();

        // Detect single-tier (P5/X3S) vs two-tier (RK3562 X7/X7P/X6P-RK3562/P6)
        let ud_pkg_json = host_path(&host_root, "/userdata/miniapp/data/mini_app/pkg/packages.json");
        let sec_pkg_root = host_path(&host_root, "/userdisk/secondary/miniapp/data/mini_app/pkg");
        let ud_dir = host_path(&host_root, "/userdata");
        let is_two_tier = ud_pkg_json.is_file() || sec_pkg_root.is_dir();

        let (writable_registry_runtime, install_pkg_root_runtime, app_data_root_runtime, search_roots) =
            if is_two_tier {
                let reg = if ud_pkg_json.is_file() || ud_dir.is_dir() {
                    "/userdata/miniapp/data/mini_app/pkg/packages.json".to_string()
                } else {
                    "/userdisk/secondary/miniapp/data/mini_app/pkg/packages.json".to_string()
                };
                let pkg_root = if sec_pkg_root.is_dir()
                    || host_path(&host_root, "/userdisk/secondary").is_dir()
                {
                    "/userdisk/secondary/miniapp/data/mini_app/pkg".to_string()
                } else {
                    "/userdata/miniapp/data/mini_app/pkg".to_string()
                };
                let data_root = "/userdata/miniapp/data/mini_app/data".to_string();
                let roots = vec![
                    "/userdisk/secondary/miniapp/data/mini_app/pkg".to_string(),
                    "/userdata/miniapp/data/mini_app/pkg".to_string(),
                    "/userdisk/miniapp/data/mini_app/pkg".to_string(),
                ];
                (reg, pkg_root, data_root, roots)
            } else {
                (
                    "/userdisk/miniapp/data/mini_app/pkg/packages.json".to_string(),
                    "/userdisk/miniapp/data/mini_app/pkg".to_string(),
                    "/userdisk/miniapp/data/mini_app/data".to_string(),
                    vec![
                        "/userdisk/miniapp/data/mini_app/pkg".to_string(),
                        "/userdata/miniapp/data/mini_app/pkg".to_string(),
                    ],
                )
            };

        let (system_preset_ids, preset_meta) =
            scan_system_presets(&host_root, is_rescue_root, rescue_json.active_slot.as_deref());

        Ok(Self {
            host_root,
            is_rescue_root,
            device_model,
            platform_id,
            arch,
            plat_stems,
            is_two_tier,
            writable_registry_runtime,
            install_pkg_root_runtime,
            app_data_root_runtime,
            package_search_roots_runtime: search_roots,
            system_preset_ids,
            preset_meta,
        })
    }

    pub fn to_host_path(&self, runtime_path: &str) -> PathBuf {
        host_path(&self.host_root, runtime_path)
    }

    pub fn writable_registry_host(&self) -> PathBuf {
        self.to_host_path(&self.writable_registry_runtime)
    }

    pub fn install_pkg_root_host(&self) -> PathBuf {
        self.to_host_path(&self.install_pkg_root_runtime)
    }

    pub fn app_data_root_host(&self) -> PathBuf {
        self.to_host_path(&self.app_data_root_runtime)
    }

    /// Strips the host_root prefix if present and returns a normalized runtime path.
    pub fn to_runtime_path(&self, path: &Path) -> String {
        if self.host_root != Path::new("/") {
            if let Ok(rel) = path.strip_prefix(&self.host_root) {
                let norm = rel.to_string_lossy().replace('\\', "/");
                return format!("/{}", norm.trim_start_matches('/'));
            }
        }
        path.to_string_lossy().replace('\\', "/")
    }
}

fn host_path(host_root: &Path, runtime_path: &str) -> PathBuf {
    if host_root == Path::new("/") {
        PathBuf::from(runtime_path)
    } else {
        host_root.join(runtime_path.trim_start_matches('/'))
    }
}

fn is_non_empty_dir(path: &Path) -> bool {
    path.is_dir()
        && fs::read_dir(path)
            .map(|mut it| it.next().is_some())
            .unwrap_or(false)
}

fn read_rescue_device_json(host_root: &Path, is_rescue_root: bool) -> RescueDeviceJson {
    let mut cands = Vec::new();
    if is_rescue_root {
        cands.push(host_root.join("run/rescue_device.json"));
        cands.push(PathBuf::from("/run/rescue_device.json"));
    } else {
        cands.push(host_root.join("run/rescue_device.json"));
    }
    for p in cands {
        if let Ok(txt) = fs::read_to_string(&p) {
            if let Ok(parsed) = serde_json::from_str::<RescueDeviceJson>(&txt) {
                return parsed;
            }
        }
    }
    RescueDeviceJson::default()
}

fn system_root_candidates(
    host_root: &Path,
    is_rescue_root: bool,
    active_slot: Option<&str>,
) -> Vec<PathBuf> {
    if !is_rescue_root {
        return vec![host_root.to_path_buf()];
    }
    let mut roots = Vec::new();
    let ordered: [&str; 2] = if active_slot == Some("a") {
        ["system_a", "system_b"]
    } else {
        ["system_b", "system_a"]
    };
    for name in ordered {
        let p = host_root.join(name);
        if p.is_dir() {
            roots.push(p);
        }
    }
    for name in ["rootfs_b", "rootfs_a", "system", "oem"] {
        let p = host_root.join(name);
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    }
    // Also support flat fake roots in unit tests (e.g. <tmp>/etc/miniapp/...)
    if host_root.join("etc/miniapp").is_dir() && !roots.contains(&host_root.to_path_buf()) {
        roots.push(host_root.to_path_buf());
    }
    roots
}

fn map_platform_token(raw: &str) -> Option<(String, Vec<String>, String)> {
    let low = raw.to_ascii_lowercase();
    if low.contains("almond") {
        Some((
            "almond_platform".to_string(),
            vec!["almond".to_string()],
            "有道词典笔 P5".to_string(),
        ))
    } else if low.contains("x3s") || low.contains("cherry3566") || low.contains("cherry") {
        Some((
            "x3s_platform".to_string(),
            vec![
                "x3s".to_string(),
                "cherry3566".to_string(),
                "cherry".to_string(),
            ],
            "有道词典笔 X3S".to_string(),
        ))
    } else if low.contains("y02-1") || low.contains("y02_1") {
        Some((
            "y02_1_platform".to_string(),
            vec!["y02_1".to_string(), "popcorn".to_string(), "y02".to_string()],
            "有道词典笔 X7 Pro 长续航版".to_string(),
        ))
    } else if low.contains("popcorn") || low.contains("y02") {
        Some((
            "popcorn_platform".to_string(),
            vec!["popcorn".to_string(), "y02".to_string()],
            "有道词典笔 X7 Pro".to_string(),
        ))
    } else if low.contains("orange") {
        Some((
            "orange_platform".to_string(),
            vec!["orange".to_string(), "popcorn".to_string()],
            "有道词典笔 X7".to_string(),
        ))
    } else if low.contains("melon-pro")
        || low.contains("melon_pro")
        || low.contains("rk3562-melon")
        || (low.contains("rk3562") && low.contains("melon"))
    {
        Some((
            "melon_pro_platform".to_string(),
            vec!["melon_pro".to_string(), "melon".to_string()],
            "有道词典笔 X6 Pro (RK3562)".to_string(),
        ))
    } else if low.contains("olive") || low.contains("p6_platform") || low == "p6" {
        Some((
            "olive_platform".to_string(),
            vec!["olive".to_string(), "p6".to_string()],
            "有道词典笔 P6".to_string(),
        ))
    } else {
        None
    }
}

fn detect_platform_identity(
    host_root: &Path,
    is_rescue_root: bool,
    rescue: &RescueDeviceJson,
) -> (String, Vec<String>, String) {
    // 1. Check board compatibles / model from /run/rescue_device.json
    for compat in &rescue.detected_board_compatible {
        if let Some(m) = map_platform_token(compat) {
            return m;
        }
    }
    if let Some(model) = &rescue.detected_board_model {
        if let Some(m) = map_platform_token(model) {
            return m;
        }
    }

    // 2. Probe mounted system / oem miniapp configs and board marker files
    let sys_roots = system_root_candidates(host_root, is_rescue_root, rescue.active_slot.as_deref());
    for sr in &sys_roots {
        for rel in [
            "etc/miniapp/resources/local_deviceinfo.json",
            "etc/miniapp/resources/env.json",
            "etc/miniapp/resources/cfg.json",
            "etc/os-release",
            "secondary/etc/miniapp/resources/local_deviceinfo.json",
            "secondary/etc/miniapp/resources/cfg.json",
            "oem/secondary/etc/miniapp/resources/local_deviceinfo.json",
            "oem/secondary/etc/miniapp/resources/cfg.json",
        ] {
            let p = sr.join(rel);
            if let Ok(txt) = fs::read_to_string(&p) {
                if let Some(m) = map_platform_token(&txt) {
                    return m;
                }
            }
        }
        if sr.join("etc/asound.conf.VMelonPro").is_file()
            || sr.join("etc/asound.state.melonpro").is_file()
        {
            return (
                "melon_pro_platform".to_string(),
                vec!["melon_pro".to_string(), "melon".to_string()],
                "有道词典笔 X6 Pro (RK3562)".to_string(),
            );
        }
        if sr.join("etc/asound.conf.VOlive").is_file()
            || sr.join("etc/asound.state.olive").is_file()
        {
            return (
                "olive_platform".to_string(),
                vec!["olive".to_string(), "p6".to_string()],
                "有道词典笔 P6".to_string(),
            );
        }
        if sr.join("etc/asound.conf.VAlmond").is_file()
            || sr.join("etc/asound.state.almond").is_file()
        {
            return (
                "almond_platform".to_string(),
                vec!["almond".to_string()],
                "有道词典笔 P5".to_string(),
            );
        }
        if sr.join("etc/asound.conf.VCherry_3566").is_file() {
            return (
                "x3s_platform".to_string(),
                vec![
                    "x3s".to_string(),
                    "cherry3566".to_string(),
                    "cherry".to_string(),
                ],
                "有道词典笔 X3S".to_string(),
            );
        }
    }

    // 3. Fallback by SoC
    if rescue.soc_compatible.to_ascii_lowercase().contains("rk3562") {
        (
            "popcorn_platform".to_string(),
            vec!["popcorn".to_string(), "y02".to_string()],
            "有道词典笔 (RK3562)".to_string(),
        )
    } else {
        (
            "almond_platform".to_string(),
            vec!["almond".to_string()],
            "有道词典笔 P5".to_string(),
        )
    }
}

fn scan_system_presets(
    host_root: &Path,
    is_rescue_root: bool,
    active_slot: Option<&str>,
) -> (HashSet<String>, HashMap<String, PresetMetadata>) {
    let mut preset_ids = HashSet::new();
    let mut explicit_non_sys = HashSet::new();
    let mut meta_map: HashMap<String, PresetMetadata> = HashMap::new();

    let sys_roots = system_root_candidates(host_root, is_rescue_root, active_slot);
    let mut json_rels = vec![
        "etc/miniapp/resources/local_packages.json",
        "etc/miniapp/resources/local_packages_thirdparty.json",
        "etc/miniapp/resources/local_packages_secondary.json",
        "oem/secondary/etc/miniapp/resources/local_packages.json",
        "oem/YoudaoDictPen/output/resources/local_packages.json",
        "secondary/etc/miniapp/resources/local_packages.json",
        "YoudaoDictPen/output/resources/local_packages.json",
    ];
    json_rels.dedup();

    for sr in &sys_roots {
        for rel in &json_rels {
            let p = sr.join(rel);
            let Ok(txt) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(root) = serde_json::from_str::<Value>(&txt) else {
                continue;
            };
            let arr = root
                .get("PackageList")
                .or_else(|| root.get("packages"))
                .and_then(|v| v.as_array());
            let Some(arr) = arr else { continue };
            for item in arr {
                let id = item
                    .get("id")
                    .or_else(|| item.get("appid"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    continue;
                }
                let name = item
                    .get("Name")
                    .or_else(|| item.get("name"))
                    .or_else(|| item.get("appName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(&id)
                    .to_string();
                let category = item
                    .get("Category")
                    .or_else(|| item.get("category"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let sys_app = item
                    .get("SystemApp")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let important = item
                    .get("Important")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let add_desktop = item.get("AddDesktop").and_then(|v| v.as_bool());
                let invisible = item
                    .get("Invisible")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                if sys_app || is_stock_system_category(&category) {
                    preset_ids.insert(id.clone());
                } else {
                    explicit_non_sys.insert(id.clone());
                }

                meta_map.entry(id.clone()).or_insert(PresetMetadata {
                    appid: id,
                    name,
                    category,
                    system_app: sys_app,
                    important,
                    add_desktop,
                    invisible,
                });
            }
        }

        for pdir_rel in [
            "etc/miniapp/resources/presetpkgs",
            "oem/secondary/etc/miniapp/resources/presetpkgs",
            "oem/YoudaoDictPen/output/resources/presetpkgs",
            "secondary/etc/miniapp/resources/presetpkgs",
            "YoudaoDictPen/output/resources/presetpkgs",
        ] {
            let pdir = sr.join(pdir_rel);
            let Ok(rd) = fs::read_dir(&pdir) else {
                continue;
            };
            for ent in rd.flatten() {
                let fname = ent.file_name().to_string_lossy().to_string();
                if let Some(stem) = fname.strip_suffix(".amr") {
                    if !stem.is_empty()
                        && stem.bytes().all(|b| b.is_ascii_digit())
                        && !explicit_non_sys.contains(stem)
                    {
                        preset_ids.insert(stem.to_string());
                    }
                }
            }
        }
    }

    (preset_ids, meta_map)
}
