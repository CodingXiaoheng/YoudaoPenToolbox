use crate::usb::UsbDeviceInfo;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct UsbGadgetConfig {
    pub vid: String,
    pub pid: String,
    pub functions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub id: String,
    pub display_name: String,
    pub soc: String,
    pub extends: Option<String>,
    #[serde(default)]
    pub maskrom_pids: Vec<String>,
    #[serde(default)]
    pub chip_info_tokens: Vec<String>,
    #[serde(default)]
    pub board_compatibles: Vec<String>,
    pub usb471: Option<String>,
    pub usb472: Option<String>,
    pub rescue_itb: Option<String>,
    pub usb_gadget: Option<UsbGadgetConfig>,
    pub notes: Option<String>,
    #[serde(skip)]
    pub dir: PathBuf,
}

pub struct ProfileStore {
    pub root: PathBuf,
    pub profiles: Vec<Profile>,
}

impl ProfileStore {
    pub fn load(root: &Path) -> Result<Self, String> {
        let entries = fs::read_dir(root)
            .map_err(|e| format!("read profiles dir {}: {e}", root.display()))?;
        let mut raw_map: HashMap<String, Profile> = HashMap::new();
        for e in entries.flatten() {
            let pdir = e.path();
            if !pdir.is_dir() {
                continue;
            }
            let json_path = pdir.join("profile.json");
            if !json_path.exists() {
                continue;
            }
            let text = fs::read_to_string(&json_path)
                .map_err(|e| format!("read {}: {e}", json_path.display()))?;
            let mut prof: Profile = serde_json::from_str(&text)
                .map_err(|e| format!("parse {}: {e}", json_path.display()))?;
            prof.dir = pdir;
            raw_map.insert(prof.id.clone(), prof);
        }

        // Resolve single-level `extends` inheritance cleanly
        let snapshot = raw_map.clone();
        let mut profiles = Vec::new();
        for (_, mut prof) in raw_map {
            if let Some(base_id) = prof.extends.clone() {
                if let Some(base) = snapshot.get(&base_id) {
                    if prof.maskrom_pids.is_empty() {
                        prof.maskrom_pids = base.maskrom_pids.clone();
                    }
                    if prof.chip_info_tokens.is_empty() {
                        prof.chip_info_tokens = base.chip_info_tokens.clone();
                    }
                    if prof.usb471.is_none() {
                        prof.usb471 = base.usb471.clone();
                    }
                    if prof.usb472.is_none() {
                        prof.usb472 = base.usb472.clone();
                    }
                    if prof.rescue_itb.is_none() {
                        prof.rescue_itb = base.rescue_itb.clone();
                    }
                    if prof.usb_gadget.is_none() {
                        prof.usb_gadget = base.usb_gadget.clone();
                    }
                }
            }
            profiles.push(prof);
        }
        profiles.sort_by(|a, b| a.id.cmp(&b.id));
        if profiles.is_empty() {
            return Err(format!("No profiles found in {}", root.display()));
        }
        Ok(Self {
            root: root.to_path_buf(),
            profiles,
        })
    }

    pub fn get(&self, id: &str) -> Result<&Profile, String> {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("Profile '{id}' not found"))
    }

    pub fn fallback_default(&self) -> &Profile {
        self.profiles
            .iter()
            .find(|p| p.id == "generic-rk3566")
            .unwrap_or(&self.profiles[0])
    }

    pub fn match_device(&self, dev: &UsbDeviceInfo, chip_info: Option<&str>) -> Option<&Profile> {
        // 1. Prefer generic base profiles when auto-matching by USB PID / chip info
        if let Some(chip) = chip_info {
            let up = chip.to_uppercase();
            if let Some(p) = self.profiles.iter().find(|p| {
                p.extends.is_none()
                    && p.chip_info_tokens.iter().any(|t| up.contains(&t.to_uppercase()))
            }) {
                return Some(p);
            }
        }
        let pid_hex = format!("0x{:04x}", dev.pid);
        self.profiles.iter().find(|p| {
            p.extends.is_none()
                && p.maskrom_pids
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&pid_hex))
        })
    }

    pub fn resolve_asset(&self, prof: &Profile, rel: &str) -> Result<PathBuf, String> {
        let direct = prof.dir.join(rel);
        if direct.exists() {
            return Ok(direct);
        }
        if let Some(base_id) = &prof.extends {
            if let Ok(base) = self.get(base_id) {
                let bp = base.dir.join(rel);
                if bp.exists() {
                    return Ok(bp);
                }
            }
        }
        Err(format!(
            "Asset '{rel}' missing for profile '{}' (checked {})",
            prof.id,
            direct.display()
        ))
    }
}

pub fn default_profiles_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            let candidate = ancestor.join("profiles");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    PathBuf::from("profiles")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::DeviceMode;

    #[test]
    fn profile_auto_matches_rk3566_and_rk3562_and_inherits() {
        let pdir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../profiles");
        let store = ProfileStore::load(&pdir).unwrap();

        let dev_3566 = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x350a,
            bcd_usb: 0x0200,
            mode: DeviceMode::Maskrom,
            product: None,
            serial: None,
            bus_num: 1,
            dev_addr: 2,
            sysfs_path: String::new(),
            interfaces: vec![],
        };
        assert_eq!(store.match_device(&dev_3566, None).unwrap().id, "generic-rk3566");

        let dev_3562 = UsbDeviceInfo {
            pid: 0x350d,
            ..dev_3566.clone()
        };
        assert_eq!(store.match_device(&dev_3562, None).unwrap().id, "generic-rk3562");

        let dev_fb = UsbDeviceInfo {
            pid: 0x0006,
            mode: DeviceMode::Fastboot,
            ..dev_3566.clone()
        };
        assert_eq!(
            store.match_device(&dev_fb, Some("evb_rk3562")).unwrap().id,
            "generic-rk3562"
        );

        let p5 = store.get("youdao-p5-almond-v2").unwrap();
        assert_eq!(p5.usb471.as_deref(), Some("usb471.bin"));

        if store.get("generic-rv1106").is_ok() {
            let dev_1106 = UsbDeviceInfo {
                pid: 0x110c,
                ..dev_3566.clone()
            };
            assert_eq!(store.match_device(&dev_1106, None).unwrap().id, "generic-rv1106");
            assert_eq!(
                store.match_device(&dev_fb, Some("evb_rv1106")).unwrap().id,
                "generic-rv1106"
            );
        }

        if let Ok(x7p) = store.get("youdao-x7pro-popcorn") {
            assert_eq!(x7p.rescue_itb.as_deref(), Some("rescue.itb"));
        }
        if let Ok(p6) = store.get("youdao-p6-olive") {
            assert_eq!(p6.usb472.as_deref(), Some("usb472.bin"));
        }
        for optional_id in ["youdao-x3s-cherry", "youdao-x7-orange", "youdao-x6pro-melon-pro"] {
            if store.profiles.iter().any(|p| p.id == optional_id) {
                assert!(store.get(optional_id).is_ok());
            }
        }
    }

    #[test]
    fn profile_inheritance_and_rv1106_fastboot_match_synthetic() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!(
            "rk_rescue_profile_test_{}_{nanos}",
            std::process::id()
        ));
        let rv_dir = tmp.join("generic-rv1106");
        let board_dir = tmp.join("custom-rv1106-board");
        std::fs::create_dir_all(&rv_dir).unwrap();
        std::fs::create_dir_all(&board_dir).unwrap();

        std::fs::write(rv_dir.join("usb471.bin"), b"471").unwrap();
        std::fs::write(rv_dir.join("usb472.bin"), b"472").unwrap();
        std::fs::write(rv_dir.join("rescue.itb"), b"itb").unwrap();
        std::fs::write(
            rv_dir.join("profile.json"),
            r#"{
  "id": "generic-rv1106",
  "display_name": "Generic RV1106",
  "soc": "rv1106",
  "maskrom_pids": ["0x110c"],
  "chip_info_tokens": ["1106", "rv1106"],
  "usb471": "usb471.bin",
  "usb472": "usb472.bin",
  "rescue_itb": "rescue.itb"
}"#,
        )
        .unwrap();
        std::fs::write(
            board_dir.join("profile.json"),
            r#"{
  "id": "custom-rv1106-board",
  "display_name": "Custom RV1106 Board",
  "soc": "rv1106",
  "extends": "generic-rv1106",
  "match_board_patterns": ["custom-rv1106"]
}"#,
        )
        .unwrap();

        let store = ProfileStore::load(&tmp).unwrap();
        let dev_1106 = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x110c,
            bcd_usb: 0x0200,
            mode: DeviceMode::Maskrom,
            product: None,
            serial: None,
            bus_num: 1,
            dev_addr: 2,
            sysfs_path: String::new(),
            interfaces: vec![],
        };
        assert_eq!(store.match_device(&dev_1106, None).unwrap().id, "generic-rv1106");

        let dev_fb = UsbDeviceInfo {
            pid: 0x0006,
            mode: DeviceMode::Fastboot,
            ..dev_1106
        };
        assert_eq!(
            store.match_device(&dev_fb, Some("evb_rv1106")).unwrap().id,
            "generic-rv1106"
        );
        let child = store.get("custom-rv1106-board").unwrap();
        assert_eq!(child.usb471.as_deref(), Some("usb471.bin"));
        assert_eq!(child.usb472.as_deref(), Some("usb472.bin"));
        assert_eq!(child.rescue_itb.as_deref(), Some("rescue.itb"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
