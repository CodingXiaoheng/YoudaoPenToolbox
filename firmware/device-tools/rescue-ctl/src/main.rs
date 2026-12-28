use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
#[cfg(target_arch = "aarch64")]
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;

const RESCUE_ROOT: &str = "/mnt/rescue_root";
const DEVICE_LOGS_DIR: &str = "/run/device_logs";
const STATE_JSON_PATH: &str = "/run/rescue_device.json";
const AVB_AB_OFFSET: u64 = 0x800;
const AVB_AB_MAGIC: &[u8; 4] = b"\0AB0";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartitionInfo {
    name: String,
    dev_name: String,
    part_num: u32,
    start_sector: u64,
    sectors: u64,
    size_bytes: u64,
    fstype: String,
    mount_point: Option<String>,
    mount_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BootPartInfo {
    dev_name: String,
    size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RescueDeviceState {
    soc_compatible: String,
    rescue_model: String,
    detected_board_model: Option<String>,
    detected_board_compatible: Vec<String>,
    serial_number: String,
    disk_dev: String,
    disk_name: String,
    disk_size_bytes: u64,
    boot_parts: Vec<BootPartInfo>,
    partitions: Vec<PartitionInfo>,
    active_slot: Option<String>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("help");

    let res = match cmd {
        "probe" => cmd_probe(),
        "fixup-usb" => cmd_fixup_usb(),
        "reboot" => {
            let mode = args.get(2).map(|s| s.as_str()).unwrap_or("normal");
            cmd_reboot(mode)
        }
        "remount" => {
            let mode = args.get(2).map(|s| s.as_str()).unwrap_or("rw");
            let target = args.get(3).map(|s| s.as_str()).unwrap_or("all");
            cmd_remount(mode, target)
        }
        "slot-info" => cmd_slot_info(),
        "switch-slot" => {
            let slot = args.get(2).map(|s| s.as_str()).unwrap_or("");
            cmd_switch_slot(slot)
        }
        _ => {
            eprintln!("Usage: rescue-ctl <probe|fixup-usb|reboot [normal|loader|recovery|fastboot]|remount [rw|ro] [part|all]|slot-info|switch-slot [a|b]>");
            std::process::exit(2);
        }
    };

    if let Err(e) = res {
        eprintln!("rescue-ctl {cmd} error: {e}");
        std::process::exit(1);
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim_matches('\0').trim().to_string())
}

fn read_dt_strings(path: &Path) -> Vec<String> {
    match fs::read(path) {
        Ok(bytes) => bytes
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|s| std::str::from_utf8(s).ok().map(|x| x.to_string()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn ensure_blk_node(sys_entry_path: &Path, dev_path: &str) -> bool {
    if Path::new(dev_path).exists() {
        return true;
    }
    let Some(dev_str) = read_trimmed(&sys_entry_path.join("dev")) else {
        return false;
    };
    let Some((maj_s, min_s)) = dev_str.split_once(':') else {
        return false;
    };
    let (Ok(maj), Ok(min)) = (maj_s.parse::<u32>(), min_s.parse::<u32>()) else {
        return false;
    };
    let Ok(c_path) = CString::new(dev_path) else {
        return false;
    };
    let rdev = libc::makedev(maj, min);
    let rc = unsafe { libc::mknod(c_path.as_ptr(), libc::S_IFBLK | 0o600, rdev) };
    rc == 0 || Path::new(dev_path).exists()
}

fn detect_primary_mmc() -> Result<(String, String, u64), String> {
    for _attempt in 0..50 {
        let mut candidates: Vec<(String, u64, bool)> = Vec::new();
        if let Ok(entries) = fs::read_dir("/sys/block") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("mmcblk") || name.contains("boot") || name.contains("rpmb") {
                    continue;
                }
                let sectors = read_trimmed(&entry.path().join("size"))
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                if sectors == 0 {
                    continue;
                }
                let removable = read_trimmed(&entry.path().join("removable"))
                    .map(|s| s == "1")
                    .unwrap_or(false);
                let dev_path = format!("/dev/{name}");
                if ensure_blk_node(&entry.path(), &dev_path) {
                    candidates.push((name, sectors * 512, removable));
                }
            }
        }
        if !candidates.is_empty() {
            // Prefer non-removable eMMC, then largest capacity
            candidates.sort_by_key(|c| (c.2, std::cmp::Reverse(c.1)));
            let (name, size_bytes, _) = candidates.into_iter().next().unwrap();
            return Ok((format!("/dev/{name}"), name, size_bytes));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("No mmcblk storage device found after waiting 5s".to_string())
}

fn parse_uevent(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn detect_fs_magic(dev_path: &str) -> String {
    let Ok(f) = File::open(dev_path) else {
        return "unknown".to_string();
    };
    let mut buf = [0u8; 4096];
    let n = f.read_at(&mut buf, 0).unwrap_or(0);
    if n >= 0x43a && buf[0x438] == 0x53 && buf[0x439] == 0xEF {
        return "ext4".to_string();
    }
    if n >= 1028 && &buf[1024..1028] == b"\x10\x20\xF5\xF2" {
        return "f2fs".to_string();
    }
    if n >= 4 && &buf[0..4] == b"hsqs" {
        return "squashfs".to_string();
    }
    if n >= 1028 && &buf[1024..1028] == b"\xe2\xe1\xf5\xe0" {
        return "erofs".to_string();
    }
    if n >= 512 && buf[510] == 0x55 && buf[511] == 0xAA {
        if n >= 11 && &buf[3..11] == b"EXFAT   " {
            return "exfat".to_string();
        }
        if n >= 90 && (&buf[82..87] == b"FAT32" || &buf[54..59] == b"FAT16" || &buf[54..59] == b"FAT12") {
            return "vfat".to_string();
        }
    }
    if n >= 4 && &buf[0..4] == b"\xd0\x0d\xfe\xed" {
        return "fit".to_string();
    }
    "raw".to_string()
}

fn u32_be(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Minimal FDT reader to extract root /model and /compatible, or extract an embedded FDT inside a FIT image.
fn extract_dtb_identity(dtb: &[u8]) -> Option<(Option<String>, Vec<String>)> {
    if dtb.len() < 40 || u32_be(&dtb[0..4]) != 0xd00d_feed {
        return None;
    }
    let totalsize = u32_be(&dtb[4..8]) as usize;
    let off_struct = u32_be(&dtb[8..12]) as usize;
    let off_strings = u32_be(&dtb[12..16]) as usize;
    let size_strings = u32_be(&dtb[32..36]) as usize;
    let size_struct = u32_be(&dtb[36..40]) as usize;
    if totalsize > dtb.len() || off_struct + size_struct > dtb.len() || off_strings + size_strings > dtb.len() {
        return None;
    }
    let mut pos = off_struct;
    let end = off_struct + size_struct;
    let mut depth: i32 = 0;
    let mut model = None;
    let mut compatible = Vec::new();
    while pos + 4 <= end {
        let tok = u32_be(&dtb[pos..pos + 4]);
        pos += 4;
        match tok {
            1 => {
                // FDT_BEGIN_NODE
                let nul = dtb[pos..end].iter().position(|&c| c == 0)?;
                pos = ((pos + nul + 1) + 3) & !3;
                depth += 1;
            }
            2 => {
                // FDT_END_NODE
                depth -= 1;
                if depth <= 0 {
                    break;
                }
            }
            3 => {
                // FDT_PROP
                if pos + 8 > end {
                    break;
                }
                let len = u32_be(&dtb[pos..pos + 4]) as usize;
                let nameoff = u32_be(&dtb[pos + 4..pos + 8]) as usize;
                pos += 8;
                if pos + len > end || off_strings + nameoff >= off_strings + size_strings {
                    break;
                }
                let val = &dtb[pos..pos + len];
                pos = (pos + ((len + 3) & !3)).min(end);
                if depth == 1 {
                    let s_slice = &dtb[off_strings + nameoff..off_strings + size_strings];
                    let nul = s_slice.iter().position(|&c| c == 0).unwrap_or(s_slice.len());
                    if let Ok(prop_name) = std::str::from_utf8(&s_slice[..nul]) {
                        if prop_name == "model" {
                            model = std::str::from_utf8(val.split(|&b| b == 0).next().unwrap_or(b""))
                                .ok()
                                .map(|s| s.to_string());
                        } else if prop_name == "compatible" {
                            compatible = val
                                .split(|&b| b == 0)
                                .filter(|s| !s.is_empty())
                                .filter_map(|s| std::str::from_utf8(s).ok().map(|x| x.to_string()))
                                .collect();
                        }
                    }
                }
            }
            4 => {} // FDT_NOP
            9 => break, // FDT_END
            _ => break,
        }
    }
    if model.is_some() || !compatible.is_empty() {
        Some((model, compatible))
    } else {
        None
    }
}

fn sniff_fit_dtb_from_partition(dev_path: &str) -> Option<(Option<String>, Vec<String>)> {
    let mut f = File::open(dev_path).ok()?;
    let mut hdr = [0u8; 40];
    f.read_exact(&mut hdr).ok()?;
    if u32_be(&hdr[0..4]) != 0xd00d_feed {
        return None;
    }
    let totalsize = u32_be(&hdr[4..8]) as usize;
    if totalsize < 40 || totalsize > 8 * 1024 * 1024 {
        return None;
    }
    let mut fit_hdr = vec![0u8; totalsize];
    f.seek(SeekFrom::Start(0)).ok()?;
    f.read_exact(&mut fit_hdr).ok()?;

    let off_struct = u32_be(&fit_hdr[8..12]) as usize;
    let off_strings = u32_be(&fit_hdr[12..16]) as usize;
    let size_strings = u32_be(&fit_hdr[32..36]) as usize;
    let size_struct = u32_be(&fit_hdr[36..40]) as usize;
    if off_struct + size_struct > fit_hdr.len() || off_strings + size_strings > fit_hdr.len() {
        return None;
    }

    let mut pos = off_struct;
    let end = off_struct + size_struct;
    let mut stack: Vec<String> = Vec::new();
    let mut fdt_inline: Option<&[u8]> = None;
    let mut fdt_ext_off: Option<u64> = None;
    let mut fdt_ext_size: Option<u64> = None;
    let mut in_fdt_node = false;

    while pos + 4 <= end {
        let tok = u32_be(&fit_hdr[pos..pos + 4]);
        pos += 4;
        match tok {
            1 => {
                let nul = fit_hdr[pos..end].iter().position(|&c| c == 0)?;
                let name = std::str::from_utf8(&fit_hdr[pos..pos + nul]).unwrap_or("").to_string();
                pos = ((pos + nul + 1) + 3) & !3;
                in_fdt_node = stack.last().map(|s| s == "images").unwrap_or(false)
                    && (name == "fdt" || name.starts_with("fdt-") || name.starts_with("fdt@"));
                stack.push(name);
            }
            2 => {
                if in_fdt_node && (fdt_inline.is_some() || (fdt_ext_off.is_some() && fdt_ext_size.is_some())) {
                    break;
                }
                stack.pop();
                in_fdt_node = false;
            }
            3 => {
                if pos + 8 > end {
                    break;
                }
                let len = u32_be(&fit_hdr[pos..pos + 4]) as usize;
                let nameoff = u32_be(&fit_hdr[pos + 4..pos + 8]) as usize;
                pos += 8;
                if pos + len > end || off_strings + nameoff >= off_strings + size_strings {
                    break;
                }
                let val = &fit_hdr[pos..pos + len];
                pos = (pos + ((len + 3) & !3)).min(end);
                if in_fdt_node {
                    let s_slice = &fit_hdr[off_strings + nameoff..off_strings + size_strings];
                    let nul = s_slice.iter().position(|&c| c == 0).unwrap_or(s_slice.len());
                    if let Ok(prop) = std::str::from_utf8(&s_slice[..nul]) {
                        if prop == "data" && val.len() >= 40 {
                            fdt_inline = Some(val);
                        } else if prop == "data-offset" && val.len() == 4 {
                            fdt_ext_off = Some(u32_be(val) as u64);
                        } else if prop == "data-position" && val.len() == 4 {
                            // absolute position inside image
                            let abs_pos = u32_be(val) as u64;
                            fdt_ext_off = Some(abs_pos.saturating_sub(((totalsize as u64) + 3) & !3));
                        } else if prop == "data-size" && val.len() == 4 {
                            fdt_ext_size = Some(u32_be(val) as u64);
                        }
                    }
                }
            }
            4 => {}
            9 => break,
            _ => break,
        }
    }

    if let Some(inline) = fdt_inline {
        return extract_dtb_identity(inline);
    }
    if let (Some(ext_off), Some(ext_sz)) = (fdt_ext_off, fdt_ext_size) {
        if ext_sz >= 40 && ext_sz <= 2 * 1024 * 1024 {
            let data_base = ((totalsize as u64) + 3) & !3;
            let mut dtb = vec![0u8; ext_sz as usize];
            if f.read_at(&mut dtb, data_base + ext_off).is_ok() {
                return extract_dtb_identity(&dtb);
            }
        }
    }
    None
}

fn read_otp_serial(soc: &str) -> String {
    if let Ok(entries) = fs::read_dir("/sys/bus/nvmem/devices") {
        for e in entries.flatten() {
            let nvmem = e.path().join("nvmem");
            if let Ok(data) = fs::read(&nvmem) {
                if data.len() >= 16 {
                    // Use non-zero OTP bytes as deterministic hardware serial
                    let hex: String = data[..16].iter().map(|b| format!("{b:02X}")).collect();
                    if hex.chars().any(|c| c != '0') {
                        return format!("RK-{}-{}", soc.to_uppercase(), &hex[..12]);
                    }
                }
            }
        }
    }
    format!("RK-{}-RESCUE", soc.to_uppercase())
}

fn mount_fs(src: &str, target: &str, fstype: &str, flags: libc::c_ulong, data: Option<&str>) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| format!("mkdir {target}: {e}"))?;
    let c_src = CString::new(src).unwrap();
    let c_tgt = CString::new(target).unwrap();
    let c_fs = CString::new(fstype).unwrap();
    let c_data = data.map(|d| CString::new(d).unwrap());
    let data_ptr = c_data.as_ref().map(|c| c.as_ptr() as *const libc::c_void).unwrap_or(std::ptr::null());
    let rc = unsafe { libc::mount(c_src.as_ptr(), c_tgt.as_ptr(), c_fs.as_ptr(), flags, data_ptr) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

fn is_writable_fstype(fstype: &str) -> bool {
    matches!(fstype, "ext4" | "f2fs" | "vfat" | "exfat")
}

#[cfg(target_arch = "aarch64")]
fn cmd_fixup_usb() -> Result<(), String> {
    let soc_compats = read_dt_strings(Path::new("/proc/device-tree/compatible"));
    if !soc_compats.iter().any(|s| s.contains("rk3562")) {
        println!("[rescue-ctl] fixup-usb: non-rk3562 SoC, skipping");
        return Ok(());
    }

    const PAGE_SIZE: usize = 4096;
    const USBPHY_GRF_BASE: usize = 0xff09_0000;
    const PERI_GRF_BASE: usize = 0xff04_0000;

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_SYNC)
        .open("/dev/mem")
        .map_err(|e| format!("open /dev/mem: {e}"))?;
    let fd = file.as_raw_fd();

    let map_page = |phys: usize| -> Result<*mut u8, String> {
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                PAGE_SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                phys as libc::off_t,
            )
        };
        if ptr == libc::MAP_FAILED {
            Err(format!(
                "mmap /dev/mem @ 0x{phys:08x}: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(ptr as *mut u8)
        }
    };

    let usbphy_grf = map_page(USBPHY_GRF_BASE)?;
    let peri_grf = match map_page(PERI_GRF_BASE) {
        Ok(p) => p,
        Err(e) => {
            unsafe { libc::munmap(usbphy_grf as *mut libc::c_void, PAGE_SIZE) };
            return Err(e);
        }
    };

    let (before_100, before_108, before_120, before_p090, before_p094, after_100, after_108, after_120);
    unsafe {
        let u100 = usbphy_grf.add(0x100) as *mut u32;
        let u108 = usbphy_grf.add(0x108) as *mut u32;
        let u120 = usbphy_grf.add(0x120) as *mut u32;
        let p090 = peri_grf.add(0x090) as *mut u32;
        let p094 = peri_grf.add(0x094) as *mut u32;

        before_100 = std::ptr::read_volatile(u100);
        before_108 = std::ptr::read_volatile(u108);
        before_120 = std::ptr::read_volatile(u120);
        before_p090 = std::ptr::read_volatile(p090);
        before_p094 = std::ptr::read_volatile(p094);

        // Force bvalid_grf_sel = 3 (utmi_bvalid = 1) and keep OTG PHY awake in peripheral mode
        std::ptr::write_volatile(u108, 0xc000_c000);
        std::ptr::write_volatile(u100, 0x07ff_0600);
        // Force PERI_GRF peripheral VBUS/BVALID/IDDIG & disable USB3 PIPE3 port
        std::ptr::write_volatile(p090, 0x400f_400f);
        std::ptr::write_volatile(p094, 0x0080_0000);

        // Wait for RK3562 10ms hardware debounce filters (0xff090138 / 0xff09013c) to settle
        std::thread::sleep(std::time::Duration::from_millis(30));

        after_100 = std::ptr::read_volatile(u100);
        after_108 = std::ptr::read_volatile(u108);
        after_120 = std::ptr::read_volatile(u120);

        libc::munmap(peri_grf as *mut libc::c_void, PAGE_SIZE);
        libc::munmap(usbphy_grf as *mut libc::c_void, PAGE_SIZE);
    }

    println!(
        "[rescue-ctl] fixup-usb (rk3562): before u100=0x{before_100:08x} u108=0x{before_108:08x} u120=0x{before_120:08x} (bvalid={} iddig={}) p090=0x{before_p090:08x} p094=0x{before_p094:08x}",
        (before_120 >> 9) & 1,
        (before_120 >> 6) & 1,
    );
    println!(
        "[rescue-ctl] fixup-usb (rk3562): after  u100=0x{after_100:08x} u108=0x{after_108:08x} u120=0x{after_120:08x} (bvalid={} iddig={})",
        (after_120 >> 9) & 1,
        (after_120 >> 6) & 1,
    );
    Ok(())
}

#[cfg(not(target_arch = "aarch64"))]
fn cmd_fixup_usb() -> Result<(), String> {
    let soc_compats = read_dt_strings(Path::new("/proc/device-tree/compatible"));
    if !soc_compats.iter().any(|s| s.contains("rk3562")) {
        println!("[rescue-ctl] fixup-usb: non-rk3562 SoC, skipping");
    } else {
        println!("[rescue-ctl] fixup-usb: skipped on non-aarch64 build");
    }
    Ok(())
}

fn parse_mount_mode_str(val: &str) -> Option<bool> {
    match val.trim().to_ascii_lowercase().as_str() {
        "rw" => Some(true),
        "ro" => Some(false),
        _ => None,
    }
}

fn parse_cmdline_mount_mode(cmdline: &str) -> Option<bool> {
    for tok in cmdline.split_whitespace() {
        if let Some(v) = tok.strip_prefix("rescue.mount=") {
            if let Some(rw) = parse_mount_mode_str(v) {
                return Some(rw);
            }
        }
    }
    None
}

fn default_writable_mount_enabled() -> bool {
    if let Ok(env_val) = std::env::var("RESCUE_DEFAULT_MOUNT_MODE") {
        if let Some(rw) = parse_mount_mode_str(&env_val) {
            return rw;
        }
    }
    if let Ok(file_val) = fs::read_to_string("/etc/rescue_mount_mode") {
        if let Some(rw) = parse_mount_mode_str(&file_val) {
            return rw;
        }
    }
    if let Ok(cmdline) = fs::read_to_string("/proc/cmdline") {
        if let Some(rw) = parse_cmdline_mount_mode(&cmdline) {
            return rw;
        }
    }
    false
}

fn cmd_probe() -> Result<(), String> {
    let soc_compats = read_dt_strings(Path::new("/proc/device-tree/compatible"));
    let soc_short = soc_compats
        .iter()
        .find(|s| {
            s.contains("rk3566")
                || s.contains("rk3562")
                || s.contains("rk3568")
                || s.contains("rv1106")
                || s.contains("rv1103")
        })
        .map(|s| s.split(',').last().unwrap_or(s).to_string())
        .unwrap_or_else(|| "rockchip".to_string());
    let rescue_model = read_trimmed(Path::new("/proc/device-tree/model"))
        .unwrap_or_else(|| format!("Rockchip {soc_short} Generic Rescue"));

    let (disk_dev, disk_name, disk_size_bytes) = detect_primary_mmc()?;
    let mut boot_parts = Vec::new();
    for suffix in ["boot0", "boot1"] {
        let bname = format!("{disk_name}{suffix}");
        let sys_bdir = Path::new("/sys/block").join(&bname);
        if let Some(sectors) = read_trimmed(&sys_bdir.join("size")).and_then(|s| s.parse::<u64>().ok()) {
            let bdev = format!("/dev/{bname}");
            if sectors > 0 && ensure_blk_node(&sys_bdir, &bdev) {
                boot_parts.push(BootPartInfo {
                    dev_name: bname,
                    size_bytes: sectors * 512,
                });
            }
        }
    }

    let mut partitions = Vec::new();
    let sys_disk = PathBuf::from("/sys/block").join(&disk_name);
    for _attempt in 0..20 {
        let mut found_part = false;
        if let Ok(entries) = fs::read_dir(&sys_disk) {
            for entry in entries.flatten() {
                let pname = entry.file_name().to_string_lossy().to_string();
                if !pname.starts_with(&disk_name) {
                    continue;
                }
                let uevent = parse_uevent(&entry.path().join("uevent"));
                if uevent.get("PARTN").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0) > 0 {
                    found_part = true;
                    break;
                }
            }
        }
        if found_part {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    if let Ok(entries) = fs::read_dir(&sys_disk) {
        for entry in entries.flatten() {
            let pname = entry.file_name().to_string_lossy().to_string();
            if !pname.starts_with(&disk_name) {
                continue;
            }
            let ppath = entry.path();
            let uevent = parse_uevent(&ppath.join("uevent"));
            let part_num = uevent
                .get("PARTN")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            if part_num == 0 {
                continue;
            }
            let part_label = uevent
                .get("PARTNAME")
                .cloned()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("part{part_num}"));
            let start_sector = read_trimmed(&ppath.join("start"))
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let sectors = read_trimmed(&ppath.join("size"))
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let dev_path = format!("/dev/{pname}");
            ensure_blk_node(&ppath, &dev_path);
            let fstype = detect_fs_magic(&dev_path);
            partitions.push(PartitionInfo {
                name: part_label,
                dev_name: pname,
                part_num,
                start_sector,
                sectors,
                size_bytes: sectors * 512,
                fstype,
                mount_point: None,
                mount_mode: None,
            });
        }
    }
    partitions.sort_by_key(|p| p.start_sector);

    // Fallback for Rockchip RV1106/IPC devices using cmdline `blkdevparts=` stored in U-Boot env partition
    if partitions.is_empty() {
        partitions = probe_uboot_env_blkdevparts(&disk_dev, &disk_name, disk_size_bytes);
    }

    let active_slot = partitions
        .iter()
        .find(|p| p.name == "misc")
        .and_then(|p| read_ab_data(&format!("/dev/{}", p.dev_name)).ok())
        .map(|ab| ab.active_slot_str());

    // Sniff original board DTB from active slot boot / boot_b / boot_a / boot / recovery
    let mut detected_board_model = None;
    let mut detected_board_compatible = Vec::new();
    let boot_candidates: [&str; 4] = if active_slot.as_deref() == Some("a") {
        ["boot_a", "boot_b", "boot", "recovery"]
    } else {
        ["boot_b", "boot_a", "boot", "recovery"]
    };
    for candidate in boot_candidates {
        if let Some(p) = partitions.iter().find(|p| p.name == candidate) {
            if let Some((m, c)) = sniff_fit_dtb_from_partition(&format!("/dev/{}", p.dev_name)) {
                detected_board_model = m;
                detected_board_compatible = c;
                break;
            }
        }
    }

    // Mount filesystems according to configured default mount mode (ro by default for zero-eMMC-write safety;
    // rw when RESCUE_DEFAULT_MOUNT_MODE=rw, /etc/rescue_mount_mode=rw, or kernel cmdline rescue.mount=rw).
    let prefer_rw = default_writable_mount_enabled();
    fs::create_dir_all(RESCUE_ROOT).map_err(|e| format!("create {RESCUE_ROOT}: {e}"))?;
    for part in &mut partitions {
        if !matches!(
            part.fstype.as_str(),
            "ext4" | "f2fs" | "squashfs" | "erofs" | "vfat" | "exfat"
        ) {
            continue;
        }
        let dev_path = format!("/dev/{}", part.dev_name);
        let mnt_dir = format!("{RESCUE_ROOT}/{}", part.name);

        if prefer_rw && is_writable_fstype(&part.fstype) {
            match mount_fs(&dev_path, &mnt_dir, &part.fstype, 0, None) {
                Ok(()) => {
                    part.mount_point = Some(mnt_dir);
                    part.mount_mode = Some("rw".to_string());
                    continue;
                }
                Err(rw_err) => {
                    eprintln!("[rescue-ctl] WARN: rw mount {dev_path} ({}) failed: {rw_err}", part.fstype);
                }
            }
            if part.fstype == "ext4" && Path::new("/sbin/e2fsck").exists() {
                match Command::new("/sbin/e2fsck").args(["-p", &dev_path]).status() {
                    Ok(st) => eprintln!("[rescue-ctl] e2fsck -p {dev_path} exit={st}"),
                    Err(e) => eprintln!("[rescue-ctl] e2fsck -p {dev_path} spawn error: {e}"),
                }
                match mount_fs(&dev_path, &mnt_dir, &part.fstype, 0, None) {
                    Ok(()) => {
                        part.mount_point = Some(mnt_dir);
                        part.mount_mode = Some("rw".to_string());
                        continue;
                    }
                    Err(rw_err2) => {
                        eprintln!("[rescue-ctl] WARN: rw mount {dev_path} after e2fsck failed: {rw_err2}; falling back to ro");
                    }
                }
            }
        }

        let ro_opts = match part.fstype.as_str() {
            "ext4" => Some("noload"),
            "f2fs" => Some("norecovery"),
            _ => None,
        };
        let mounted = (ro_opts.is_some()
            && mount_fs(&dev_path, &mnt_dir, &part.fstype, libc::MS_RDONLY, ro_opts).is_ok())
            || mount_fs(&dev_path, &mnt_dir, &part.fstype, libc::MS_RDONLY, None).is_ok();
        if mounted {
            part.mount_point = Some(mnt_dir);
            part.mount_mode = Some("ro".to_string());
        } else {
            let _ = fs::remove_dir(&mnt_dir);
        }
    }

    let active_slot = partitions
        .iter()
        .find(|p| p.name == "misc")
        .and_then(|p| read_ab_data(&format!("/dev/{}", p.dev_name)).ok())
        .map(|ab| ab.active_slot_str());

    let serial_number = read_otp_serial(&soc_short);

    let state = RescueDeviceState {
        soc_compatible: soc_short.clone(),
        rescue_model,
        detected_board_model,
        detected_board_compatible,
        serial_number,
        disk_dev,
        disk_name,
        disk_size_bytes,
        boot_parts,
        partitions,
        active_slot,
    };

    fs::create_dir_all("/run").ok();
    let json = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    fs::write(STATE_JSON_PATH, &json).map_err(|e| format!("write {STATE_JSON_PATH}: {e}"))?;

    populate_device_logs(&state);
    Ok(())
}

fn populate_device_logs(state: &RescueDeviceState) {
    let log_dir = Path::new(DEVICE_LOGS_DIR);
    let _ = fs::create_dir_all(log_dir);

    let mut summary = String::new();
    summary.push_str(&format!("Rescue SoC: {}\n", state.soc_compatible));
    summary.push_str(&format!("Rescue Kernel DTB: {}\n", state.rescue_model));
    if let Some(m) = &state.detected_board_model {
        summary.push_str(&format!("Detected Board Model: {m}\n"));
    }
    if !state.detected_board_compatible.is_empty() {
        summary.push_str(&format!("Detected Board Compatible: {}\n", state.detected_board_compatible.join(", ")));
    }
    summary.push_str(&format!("Serial: {}\n", state.serial_number));
    summary.push_str(&format!("Primary Storage: {} ({} bytes / {:.2} GiB)\n", state.disk_dev, state.disk_size_bytes, state.disk_size_bytes as f64 / 1073741824.0));
    if let Some(slot) = &state.active_slot {
        summary.push_str(&format!("Active A/B Slot: {slot}\n"));
    }
    summary.push_str("\nPartitions:\n");
    for p in &state.partitions {
        summary.push_str(&format!(
            "  #{:<2} {:<14} /dev/{:<10} start={:<10} sectors={:<10} size={:<12} fs={:<8} mnt={} ({})\n",
            p.part_num,
            p.name,
            p.dev_name,
            p.start_sector,
            p.sectors,
            p.size_bytes,
            p.fstype,
            p.mount_point.as_deref().unwrap_or("-"),
            p.mount_mode.as_deref().unwrap_or("-"),
        ));
    }
    let _ = fs::write(log_dir.join("device_summary.txt"), summary);
    if let Ok(json) = fs::read_to_string(STATE_JSON_PATH) {
        let _ = fs::write(log_dir.join("rescue_device.json"), json);
    }

    if let Ok(out) = Command::new("/bin/dmesg").output() {
        let _ = fs::write(log_dir.join("dmesg.log"), &out.stdout);
    }

    let pstore_dir = Path::new("/sys/fs/pstore");
    if let Ok(entries) = fs::read_dir(pstore_dir) {
        let dst_pstore = log_dir.join("pstore");
        let _ = fs::create_dir_all(&dst_pstore);
        for e in entries.flatten() {
            if e.path().is_file() {
                let _ = fs::copy(e.path(), dst_pstore.join(e.file_name()));
            }
        }
    }
}

fn unmount_all_rescue() {
    unsafe { libc::sync() };
    if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
        let mut targets: Vec<String> = mounts
            .lines()
            .filter_map(|l| l.split_whitespace().nth(1))
            .filter(|m| m.starts_with(RESCUE_ROOT) || m.starts_with("/mnt/emmc"))
            .map(|s| s.to_string())
            .collect();
        targets.reverse();
        for m in targets {
            let c_m = CString::new(m.as_str()).unwrap();
            let rc = unsafe { libc::umount2(c_m.as_ptr(), 0) };
            if rc != 0 {
                unsafe { libc::umount2(c_m.as_ptr(), libc::MNT_DETACH) };
            }
        }
    }
    unsafe { libc::sync() };
}

#[cfg(target_arch = "aarch64")]
fn try_rk3562_warm_reboot(mode: &str) {
    let soc_compats = read_dt_strings(Path::new("/proc/device-tree/compatible"));
    if !soc_compats.iter().any(|s| s.contains("rk3562")) {
        return;
    }
    let boot_magic: u32 = match mode {
        "loader" | "bootloader" => 0x5242_c301,
        "recovery" => 0x5242_c303,
        "fastboot" => 0x5242_c309,
        _ => return,
    };

    // Allow adbd to flush any shell exit/status packet before resetting the SoC
    std::thread::sleep(std::time::Duration::from_millis(120));

    // Stop busybox watchdog daemon so it cannot pet WDTNS after we arm it
    let _ = Command::new("/bin/killall").args(["-9", "watchdog"]).status();

    let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_SYNC)
        .open("/dev/mem")
    else {
        return;
    };
    let fd = file.as_raw_fd();
    const PAGE_SIZE: usize = 4096;
    let map_page = |phys: usize| -> Option<*mut u8> {
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                PAGE_SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                phys as libc::off_t,
            )
        };
        if ptr == libc::MAP_FAILED {
            None
        } else {
            Some(ptr as *mut u8)
        }
    };

    let Some(pmu_grf) = map_page(0xff01_0000) else {
        return;
    };
    let Some(sys_sgrf) = map_page(0xff02_0000) else {
        unsafe { libc::munmap(pmu_grf as *mut libc::c_void, PAGE_SIZE) };
        return;
    };
    let Some(top_cru) = map_page(0xff10_0000) else {
        unsafe {
            libc::munmap(sys_sgrf as *mut libc::c_void, PAGE_SIZE);
            libc::munmap(pmu_grf as *mut libc::c_void, PAGE_SIZE);
        }
        return;
    };
    let Some(wdtns) = map_page(0xffa6_0000) else {
        unsafe {
            libc::munmap(top_cru as *mut libc::c_void, PAGE_SIZE);
            libc::munmap(sys_sgrf as *mut libc::c_void, PAGE_SIZE);
            libc::munmap(pmu_grf as *mut libc::c_void, PAGE_SIZE);
        }
        return;
    };

    // Route WDTNS (0xffa60000) to Second Global Reset via SYS_SGRF (0xff020040 = 0x00020002)
    // so PMU_GRF OS_REG0 (0xff010220) survives reset and BootROM/Loader enters the requested mode.
    // Proven on live RK3562 (Youdao X6P); CRU_GLB_SRST_FST wipes 0xff010220.
    unsafe {
        std::ptr::write_volatile(pmu_grf.add(0x220) as *mut u32, boot_magic);
        std::ptr::write_volatile(top_cru.add(0x358) as *mut u32, 0x0003_0000);
        std::ptr::write_volatile(top_cru.add(0x458) as *mut u32, 0x0003_0000);
        std::ptr::write_volatile(sys_sgrf.add(0x0a4) as *mut u32, 0x0003_0000);
        std::ptr::write_volatile(sys_sgrf.add(0x040) as *mut u32, 0x0002_0002);
        std::ptr::write_volatile(wdtns.add(0x004) as *mut u32, 0x0000_0000);
        std::ptr::write_volatile(wdtns.add(0x000) as *mut u32, 0x0000_001d);
        std::ptr::write_volatile(wdtns.add(0x00c) as *mut u32, 0x0000_0076);
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    unsafe {
        // Fallback: CRU_GLB_SRST_SND (preserves PMU_GRF OS_REG0)
        std::ptr::write_volatile(top_cru.add(0x618) as *mut u32, 0x0000_eca8);
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    unsafe {
        libc::munmap(wdtns as *mut libc::c_void, PAGE_SIZE);
        libc::munmap(top_cru as *mut libc::c_void, PAGE_SIZE);
        libc::munmap(sys_sgrf as *mut libc::c_void, PAGE_SIZE);
        libc::munmap(pmu_grf as *mut libc::c_void, PAGE_SIZE);
    }
}

#[cfg(not(target_arch = "aarch64"))]
fn try_rk3562_warm_reboot(_mode: &str) {}

fn cmd_reboot(mode: &str) -> Result<(), String> {
    unmount_all_rescue();
    try_rk3562_warm_reboot(mode);
    const LINUX_REBOOT_MAGIC1: libc::c_long = 0xfee1dead_u32 as i32 as libc::c_long;
    const LINUX_REBOOT_MAGIC2: libc::c_long = 672274793;
    const LINUX_REBOOT_CMD_RESTART: libc::c_long = 0x01234567;
    const LINUX_REBOOT_CMD_RESTART2: libc::c_long = 0xa1b2c3d4_u32 as i32 as libc::c_long;

    let rc = if mode == "normal" {
        unsafe {
            libc::syscall(
                libc::SYS_reboot,
                LINUX_REBOOT_MAGIC1,
                LINUX_REBOOT_MAGIC2,
                LINUX_REBOOT_CMD_RESTART,
                std::ptr::null::<libc::c_void>(),
            )
        }
    } else {
        let arg = CString::new(mode).map_err(|e| e.to_string())?;
        unsafe {
            libc::syscall(
                libc::SYS_reboot,
                LINUX_REBOOT_MAGIC1,
                LINUX_REBOOT_MAGIC2,
                LINUX_REBOOT_CMD_RESTART2,
                arg.as_ptr(),
            )
        }
    };
    if rc != 0 {
        Err(format!("SYS_reboot({mode}) failed: {}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

fn cmd_remount(mode: &str, target: &str) -> Result<(), String> {
    let ro = match mode {
        "ro" => true,
        "rw" => false,
        _ => return Err(format!("invalid mode '{mode}', expected ro or rw")),
    };
    let text = fs::read_to_string(STATE_JSON_PATH).map_err(|e| format!("read state: {e}"))?;
    let mut state: RescueDeviceState = serde_json::from_str(&text).map_err(|e| e.to_string())?;

    let mut matched = 0;
    let mut skipped_ro = 0;
    for part in &mut state.partitions {
        if target != "all" && part.name != target {
            continue;
        }
        let Some(ref mnt) = part.mount_point else { continue };
        if !ro && !is_writable_fstype(&part.fstype) {
            if target == "all" {
                eprintln!("[rescue-ctl] Skipping read-only filesystem {} ({})", part.name, part.fstype);
                skipped_ro += 1;
                continue;
            }
            return Err(format!("partition '{}' has read-only filesystem '{}'", part.name, part.fstype));
        }
        matched += 1;
        let dev_path = format!("/dev/{}", part.dev_name);
        let flags = libc::MS_REMOUNT | if ro { libc::MS_RDONLY } else { 0 };
        let ro_opts = match part.fstype.as_str() {
            "ext4" => Some("noload"),
            "f2fs" => Some("norecovery"),
            _ => None,
        };
        if let Err(remount_err) = mount_fs(&dev_path, mnt, &part.fstype, flags, None) {
            unsafe { libc::sync() };
            let c_m = CString::new(mnt.as_str()).unwrap();
            let u_rc = unsafe { libc::umount2(c_m.as_ptr(), 0) };
            let fresh_flags = if ro { libc::MS_RDONLY } else { 0 };
            let fresh_ok = if u_rc != 0 {
                false
            } else if ro {
                (ro_opts.is_some()
                    && mount_fs(&dev_path, mnt, &part.fstype, fresh_flags, ro_opts).is_ok())
                    || mount_fs(&dev_path, mnt, &part.fstype, fresh_flags, None).is_ok()
            } else if mount_fs(&dev_path, mnt, &part.fstype, fresh_flags, None).is_ok() {
                true
            } else if part.fstype == "ext4" && Path::new("/sbin/e2fsck").exists() {
                let _ = Command::new("/sbin/e2fsck").args(["-p", &dev_path]).status();
                mount_fs(&dev_path, mnt, &part.fstype, fresh_flags, None).is_ok()
            } else {
                false
            };

            if !fresh_ok {
                if !ro {
                    let restored = (ro_opts.is_some()
                        && mount_fs(&dev_path, mnt, &part.fstype, libc::MS_RDONLY, ro_opts).is_ok())
                        || mount_fs(&dev_path, mnt, &part.fstype, libc::MS_RDONLY, None).is_ok();
                    if restored {
                        part.mount_mode = Some("ro".to_string());
                    }
                    if target == "all" {
                        eprintln!(
                            "[rescue-ctl] WARN: remount {mnt} ({dev_path}) as rw failed ({remount_err}); kept ro"
                        );
                        continue;
                    }
                }
                return Err(format!("remount {mnt} as {mode}: {remount_err}"));
            }
        }
        part.mount_mode = Some(mode.to_string());
        println!("Remounted {mnt} ({dev_path}) -> {mode}");
    }
    if matched == 0 {
        if skipped_ro > 0 {
            return Err("No writable mounted partitions found (only read-only filesystems)".to_string());
        }
        return Err(format!("No mounted partition matching '{target}'"));
    }
    if let Ok(updated) = serde_json::to_string_pretty(&state) {
        let _ = fs::write(STATE_JSON_PATH, updated);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct SlotMeta {
    priority: u8,
    tries_remaining: u8,
    successful_boot: u8,
    reserved: u8,
}

#[derive(Clone, Copy)]
struct AvbAbData {
    raw: [u8; 32],
}

impl AvbAbData {
    fn slot(&self, idx: usize) -> SlotMeta {
        let base = 8 + idx * 4;
        SlotMeta {
            priority: self.raw[base],
            tries_remaining: self.raw[base + 1],
            successful_boot: self.raw[base + 2],
            reserved: self.raw[base + 3],
        }
    }

    fn set_slot(&mut self, idx: usize, s: SlotMeta) {
        let base = 8 + idx * 4;
        self.raw[base] = s.priority;
        self.raw[base + 1] = s.tries_remaining;
        self.raw[base + 2] = s.successful_boot;
        self.raw[base + 3] = s.reserved;
    }

    fn update_crc(&mut self) {
        let crc = crc32_ieee(&self.raw[..28]);
        self.raw[28..32].copy_from_slice(&crc.to_be_bytes());
    }

    fn active_slot_str(&self) -> String {
        let a = self.slot(0);
        let b = self.slot(1);
        if a.priority >= b.priority && a.priority > 0 {
            "a".to_string()
        } else if b.priority > 0 {
            "b".to_string()
        } else {
            "none".to_string()
        }
    }
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn read_ab_data(misc_dev: &str) -> Result<AvbAbData, String> {
    let f = File::open(misc_dev).map_err(|e| format!("open {misc_dev}: {e}"))?;
    let mut raw = [0u8; 32];
    f.read_at(&mut raw, AVB_AB_OFFSET).map_err(|e| format!("read misc: {e}"))?;
    if &raw[0..4] != AVB_AB_MAGIC {
        return Err("Invalid AvbABData magic in misc".to_string());
    }
    let calc = crc32_ieee(&raw[..28]);
    let stored = u32::from_be_bytes([raw[28], raw[29], raw[30], raw[31]]);
    if calc != stored {
        return Err(format!("AvbABData CRC mismatch: calc=0x{calc:08x} stored=0x{stored:08x}"));
    }
    Ok(AvbAbData { raw })
}

fn find_misc_dev() -> Result<String, String> {
    if let Ok(text) = fs::read_to_string(STATE_JSON_PATH) {
        if let Ok(state) = serde_json::from_str::<RescueDeviceState>(&text) {
            if let Some(p) = state.partitions.iter().find(|p| p.name == "misc") {
                return Ok(format!("/dev/{}", p.dev_name));
            }
        }
    }
    Err("misc partition not found in rescue state".to_string())
}

fn cmd_slot_info() -> Result<(), String> {
    let misc = find_misc_dev()?;
    let ab = read_ab_data(&misc)?;
    let a = ab.slot(0);
    let b = ab.slot(1);
    println!("misc device: {misc}");
    println!("active slot: {}", ab.active_slot_str());
    println!("slot a: priority={} tries={} successful={}", a.priority, a.tries_remaining, a.successful_boot);
    println!("slot b: priority={} tries={} successful={}", b.priority, b.tries_remaining, b.successful_boot);
    Ok(())
}

fn cmd_switch_slot(target: &str) -> Result<(), String> {
    let target_idx = match target {
        "a" | "_a" => 0,
        "b" | "_b" => 1,
        _ => return Err("Usage: rescue-ctl switch-slot <a|b>".to_string()),
    };
    let misc = find_misc_dev()?;
    let mut ab = read_ab_data(&misc)?;
    let other_idx = 1 - target_idx;
    ab.set_slot(
        target_idx,
        SlotMeta {
            priority: 15,
            tries_remaining: 7,
            successful_boot: 0,
            reserved: 0,
        },
    );
    let mut other = ab.slot(other_idx);
    if other.priority >= 15 {
        other.priority = 14;
    }
    ab.set_slot(other_idx, other);
    ab.update_crc();

    let mut f = OpenOptions::new().write(true).open(&misc).map_err(|e| format!("open {misc} rw: {e}"))?;
    f.seek(SeekFrom::Start(AVB_AB_OFFSET)).map_err(|e| e.to_string())?;
    f.write_all(&ab.raw).map_err(|e| format!("write misc: {e}"))?;
    f.sync_all().map_err(|e| format!("fsync misc: {e}"))?;
    println!("Switched active boot slot to '{}'", if target_idx == 0 { "a" } else { "b" });
    Ok(())
}

#[repr(C)]
struct BlkpgPartition {
    start: i64,
    length: i64,
    pno: i32,
    devname: [u8; 64],
    volname: [u8; 64],
}

#[repr(C)]
struct BlkpgIoctlArg {
    op: i32,
    flags: i32,
    datalen: i32,
    data: *mut BlkpgPartition,
}

const BLKPG_IOCTL: u32 = 0x1269;
const BLKPG_ADD_PARTITION: i32 = 1;

fn parse_size_spec(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num_str, mult) = match s.as_bytes().last().copied()? {
        b'K' | b'k' => (&s[..s.len() - 1], 1024u64),
        b'M' | b'm' => (&s[..s.len() - 1], 1024u64 * 1024),
        b'G' | b'g' => (&s[..s.len() - 1], 1024u64 * 1024 * 1024),
        b'T' | b't' => (&s[..s.len() - 1], 1024u64 * 1024 * 1024 * 1024),
        _ => (s, 1u64),
    };
    let val = if let Some(hex) = num_str.strip_prefix("0x").or_else(|| num_str.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()?
    } else {
        num_str.parse::<u64>().ok()?
    };
    val.checked_mul(mult)
}

/// Parses a Rockchip/Linux cmdline `blkdevparts=` string for `target_disk` (e.g. `mmcblk0`).
/// Returns `(part_num, name, start_byte, size_bytes)`.
fn parse_blkdevparts(spec: &str, target_disk: &str, disk_size_bytes: u64) -> Vec<(u32, String, u64, u64)> {
    let mut result = Vec::new();
    let trimmed = spec.trim().strip_prefix("blkdevparts=").unwrap_or(spec.trim());
    let mut chosen_list = None;
    for dev_entry in trimmed.split(';') {
        let Some((dev, parts_str)) = dev_entry.split_once(':') else {
            continue;
        };
        let dev = dev.trim();
        if dev == target_disk {
            chosen_list = Some(parts_str.trim());
            break;
        }
        if chosen_list.is_none() && dev.starts_with("mmcblk") {
            chosen_list = Some(parts_str.trim());
        }
    }
    let Some(parts_str) = chosen_list else {
        return result;
    };

    let mut cur_offset = 0u64;
    let mut part_num = 0u32;
    for item in parts_str.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let Some((size_off_part, rest)) = item.split_once('(') else {
            continue;
        };
        let Some((name, _flags)) = rest.split_once(')') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }

        let (size_str, off_override) = match size_off_part.split_once('@') {
            Some((sz, off)) => (sz.trim(), parse_size_spec(off)),
            None => (size_off_part.trim(), None),
        };
        if let Some(off) = off_override {
            cur_offset = off;
        }
        let size_bytes = if size_str == "-" {
            disk_size_bytes.saturating_sub(cur_offset)
        } else if let Some(sz) = parse_size_spec(size_str) {
            sz
        } else {
            continue;
        };
        if size_bytes == 0 || cur_offset >= disk_size_bytes {
            continue;
        }
        let clamped_size = size_bytes.min(disk_size_bytes - cur_offset);
        part_num += 1;
        result.push((part_num, name.to_string(), cur_offset, clamped_size));
        cur_offset = cur_offset.saturating_add(clamped_size);
    }
    result
}

fn extract_blkdevparts_from_env_blob(blob: &[u8]) -> Option<String> {
    let needle = b"blkdevparts=";
    let mut start = 0usize;
    while start + needle.len() <= blob.len() {
        let Some(rel) = blob[start..].windows(needle.len()).position(|w| w == needle) else {
            break;
        };
        let pos = start + rel;
        // Prefer standalone `blkdevparts=...` env entry (preceded by NUL, whitespace, or start)
        let ok_prefix = pos == 0 || matches!(blob[pos - 1], 0 | b'\n' | b'\r' | b' ' | b'\t');
        if ok_prefix {
            let tail = &blob[pos..];
            let end = tail
                .iter()
                .position(|&b| b == 0 || b == b'\n' || b == b'\r' || b == b' ' || b == b'\t')
                .unwrap_or(tail.len());
            if let Ok(s) = std::str::from_utf8(&tail[..end]) {
                if s.contains(':') && s.contains('(') && s.contains(')') {
                    return Some(s.to_string());
                }
            }
        }
        start = pos + needle.len();
    }
    None
}

fn probe_uboot_env_blkdevparts(disk_dev: &str, disk_name: &str, disk_size_bytes: u64) -> Vec<PartitionInfo> {
    let Ok(disk_file) = OpenOptions::new().read(true).open(disk_dev) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; 64 * 1024];
    let n = disk_file.read_at(&mut buf, 0).unwrap_or(0);
    if n < 64 {
        return Vec::new();
    }
    let Some(spec) = extract_blkdevparts_from_env_blob(&buf[..n]) else {
        return Vec::new();
    };
    let parsed = parse_blkdevparts(&spec, disk_name, disk_size_bytes);
    if parsed.is_empty() {
        return Vec::new();
    }
    eprintln!("[rescue-ctl] Discovered U-Boot env blkdevparts ({} partitions)", parsed.len());

    let sys_disk = PathBuf::from("/sys/block").join(disk_name);
    let mut partitions = Vec::new();
    for (part_num, name, start_byte, size_bytes) in parsed {
        let mut part = BlkpgPartition {
            start: start_byte as i64,
            length: size_bytes as i64,
            pno: part_num as i32,
            devname: [0u8; 64],
            volname: [0u8; 64],
        };
        let nb = name.as_bytes();
        let copy_len = nb.len().min(63);
        part.volname[..copy_len].copy_from_slice(&nb[..copy_len]);
        let arg = BlkpgIoctlArg {
            op: BLKPG_ADD_PARTITION,
            flags: 0,
            datalen: std::mem::size_of::<BlkpgPartition>() as i32,
            data: &mut part as *mut BlkpgPartition,
        };
        let rc = unsafe { libc::ioctl(disk_file.as_raw_fd(), BLKPG_IOCTL as _, &arg) };
        if rc != 0 {
            eprintln!(
                "[rescue-ctl] WARN: BLKPG_ADD_PARTITION p{part_num} ({name}) failed: {}",
                std::io::Error::last_os_error()
            );
        }

        let pname = format!("{disk_name}p{part_num}");
        let ppath = sys_disk.join(&pname);
        for _ in 0..20 {
            if ppath.join("dev").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let dev_path = format!("/dev/{pname}");
        ensure_blk_node(&ppath, &dev_path);
        let fstype = detect_fs_magic(&dev_path);
        partitions.push(PartitionInfo {
            name,
            dev_name: pname,
            part_num,
            start_sector: start_byte / 512,
            sectors: size_bytes / 512,
            size_bytes,
            fstype,
            mount_point: None,
            mount_mode: None,
        });
    }
    partitions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mount_mode_config_and_cmdline() {
        assert_eq!(parse_mount_mode_str("rw"), Some(true));
        assert_eq!(parse_mount_mode_str("RW\n"), Some(true));
        assert_eq!(parse_mount_mode_str("ro"), Some(false));
        assert_eq!(parse_mount_mode_str(""), None);
        assert_eq!(parse_cmdline_mount_mode("console=ttyFIQ0 rescue.mount=rw"), Some(true));
        assert_eq!(parse_cmdline_mount_mode("console=ttyFIQ0 rescue.mount=ro"), Some(false));
        assert_eq!(parse_cmdline_mount_mode("console=ttyFIQ0"), None);
    }

    #[test]
    fn parses_rv1106_blkdevparts_from_uboot_env() {
        let env_blob = b"\x12\x34\x56\x78foo=bar\0blkdevparts=mmcblk0:32K(env),128K@32K(idblock),1M(uboot),64K(misc),384K(meta),32M@4M(boot_a),32M(boot_b),64M(recovery),1280M(rootfs_a),1280M(rootfs_b),256M(userdata),-(userdisk)\0sys_bootargs=root=/dev/mmcblk0p9\0";
        let spec = extract_blkdevparts_from_env_blob(env_blob).unwrap();
        let disk_size = 30_531_584u64 * 1024;
        let parts = parse_blkdevparts(&spec, "mmcblk0", disk_size);
        assert_eq!(parts.len(), 12);
        assert_eq!(parts[0], (1, "env".into(), 0, 32 * 1024));
        assert_eq!(parts[1], (2, "idblock".into(), 32 * 1024, 128 * 1024));
        assert_eq!(parts[5], (6, "boot_a".into(), 4 * 1024 * 1024, 32 * 1024 * 1024));
        assert_eq!(parts[11].0, 12);
        assert_eq!(parts[11].1, "userdisk");
        assert_eq!(parts[11].2 + parts[11].3, disk_size);
    }
}
