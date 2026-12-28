use crate::amr::inspect_amr_file;
use crate::blacklist::check_install_blacklist;
use crate::device_layout::PenLayout;
use crate::elf_rpath::patch_elf64_le_rpath;
use crate::pm::{
    install_amr, list_installed_packages, set_desktop_visibility, uninstall_package,
    EXIT_BLACKLISTED, EXIT_SYSTEM_PROTECTED,
};
use md5::{Digest, Md5};
use serde_json::json;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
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

fn md5_hex(bytes: &[u8]) -> String {
    let mut h = Md5::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn build_amr(out_path: &Path, manifest: serde_json::Value, files: &[(&str, &[u8])]) {
    let f = File::create(out_path).unwrap();
    let mut zip = ZipWriter::new(f);
    let opts = SimpleFileOptions::default();
    zip.start_file("manifest.json", opts).unwrap();
    zip.write_all(serde_json::to_string_pretty(&manifest).unwrap().as_bytes())
        .unwrap();
    for (name, content) in files {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

fn make_fake_p5_root(root: &Path) {
    fs::create_dir_all(root.join("system_b/etc/miniapp/resources/presetpkgs")).unwrap();
    fs::create_dir_all(root.join("userdata")).unwrap();
    fs::create_dir_all(root.join("userdisk/miniapp/data/mini_app/pkg")).unwrap();
    fs::create_dir_all(root.join("userdisk/miniapp/data/mini_app/data")).unwrap();
    fs::write(
        root.join("system_b/etc/miniapp/resources/local_deviceinfo.json"),
        r#"{"platform":"almond_platform"}"#,
    )
    .unwrap();
    fs::write(
        root.join("system_b/etc/miniapp/resources/local_packages.json"),
        r#"{
            "PackageList": [
                {"id":"8080222437664451","Name":"桌面","Category":"HOME","SystemApp":true,"Important":true}
            ]
        }"#,
    )
    .unwrap();
    fs::write(
        root.join("userdisk/miniapp/data/mini_app/pkg/packages.json"),
        r#"{
            "packages": [
                {
                    "appid": "8080222437664451",
                    "b": true,
                    "category": "HOME",
                    "flag": 3,
                    "icon": "app_icon.png",
                    "installPath": "/userdisk/miniapp/data/mini_app/pkg/8080222437664451/b/",
                    "packageDir": "/userdisk/miniapp/data/mini_app/pkg/8080222437664451/",
                    "name": "桌面",
                    "props": {"supportUnInstall": false},
                    "version": "1.5.2"
                },
                {
                    "appid": "8001782559140681",
                    "b": false,
                    "category": "",
                    "flag": 16384,
                    "icon": "icon.png",
                    "installPath": "/userdisk/miniapp/data/mini_app/pkg/8001782559140681/a/",
                    "packageDir": "/userdisk/miniapp/data/mini_app/pkg/8001782559140681/",
                    "name": "学习计划",
                    "props": {"supportUnInstall": true, "addDesktop": {"almond_platform": true}},
                    "version": "1.2.4"
                }
            ]
        }"#,
    )
    .unwrap();
}

#[test]
fn blacklist_blocks_study_plan_install_but_allows_uninstall() {
    let tmp = TempDir::new("pm_bl");
    make_fake_p5_root(tmp.path());
    let layout = PenLayout::detect(Some(tmp.path())).unwrap();
    assert!(!layout.is_two_tier);
    assert_eq!(layout.platform_id, "almond_platform");

    assert!(check_install_blacklist("8001782559140681", "学习计划").is_some());
    assert!(check_install_blacklist("8001687764241400", "証呔APP").is_none());

    let amr = tmp.path().join("study.amr");
    build_amr(
        &amr,
        json!({"appid": "8001782559140681", "appName": "学习计划", "version": "1.2.5"}),
        &[("app.js", b"console.log('hi')")],
    );

    let prev = inspect_amr_file(&amr).unwrap();
    assert!(prev.blacklisted);
    let (resp, code) = install_amr(&layout, &amr, false).unwrap();
    assert_eq!(code, EXIT_BLACKLISTED);
    assert_eq!(resp.ret, -1);

    // Existing blacklisted paid app can still be uninstalled
    let (u_resp, u_code) = uninstall_package(&layout, "8001782559140681", false).unwrap();
    assert_eq!(u_code, 0);
    assert_eq!(u_resp.ret, 0);
}

#[test]
fn single_tier_install_cert_archlibs_upgrade_slot_and_uninstall() {
    let tmp = TempDir::new("pm_p5");
    make_fake_p5_root(tmp.path());
    let layout = PenLayout::detect(Some(tmp.path())).unwrap();

    let app_js = b"console.log('v1');";
    let mut fake_so = vec![0u8; 64];
    fake_so[0..4].copy_from_slice(b"\x7fELF");
    fake_so[4] = 2; // 64-bit
    fake_so[5] = 1; // LE
    fake_so[18..20].copy_from_slice(&183u16.to_le_bytes()); // AArch64

    let amr1 = tmp.path().join("demo_v1.amr");
    build_amr(
        &amr1,
        json!({
            "appid": "org.openpen.demo.test",
            "appName": "Demo测试",
            "version": "1.0.0",
            "icon": "icon.png",
            "cert": {
                "app.js": { "size": app_js.len(), "md5": md5_hex(app_js) }
            }
        }),
        &[
            ("app.js", app_js),
            ("icon.png", b"\x89PNG\r\n\x1a\n1234"),
            ("libs/arm64-almond/libjsapi_demo.so", &fake_so),
            ("libs/arm-coco/libjsapi_demo.so", &fake_so),
        ],
    );

    let prev = inspect_amr_file(&amr1).unwrap();
    assert_eq!(prev.detected_abis, vec!["arm64"]);
    assert!(prev.icon_base64.is_some());
    assert!(!prev.blacklisted);

    let (r1, code1) = install_amr(&layout, &amr1, false).unwrap();
    assert_eq!(code1, 0);
    assert_eq!(r1.slot, "a");
    assert_eq!(
        r1.install_path,
        "/userdisk/miniapp/data/mini_app/pkg/org.openpen.demo.test/a/"
    );
    assert_eq!(r1.arch_libs_selected.as_deref(), Some("arm64-almond"));
    assert!(r1.whitelist_flag_ensured);
    assert!(tmp
        .path()
        .join("userdata/.disable_app_whitelist_clean")
        .is_file());
    assert!(tmp
        .path()
        .join("userdisk/miniapp/data/mini_app/pkg/org.openpen.demo.test/a/libs/libjsapi_demo.so")
        .is_file());

    // Write user data and verify upgrade flips a -> b while preserving data/
    let user_kv = tmp
        .path()
        .join("userdisk/miniapp/data/mini_app/pkg/org.openpen.demo.test/data/kv.json");
    fs::write(&user_kv, r#"{"k":"v"}"#).unwrap();

    let amr2 = tmp.path().join("demo_v2.amr");
    build_amr(
        &amr2,
        json!({
            "appid": "org.openpen.demo.test",
            "appName": "Demo测试",
            "version": "2.0.0"
        }),
        &[("app.js", b"console.log('v2');")],
    );
    let (r2, code2) = install_amr(&layout, &amr2, false).unwrap();
    assert_eq!(code2, 0);
    assert!(r2.upgraded);
    assert_eq!(r2.slot, "b");
    assert!(user_kv.is_file());

    // Toggle desktop visibility
    set_desktop_visibility(&layout, "org.openpen.demo.test", false).unwrap();
    let list = list_installed_packages(&layout, false, false).unwrap();
    let ent = list.apps.iter().find(|a| a.appid == "org.openpen.demo.test").unwrap();
    assert!(!ent.show_on_desktop);
    assert_eq!(ent.active_slot, "b");

    // System HOME cannot be uninstalled
    let (_, sys_code) = uninstall_package(&layout, "8080222437664451", false).unwrap();
    assert_eq!(sys_code, EXIT_SYSTEM_PROTECTED);

    // Uninstall keeping data
    let (u1, uc1) = uninstall_package(&layout, "org.openpen.demo.test", false).unwrap();
    assert_eq!(uc1, 0);
    assert!(!u1.purged_data);
    assert!(user_kv.is_file());
    assert!(!tmp
        .path()
        .join("userdisk/miniapp/data/mini_app/pkg/org.openpen.demo.test/b")
        .exists());

    // Reinstall & uninstall with purge_data
    install_amr(&layout, &amr2, false).unwrap();
    let (_, uc2) = uninstall_package(&layout, "org.openpen.demo.test", true).unwrap();
    assert_eq!(uc2, 0);
    assert!(!tmp
        .path()
        .join("userdisk/miniapp/data/mini_app/pkg/org.openpen.demo.test")
        .exists());
}

#[test]
fn two_tier_rk3562_layout_strips_rescue_prefix() {
    let tmp = TempDir::new("pm_rk3562");
    fs::create_dir_all(tmp.path().join("system_b/etc/miniapp/resources")).unwrap();
    fs::create_dir_all(tmp.path().join("userdata/miniapp/data/mini_app/pkg")).unwrap();
    fs::create_dir_all(tmp.path().join("userdata/miniapp/data/mini_app/data")).unwrap();
    fs::create_dir_all(tmp.path().join("userdisk/secondary/miniapp/data/mini_app/pkg")).unwrap();
    fs::write(
        tmp.path().join("system_b/etc/miniapp/resources/local_deviceinfo.json"),
        r#"{"platform":"y02_1_platform"}"#,
    )
    .unwrap();
    fs::write(
        tmp.path().join("userdata/miniapp/data/mini_app/pkg/packages.json"),
        r#"{"packages":[]}"#,
    )
    .unwrap();

    let layout = PenLayout::detect(Some(tmp.path())).unwrap();
    assert!(layout.is_two_tier);
    assert_eq!(layout.platform_id, "y02_1_platform");
    assert_eq!(
        layout.writable_registry_runtime,
        "/userdata/miniapp/data/mini_app/pkg/packages.json"
    );
    assert_eq!(
        layout.install_pkg_root_runtime,
        "/userdisk/secondary/miniapp/data/mini_app/pkg"
    );

    let amr = tmp.path().join("app.amr");
    build_amr(
        &amr,
        json!({"appid": "org.openpen.two_tier", "appName": "双层测试", "version": "1.0.0"}),
        &[("app.js", b"1")],
    );
    let (res, code) = install_amr(&layout, &amr, false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        res.install_path,
        "/userdisk/secondary/miniapp/data/mini_app/pkg/org.openpen.two_tier/a/"
    );
    let reg_txt = fs::read_to_string(layout.writable_registry_host()).unwrap();
    assert!(!reg_txt.contains(tmp.path().to_str().unwrap()));
    assert!(reg_txt.contains("/userdisk/secondary/miniapp/data/mini_app/pkg/org.openpen.two_tier/a/"));
}

#[test]
fn elf_rpath_patcher_injects_runpath_with_note_reuse() {
    // Craft a minimal valid ELF64 LE shared object with PT_LOAD, PT_DYNAMIC, and PT_NOTE
    let mut elf = vec![0u8; 0x300];
    // e_ident
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    elf[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum

    // phdr 0: PT_LOAD covering [0, 0x300)
    let p0 = 64;
    elf[p0..p0 + 4].copy_from_slice(&1u32.to_le_bytes());
    elf[p0 + 4..p0 + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R|PF_X
    elf[p0 + 8..p0 + 16].copy_from_slice(&0u64.to_le_bytes());
    elf[p0 + 16..p0 + 24].copy_from_slice(&0u64.to_le_bytes());
    elf[p0 + 24..p0 + 32].copy_from_slice(&0u64.to_le_bytes());
    elf[p0 + 32..p0 + 40].copy_from_slice(&0x300u64.to_le_bytes());
    elf[p0 + 40..p0 + 48].copy_from_slice(&0x300u64.to_le_bytes());
    elf[p0 + 48..p0 + 56].copy_from_slice(&0x10000u64.to_le_bytes());

    // dynstr at 0x200: "\0libdep.so\0"
    let dynstr = b"\0libdep.so\0";
    elf[0x200..0x200 + dynstr.len()].copy_from_slice(dynstr);

    // dynamic at 0x100: DT_NEEDED(1), DT_STRTAB(0x200), DT_STRSZ(dynstr.len()), DT_NULL
    let dyn_entries: [(i64, u64); 4] = [
        (1, 1),
        (5, 0x200),
        (10, dynstr.len() as u64),
        (0, 0),
    ];
    for (i, (t, v)) in dyn_entries.iter().enumerate() {
        let off = 0x100 + i * 16;
        elf[off..off + 8].copy_from_slice(&t.to_le_bytes());
        elf[off + 8..off + 16].copy_from_slice(&v.to_le_bytes());
    }

    // phdr 1: PT_DYNAMIC
    let p1 = 64 + 56;
    elf[p1..p1 + 4].copy_from_slice(&2u32.to_le_bytes());
    elf[p1 + 4..p1 + 8].copy_from_slice(&6u32.to_le_bytes());
    elf[p1 + 8..p1 + 16].copy_from_slice(&0x100u64.to_le_bytes());
    elf[p1 + 16..p1 + 24].copy_from_slice(&0x100u64.to_le_bytes());
    elf[p1 + 24..p1 + 32].copy_from_slice(&0x100u64.to_le_bytes());
    elf[p1 + 32..p1 + 40].copy_from_slice(&(dyn_entries.len() as u64 * 16).to_le_bytes());
    elf[p1 + 40..p1 + 48].copy_from_slice(&(dyn_entries.len() as u64 * 16).to_le_bytes());
    elf[p1 + 48..p1 + 56].copy_from_slice(&8u64.to_le_bytes());

    // phdr 2: PT_NOTE
    let p2 = 64 + 112;
    elf[p2..p2 + 4].copy_from_slice(&4u32.to_le_bytes());

    let mut siblings = HashSet::new();
    siblings.insert("libjsapi_a.so".to_string());
    siblings.insert("libdep.so".to_string());
    let runpath = "/userdisk/miniapp/data/mini_app/pkg/test/a/libs/";

    let patched = patch_elf64_le_rpath(elf, "libjsapi_a.so", &siblings, runpath)
        .unwrap()
        .expect("should patch");

    let tmp = TempDir::new("pm_elf");
    let so_path = tmp.path().join("libjsapi_a.so");
    fs::write(&so_path, &patched).unwrap();

    if let Ok(out) = Command::new("readelf").args(["-d", so_path.to_str().unwrap()]).output() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(runpath),
            "readelf -d missing runpath {runpath}, got:\n{stdout}"
        );
    } else {
        // Fallback byte check if readelf not present
        assert!(patched.windows(runpath.len()).any(|w| w == runpath.as_bytes()));
    }
}

#[test]
fn detects_live_x6p_melon_v10_single_tier_layout_and_fallbacks() {
    let tmp = TempDir::new("pm_x6p_v10");
    fs::create_dir_all(tmp.path().join("run")).unwrap();
    fs::create_dir_all(tmp.path().join("system_b/etc")).unwrap();
    fs::create_dir_all(tmp.path().join("userdata/cfg")).unwrap();
    fs::create_dir_all(tmp.path().join("userdisk/miniapp/data/mini_app/pkg")).unwrap();
    fs::write(
        tmp.path().join("userdisk/miniapp/data/mini_app/pkg/packages.json"),
        r#"{"packages":[{"appid":"8001680085293935","name":"桌面模式","version":"2.3.5","flag":0,"b":false,"installPath":"/userdisk/miniapp/data/mini_app/pkg/8001680085293935/a/","props":{"addDesktop":{"almond_platform":false,"melon_platform":true}}}]}"#,
    )
    .unwrap();
    fs::write(
        tmp.path().join("run/rescue_device.json"),
        r#"{
            "soc_compatible": "rk3562",
            "detected_board_model": "Rockchip RK3562 MELON LP4 V10 Board",
            "detected_board_compatible": ["rockchip,rk3562-melon-v10", "rockchip,rk3562"]
        }"#,
    )
    .unwrap();
    let layout = PenLayout::detect(Some(tmp.path())).unwrap();
    assert_eq!(layout.platform_id, "melon_pro_platform");
    assert!(!layout.is_two_tier);
    assert_eq!(
        layout.writable_registry_runtime,
        "/userdisk/miniapp/data/mini_app/pkg/packages.json"
    );
    let listed = list_installed_packages(&layout, false, false).unwrap();
    assert!(listed.apps.iter().find(|a| a.appid == "8001680085293935").unwrap().show_on_desktop);

    // Verify `libs/arm64-melon_pro` is preferred over `libs/arm64`
    let mut fake_so = vec![0u8; 64];
    fake_so[0..4].copy_from_slice(b"\x7fELF");
    fake_so[4] = 2;
    fake_so[5] = 1;
    fake_so[18..20].copy_from_slice(&183u16.to_le_bytes());
    let amr = tmp.path().join("x6p_demo.amr");
    build_amr(
        &amr,
        json!({"appid": "org.openpen.x6p.demo", "appName": "X6P测试", "version": "1.0.0"}),
        &[
            ("app.js", b"1"),
            ("libs/arm64-melon_pro/libjsapi_x6p.so", &fake_so),
            ("libs/arm64/libjsapi_x6p.so", &fake_so),
        ],
    );
    let (res, code) = install_amr(&layout, &amr, false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(res.arch_libs_selected.as_deref(), Some("arm64-melon_pro"));

    // Also test matching solely from board model string (no compatible list)
    fs::write(
        tmp.path().join("run/rescue_device.json"),
        r#"{
            "soc_compatible": "rk3562",
            "detected_board_model": "Rockchip RK3562 MELON LP4 V10 Board",
            "detected_board_compatible": []
        }"#,
    )
    .unwrap();
    let layout_model_only = PenLayout::detect(Some(tmp.path())).unwrap();
    assert_eq!(layout_model_only.platform_id, "melon_pro_platform");

    // Fallback via system_b/etc/asound.conf.VMelonPro when rescue_device.json has no board info
    fs::remove_file(tmp.path().join("run/rescue_device.json")).unwrap();
    fs::write(tmp.path().join("system_b/etc/asound.conf.VMelonPro"), "").unwrap();
    let layout_marker = PenLayout::detect(Some(tmp.path())).unwrap();
    assert_eq!(layout_marker.platform_id, "melon_pro_platform");
}
