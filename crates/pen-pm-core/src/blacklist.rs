use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlacklistEntry {
    pub appid: &'static str,
    pub name: &'static str,
    pub reason: &'static str,
}

/// Built-in blacklist of paid/commercial applications that cannot be one-click
/// or offline-installed via YoudaoPenToolbox / bundled miniapp_cli.
pub const BUILTIN_PAID_APP_BLACKLIST: &[BlacklistEntry] = &[BlacklistEntry {
    appid: "8001782559140681",
    name: "学习计划",
    reason: "付费应用（学习计划）受内置黑名单保护，禁止一键或离线安装",
}];

pub fn list_blacklist() -> &'static [BlacklistEntry] {
    BUILTIN_PAID_APP_BLACKLIST
}

pub fn check_install_blacklist(appid: &str, _app_name: &str) -> Option<&'static BlacklistEntry> {
    let trimmed = appid.trim();
    BUILTIN_PAID_APP_BLACKLIST
        .iter()
        .find(|entry| entry.appid == trimmed)
}

pub fn is_system_non_desktop_category(category: &str) -> bool {
    matches!(
        category,
        "HOME" | "TOP_PANEL" | "GUIDE" | "Youdao_IM" | "INPUT_METHOD" | "IM_PANEL_DICT"
    )
}

pub fn is_stock_system_category(category: &str) -> bool {
    is_system_non_desktop_category(category)
        || matches!(category, "DICT_SYSTEM" | "SYS_APP" | "SYSTEM")
}

pub fn is_system_shell_or_overlay_appid(appid: &str) -> bool {
    matches!(
        appid,
        "openpen-home"
            | "openfalcon-sysui"
            | "openfalcon-video"
            | "8080222437664451" // HOME
            | "8080222501178405" // TOP_PANEL
            | "8080282888534774" // GUIDE
            | "8001666679481944" // Youdao_IM
            | "8080272540443923" // legacy INPUT_METHOD
    )
}

pub fn is_core_non_overwritable_system_app(appid: &str, category: &str) -> bool {
    if appid.is_empty() {
        return true;
    }
    if is_system_shell_or_overlay_appid(appid) {
        return true;
    }
    matches!(category, "HOME" | "TOP_PANEL" | "GUIDE")
}
