pub mod amr;
pub mod blacklist;
pub mod device_layout;
pub mod elf_rpath;
pub mod pm;

#[cfg(test)]
mod tests;

pub use amr::{extract_amr_to_dir, inspect_amr_file, inspect_amr_reader, verify_amr_cert, AmrPackagePreview};
pub use blacklist::{
    check_install_blacklist, is_core_non_overwritable_system_app, list_blacklist, BlacklistEntry,
    BUILTIN_PAID_APP_BLACKLIST,
};
pub use device_layout::PenLayout;
pub use pm::{
    install_amr, list_installed_packages, set_desktop_visibility, uninstall_package,
    InstallResponse, InstalledAppInfo, InstalledListResponse, UninstallResponse,
    EXIT_BLACKLISTED, EXIT_NOT_FOUND, EXIT_SYSTEM_PROTECTED,
};
