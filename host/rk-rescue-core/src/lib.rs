pub mod profile;
pub mod protocol;
pub mod usb;

use profile::{Profile, ProfileStore};
use protocol::{adb_helper, fastboot, rockusb};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use usb::{DeviceMode, UsbDeviceInfo};

#[derive(Debug, Clone)]
pub struct BootProgress {
    pub percent: u8,
    pub message: String,
}

pub fn scan_devices() -> Result<Vec<UsbDeviceInfo>, String> {
    usb::enumerate_devices()
}

pub fn detect_primary_mode() -> Result<Option<UsbDeviceInfo>, String> {
    let mut devs = scan_devices()?;
    devs.sort_by_key(|d| match d.mode {
        DeviceMode::Maskrom => 0,
        DeviceMode::Fastboot => 1,
        DeviceMode::Loader => 2,
        DeviceMode::RescueMtpAdb => 3,
        DeviceMode::StockAdb => 4,
    });
    Ok(devs.into_iter().next())
}

/// Single-stage helper: reads chip info from Rockusb Loader and resets into BootROM Maskrom.
/// Returns `(chip_info, matched_profile_id)`.
pub fn stage_loader_to_maskrom(
    dev: &UsbDeviceInfo,
    handle: &mut dyn usb::UsbHandle,
    store: &ProfileStore,
    explicit_profile: Option<&str>,
) -> Result<(Option<String>, Option<String>), String> {
    let chip = rockusb::read_chip_info(handle).ok();
    let matched_profile_id = match explicit_profile {
        Some(id) => Some(store.get(id)?.id.clone()),
        None => store
            .match_device(dev, chip.as_deref())
            .map(|p| p.id.clone()),
    };
    rockusb::reset_to_maskrom(handle)?;
    Ok((chip, matched_profile_id))
}

/// Single-stage helper: uploads 0x0471 DDR TPL and 0x0472 RAM Fastboot U-Boot in Maskrom mode.
pub fn stage_maskrom_upload(
    dev: &UsbDeviceInfo,
    handle: &mut dyn usb::UsbHandle,
    store: &ProfileStore,
    profile_id: Option<&str>,
    mut on_progress: impl FnMut(BootProgress),
) -> Result<Profile, String> {
    let prof = match profile_id {
        Some(id) => store.get(id)?.clone(),
        None => store
            .match_device(dev, None)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "No profile matched Maskrom device {:04x}:{:04x}",
                    dev.vid, dev.pid
                )
            })?,
    };

    let usb471_path = store.resolve_asset(&prof, prof.usb471.as_deref().ok_or("Missing usb471")?)?;
    let usb472_path = store.resolve_asset(&prof, prof.usb472.as_deref().ok_or("Missing usb472")?)?;
    let usb471 =
        std::fs::read(&usb471_path).map_err(|e| format!("read {}: {e}", usb471_path.display()))?;
    let usb472 =
        std::fs::read(&usb472_path).map_err(|e| format!("read {}: {e}", usb472_path.display()))?;

    on_progress(BootProgress {
        percent: 35,
        message: format!(
            "Maskrom {:04x}:{:04x} -> uploading 0x0471 DDR ({} B) [{}]...",
            dev.vid,
            dev.pid,
            usb471.len(),
            prof.id
        ),
    });
    rockusb::maskrom_download(handle, 0x0471, &usb471)?;
    thread::sleep(Duration::from_millis(1000));

    on_progress(BootProgress {
        percent: 50,
        message: format!(
            "Uploading 0x0472 RAM U-Boot ({:.2} MiB)...",
            usb472.len() as f64 / 1048576.0
        ),
    });
    rockusb::maskrom_download(handle, 0x0472, &usb472)?;
    on_progress(BootProgress {
        percent: 62,
        message: "Waiting for RAM U-Boot Fastboot enumeration...".into(),
    });
    Ok(prof)
}

/// Single-stage helper: streams `rescue.itb` over Fastboot and boots it in RAM.
pub fn stage_fastboot_boot(
    dev: &UsbDeviceInfo,
    handle: &mut dyn usb::UsbHandle,
    store: &ProfileStore,
    profile_id: Option<&str>,
    mut on_progress: impl FnMut(BootProgress),
) -> Result<Profile, String> {
    let prof = match profile_id {
        Some(id) => store.get(id)?.clone(),
        None => {
            let fb_prod = fastboot::getvar(handle, "product").ok();
            store
                .match_device(dev, fb_prod.as_deref())
                .cloned()
                .unwrap_or_else(|| store.fallback_default().clone())
        }
    };

    let itb_path =
        store.resolve_asset(&prof, prof.rescue_itb.as_deref().ok_or("Missing rescue_itb")?)?;
    let itb = std::fs::read(&itb_path).map_err(|e| format!("read {}: {e}", itb_path.display()))?;

    on_progress(BootProgress {
        percent: 70,
        message: format!(
            "Fastboot ready ({:04x}:{:04x}) -> streaming rescue.itb ({:.2} MiB) [{}]...",
            dev.vid,
            dev.pid,
            itb.len() as f64 / 1048576.0,
            prof.id
        ),
    });

    fastboot::boot_image(handle, &itb, |sent, total| {
        let pct = 70 + ((sent * 20) / total.max(1)) as u8;
        on_progress(BootProgress {
            percent: pct,
            message: format!("Fastboot downloading rescue.itb: {sent}/{total} bytes"),
        });
    })?;
    on_progress(BootProgress {
        percent: 92,
        message: "Rescue kernel booted in RAM; waiting for MTP + ADB gadget...".into(),
    });
    Ok(prof)
}

pub fn boot_to_rescue(
    profiles_dir: &Path,
    explicit_profile: Option<&str>,
    mut on_progress: impl FnMut(BootProgress),
) -> Result<Profile, String> {
    let store = ProfileStore::load(profiles_dir)?;
    let mut selected_profile: Option<Profile> = match explicit_profile {
        Some(id) => Some(store.get(id)?.clone()),
        None => None,
    };

    on_progress(BootProgress {
        percent: 5,
        message: "Scanning connected Rockchip / ADB devices...".into(),
    });

    // State machine: up to 90s overall to walk ADB -> Loader -> Maskrom -> Fastboot -> Rescue
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut triggered_adb = false;
    let mut triggered_loader_reset = false;
    let mut uploaded_maskrom = false;
    let mut booted_fastboot = false;

    loop {
        if Instant::now() > deadline {
            return Err("Timed out waiting for device state transition into Rescue mode".into());
        }

        let Some(dev) = detect_primary_mode()? else {
            thread::sleep(Duration::from_millis(350));
            continue;
        };

        match dev.mode {
            DeviceMode::RescueMtpAdb => {
                let prof = selected_profile.clone().unwrap_or_else(|| {
                    store
                        .match_device(&dev, None)
                        .cloned()
                        .unwrap_or_else(|| store.fallback_default().clone())
                });
                on_progress(BootProgress {
                    percent: 100,
                    message: format!(
                        "Rescue MTP + ADB ready ({:04x}:{:04x}, {})",
                        dev.vid, dev.pid, prof.display_name
                    ),
                });
                return Ok(prof);
            }
            DeviceMode::StockAdb if booted_fastboot => {
                return Err(format!(
                    "Device rebooted back into normal OS ({:04x}:{:04x}) instead of Rescue mode",
                    dev.vid, dev.pid
                ));
            }
            DeviceMode::Loader if booted_fastboot => {
                return Err(
                    "Device rebooted into Rockusb Loader instead of Rescue mode".into(),
                );
            }
            DeviceMode::StockAdb if !triggered_adb => {
                triggered_adb = true;
                on_progress(BootProgress {
                    percent: 12,
                    message: format!("Device in normal OS ({:04x}:{:04x}); rebooting to Loader...", dev.vid, dev.pid),
                });
                adb_helper::reboot_to_loader(&dev)?;
                thread::sleep(Duration::from_millis(1200));
            }
            DeviceMode::Loader if !triggered_loader_reset => {
                triggered_loader_reset = true;
                let mut handle = usb::open_device(&dev)?;
                let chip = rockusb::read_chip_info(&mut *handle).ok();
                if selected_profile.is_none() {
                    if let Some(p) = store.match_device(&dev, chip.as_deref()) {
                        selected_profile = Some(p.clone());
                    }
                }
                on_progress(BootProgress {
                    percent: 24,
                    message: format!(
                        "Rockusb Loader detected (chip={}); resetting into Maskrom...",
                        chip.as_deref().unwrap_or("unknown")
                    ),
                });
                rockusb::reset_to_maskrom(&mut *handle)?;
                drop(handle);
                thread::sleep(Duration::from_millis(1200));
            }
            DeviceMode::Maskrom if !uploaded_maskrom => {
                let prof = selected_profile
                    .clone()
                    .or_else(|| store.match_device(&dev, None).cloned())
                    .ok_or_else(|| {
                        format!(
                            "No profile matched Maskrom device {:04x}:{:04x}",
                            dev.vid, dev.pid
                        )
                    })?;
                selected_profile = Some(prof.clone());

                let usb471_path = store.resolve_asset(&prof, prof.usb471.as_deref().ok_or("Missing usb471")?)?;
                let usb472_path = store.resolve_asset(&prof, prof.usb472.as_deref().ok_or("Missing usb472")?)?;
                let usb471 = std::fs::read(&usb471_path)
                    .map_err(|e| format!("read {}: {e}", usb471_path.display()))?;
                let usb472 = std::fs::read(&usb472_path)
                    .map_err(|e| format!("read {}: {e}", usb472_path.display()))?;

                on_progress(BootProgress {
                    percent: 35,
                    message: format!("Maskrom {:04x}:{:04x} -> uploading 0x0471 DDR ({} B) [{}]...", dev.vid, dev.pid, usb471.len(), prof.id),
                });
                let mut handle = usb::open_device(&dev)?;
                rockusb::maskrom_download(&mut *handle, 0x0471, &usb471)?;
                thread::sleep(Duration::from_millis(1000));

                on_progress(BootProgress {
                    percent: 50,
                    message: format!("Uploading 0x0472 RAM U-Boot ({:.2} MiB)...", usb472.len() as f64 / 1048576.0),
                });
                rockusb::maskrom_download(&mut *handle, 0x0472, &usb472)?;
                drop(handle);
                uploaded_maskrom = true;
                on_progress(BootProgress {
                    percent: 62,
                    message: "Waiting for RAM U-Boot Fastboot enumeration...".into(),
                });
                thread::sleep(Duration::from_millis(900));
            }
            DeviceMode::Fastboot if !booted_fastboot => {
                let mut handle = usb::open_device(&dev)?;
                let prof = if let Some(p) = selected_profile.clone() {
                    p
                } else {
                    let fb_prod = fastboot::getvar(&mut *handle, "product").ok();
                    store
                        .match_device(&dev, fb_prod.as_deref())
                        .cloned()
                        .unwrap_or_else(|| store.fallback_default().clone())
                };
                selected_profile = Some(prof.clone());

                let itb_path = store.resolve_asset(&prof, prof.rescue_itb.as_deref().ok_or("Missing rescue_itb")?)?;
                let itb = std::fs::read(&itb_path)
                    .map_err(|e| format!("read {}: {e}", itb_path.display()))?;

                on_progress(BootProgress {
                    percent: 70,
                    message: format!(
                        "Fastboot ready ({:04x}:{:04x}) -> streaming rescue.itb ({:.2} MiB) [{}]...",
                        dev.vid,
                        dev.pid,
                        itb.len() as f64 / 1048576.0,
                        prof.id
                    ),
                });

                fastboot::boot_image(&mut *handle, &itb, |sent, total| {
                    let pct = 70 + ((sent * 20) / total.max(1)) as u8;
                    on_progress(BootProgress {
                        percent: pct,
                        message: format!("Fastboot downloading rescue.itb: {sent}/{total} bytes"),
                    });
                })?;
                drop(handle);
                booted_fastboot = true;
                on_progress(BootProgress {
                    percent: 92,
                    message: "Rescue kernel booted in RAM; waiting for MTP + ADB gadget...".into(),
                });
                thread::sleep(Duration::from_millis(1200));
            }
            _ => {
                thread::sleep(Duration::from_millis(300));
            }
        }
    }
}
