use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
fn set_unix_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_unix_mode(_path: &Path, _mode: u32) {}

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_NOTE: u32 = 4;
const PF_R: u32 = 4;

const DT_NULL: i64 = 0;
const DT_NEEDED: i64 = 1;
const DT_STRTAB: i64 = 5;
const DT_STRSZ: i64 = 10;
const DT_RPATH: i64 = 15;
const DT_RUNPATH: i64 = 29;

/// Mirrors Stock `JQuick::processArchLibs`: picks the best matching `libs/<arch>-<stem>` /
/// `libs/<stem>` / `libs/<arch>` subdirectory and flattens it directly into `libs/`.
pub fn process_arch_libs(
    stage_dir: &Path,
    arch: &str,
    plat_stems: &[String],
) -> Result<Option<String>, String> {
    let libs_dir = stage_dir.join("libs");
    if !libs_dir.is_dir() {
        return Ok(None);
    }

    let mut candidates: Vec<String> = Vec::new();
    for stem in plat_stems {
        candidates.push(format!("{arch}-{stem}"));
        candidates.push(stem.clone());
    }
    candidates.push(arch.to_string());
    if arch == "arm64" {
        candidates.push("arm64-v8a".to_string());
        candidates.push("aarch64".to_string());
    } else if arch == "arm" {
        candidates.push("armeabi-v7a".to_string());
        candidates.push("armeabi".to_string());
    }

    let mut chosen: Option<(String, PathBuf)> = None;
    for cand in candidates {
        let p = libs_dir.join(&cand);
        if p.is_dir() && dir_contains_so(&p) {
            chosen = Some((cand, p));
            break;
        }
    }

    let mut selected_name = None;
    if let Some((cand_name, cand_path)) = chosen {
        let temp_libs = stage_dir.join("__templibs");
        if temp_libs.exists() {
            fs::remove_dir_all(&temp_libs)
                .map_err(|e| format!("清理 __templibs 失败: {e}"))?;
        }
        fs::rename(&cand_path, &temp_libs)
            .map_err(|e| format!("[PMS]processArchLibs rename archLibs to temps failed: {e}"))?;
        fs::remove_dir_all(&libs_dir)
            .map_err(|e| format!("[PMS]processArchLibs remove old libs failed: {e}"))?;
        fs::rename(&temp_libs, &libs_dir)
            .map_err(|e| format!("[PMS]processArchLibs rename temps to libs failed: {e}"))?;
        selected_name = Some(cand_name);
    }

    // Ensure all top-level .so files in libs/ are executable (0755)
    if let Ok(rd) = fs::read_dir(&libs_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("so") {
                set_unix_mode(&p, 0o755);
            }
        }
    }

    Ok(selected_name)
}

fn dir_contains_so(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten().any(|e| {
                let p = e.path();
                p.is_file()
                    && e.file_name()
                        .to_string_lossy()
                        .contains(".so")
            })
        })
        .unwrap_or(false)
}

/// Mirrors Stock `chrpathSoFiles` + `patchelf_rpath_deps`: ensures any `.so` in `libs_host_dir`
/// that depends on sibling `.so` libraries carries `runtime_libs_dir` (or `$ORIGIN`) in its
/// `DT_RUNPATH` / `DT_RPATH` so Stock `libfalcon.so`'s `dlopen` resolves private dependencies.
pub fn patch_libs_rpath(libs_host_dir: &Path, runtime_libs_dir: &str) -> Result<usize, String> {
    if !libs_host_dir.is_dir() {
        return Ok(0);
    }
    let clean_rpath = if runtime_libs_dir.ends_with('/') {
        runtime_libs_dir.to_string()
    } else {
        format!("{runtime_libs_dir}/")
    };

    let mut siblings = HashSet::new();
    let mut so_paths = Vec::new();
    let rd = fs::read_dir(libs_host_dir)
        .map_err(|e| format!("读取 libs 目录 {} 失败: {e}", libs_host_dir.display()))?;
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.contains(".so") {
            siblings.insert(name);
            so_paths.push(p);
        }
    }
    if so_paths.is_empty() {
        return Ok(0);
    }

    let mut patched = 0usize;
    for path in so_paths {
        let self_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if data.len() < 64 || &data[0..4] != b"\x7fELF" {
            continue;
        }
        if data[4] != 2 || data[5] != 1 {
            // Only patch ELF64 little-endian (aarch64) in pure Rust
            continue;
        }
        match patch_elf64_le_rpath(data, &self_name, &siblings, &clean_rpath) {
            Ok(Some(new_bytes)) => {
                let tmp = path.with_extension("so.rpath.tmp");
                fs::write(&tmp, &new_bytes)
                    .map_err(|e| format!("写入修补后 SO {} 失败: {e}", tmp.display()))?;
                set_unix_mode(&tmp, 0o755);
                fs::rename(&tmp, &path)
                    .map_err(|e| format!("替换修补后 SO {} 失败: {e}", path.display()))?;
                patched += 1;
            }
            Ok(None) => {}
            Err(_e) => {
                // Non-fatal fallback: keep original .so untouched
            }
        }
    }
    Ok(patched)
}

fn rd_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn rd_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
fn rd_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}
fn rd_i64(b: &[u8], off: usize) -> i64 {
    i64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}
fn wr_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn wr_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
fn wr_i64(b: &mut [u8], off: usize, v: i64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn align_up(val: u64, align: u64) -> u64 {
    if align <= 1 {
        return val;
    }
    (val + align - 1) & !(align - 1)
}

#[derive(Clone, Copy)]
struct Phdr64 {
    idx: usize,
    p_type: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_filesz: u64,
    p_memsz: u64,
}

fn vaddr_to_off(phdrs: &[Phdr64], vaddr: u64) -> Option<usize> {
    for p in phdrs {
        if p.p_type == PT_LOAD && vaddr >= p.p_vaddr && vaddr < p.p_vaddr + p.p_filesz {
            return Some((p.p_offset + (vaddr - p.p_vaddr)) as usize);
        }
    }
    None
}

fn cstr_len_at(data: &[u8], off: usize) -> Option<usize> {
    if off >= data.len() {
        return None;
    }
    data[off..].iter().position(|&c| c == 0)
}

fn cstr_at(data: &[u8], off: usize) -> Option<String> {
    let len = cstr_len_at(data, off)?;
    std::str::from_utf8(&data[off..off + len])
        .ok()
        .map(|s| s.to_string())
}

pub(crate) fn patch_elf64_le_rpath(
    mut data: Vec<u8>,
    self_name: &str,
    siblings: &HashSet<String>,
    runtime_libs_dir: &str,
) -> Result<Option<Vec<u8>>, String> {
    if data.len() < 64 {
        return Ok(None);
    }
    let e_phoff = rd_u64(&data, 32) as usize;
    let e_shoff = rd_u64(&data, 40) as usize;
    let e_phentsize = rd_u16(&data, 54) as usize;
    let e_phnum = rd_u16(&data, 56) as usize;
    let e_shentsize = rd_u16(&data, 58) as usize;
    let e_shnum = rd_u16(&data, 60) as usize;

    if e_phentsize < 56 || e_phoff + e_phnum * e_phentsize > data.len() {
        return Ok(None);
    }

    let mut phdrs = Vec::with_capacity(e_phnum);
    let mut dyn_phdr: Option<Phdr64> = None;
    let mut note_phdr_idx: Option<usize> = None;
    let mut max_vaddr_end: u64 = 0;

    for i in 0..e_phnum {
        let base = e_phoff + i * e_phentsize;
        let p = Phdr64 {
            idx: i,
            p_type: rd_u32(&data, base),
            p_offset: rd_u64(&data, base + 8),
            p_vaddr: rd_u64(&data, base + 16),
            p_filesz: rd_u64(&data, base + 32),
            p_memsz: rd_u64(&data, base + 40),
        };
        if p.p_type == PT_LOAD {
            max_vaddr_end = max_vaddr_end.max(p.p_vaddr + p.p_memsz);
        } else if p.p_type == PT_DYNAMIC {
            dyn_phdr = Some(p);
        } else if p.p_type == PT_NOTE && note_phdr_idx.is_none() {
            note_phdr_idx = Some(i);
        }
        phdrs.push(p);
    }

    let Some(dyn_p) = dyn_phdr else {
        return Ok(None);
    };
    let dyn_off = dyn_p.p_offset as usize;
    let dyn_sz = dyn_p.p_filesz as usize;
    if dyn_off + dyn_sz > data.len() || dyn_sz < 16 {
        return Ok(None);
    }

    let mut entries: Vec<(i64, u64)> = Vec::new();
    let mut strtab_vaddr: Option<u64> = None;
    let mut strtab_sz: usize = 0;
    let mut existing_rpath_idx: Option<usize> = None;
    let mut existing_runpath_idx: Option<usize> = None;

    for pos in (dyn_off..dyn_off + dyn_sz).step_by(16) {
        if pos + 16 > data.len() {
            break;
        }
        let tag = rd_i64(&data, pos);
        let val = rd_u64(&data, pos + 8);
        if tag == DT_STRTAB {
            strtab_vaddr = Some(val);
        } else if tag == DT_STRSZ {
            strtab_sz = val as usize;
        } else if tag == DT_RPATH {
            existing_rpath_idx = Some(entries.len());
        } else if tag == DT_RUNPATH {
            existing_runpath_idx = Some(entries.len());
        }
        entries.push((tag, val));
        if tag == DT_NULL {
            break;
        }
    }

    let Some(str_va) = strtab_vaddr else {
        return Ok(None);
    };
    let Some(str_off) = vaddr_to_off(&phdrs, str_va) else {
        return Ok(None);
    };
    if strtab_sz == 0 || str_off + strtab_sz > data.len() {
        return Ok(None);
    }

    // Check if any DT_NEEDED matches a sibling .so in libs/
    let mut needs_sibling = false;
    for &(tag, val) in &entries {
        if tag == DT_NEEDED {
            if let Some(name) = cstr_at(&data, str_off + val as usize) {
                if name != self_name && siblings.contains(&name) {
                    needs_sibling = true;
                    break;
                }
            }
        }
    }
    if !needs_sibling {
        return Ok(None);
    }

    // Fast path: overwrite existing DT_RUNPATH / DT_RPATH string in place if it fits
    if let Some(idx) = existing_runpath_idx.or(existing_rpath_idx) {
        let off_in_strtab = entries[idx].1 as usize;
        if off_in_strtab < strtab_sz {
            let abs = str_off + off_in_strtab;
            if let Some(cur_len) = cstr_len_at(&data, abs) {
                let replacement = if cur_len >= runtime_libs_dir.len() {
                    Some(runtime_libs_dir)
                } else if cur_len >= "$ORIGIN".len() {
                    Some("$ORIGIN")
                } else {
                    None
                };
                if let Some(rep) = replacement {
                    let existing_str = cstr_at(&data, abs).unwrap_or_default();
                    if existing_str == rep {
                        return Ok(None);
                    }
                    let bytes = rep.as_bytes();
                    data[abs..abs + bytes.len()].copy_from_slice(bytes);
                    data[abs + bytes.len()] = 0;
                    // Zero trailing bytes of old string
                    for z in abs + bytes.len() + 1..abs + cur_len {
                        data[z] = 0;
                    }
                    return Ok(Some(data));
                }
            }
        }
    }

    // Full path: append a new PT_LOAD (reusing PT_NOTE phdr) containing extended .dynstr + .dynamic
    let Some(note_idx) = note_phdr_idx else {
        return Err("ELF 缺少可复用的 PT_NOTE 头，跳过 RUNPATH 注入".to_string());
    };

    let mut new_dynstr = data[str_off..str_off + strtab_sz].to_vec();
    let new_rpath_off = new_dynstr.len() as u64;
    new_dynstr.extend_from_slice(runtime_libs_dir.as_bytes());
    new_dynstr.push(0);

    // Build updated dynamic table
    let mut new_entries: Vec<(i64, u64)> = Vec::with_capacity(entries.len() + 2);
    let mut replaced_rpath = false;
    for (tag, val) in entries {
        if tag == DT_NULL {
            continue;
        }
        if tag == DT_STRSZ {
            new_entries.push((DT_STRSZ, new_dynstr.len() as u64));
        } else if tag == DT_RUNPATH || tag == DT_RPATH {
            if !replaced_rpath {
                new_entries.push((DT_RUNPATH, new_rpath_off));
                replaced_rpath = true;
            }
        } else {
            new_entries.push((tag, val));
        }
    }
    if !replaced_rpath {
        new_entries.push((DT_RUNPATH, new_rpath_off));
    }
    new_entries.push((DT_NULL, 0));

    let seg_align: u64 = 0x10000; // 64 KiB safe for 4K/16K/64K page sizes
    let new_seg_off = align_up(data.len() as u64, seg_align);
    let new_seg_vaddr = align_up(max_vaddr_end, seg_align);

    let dynstr_rel: u64 = 0;
    let dyn_rel: u64 = align_up(new_dynstr.len() as u64, 8);
    let new_dyn_bytes_len = (new_entries.len() * 16) as u64;
    let total_seg_len = dyn_rel + new_dyn_bytes_len;

    // Update DT_STRTAB to point at new_seg_vaddr + dynstr_rel
    for (tag, val) in &mut new_entries {
        if *tag == DT_STRTAB {
            *val = new_seg_vaddr + dynstr_rel;
        }
    }

    let mut new_dyn_bytes = vec![0u8; new_dyn_bytes_len as usize];
    for (i, &(tag, val)) in new_entries.iter().enumerate() {
        wr_i64(&mut new_dyn_bytes, i * 16, tag);
        wr_u64(&mut new_dyn_bytes, i * 16 + 8, val);
    }

    data.resize((new_seg_off + total_seg_len) as usize, 0);
    data[new_seg_off as usize..new_seg_off as usize + new_dynstr.len()].copy_from_slice(&new_dynstr);
    let dyn_abs_off = (new_seg_off + dyn_rel) as usize;
    data[dyn_abs_off..dyn_abs_off + new_dyn_bytes.len()].copy_from_slice(&new_dyn_bytes);

    let new_dyn_vaddr = new_seg_vaddr + dyn_rel;

    // Rewrite PT_NOTE -> PT_LOAD (PF_R)
    let note_base = e_phoff + note_idx * e_phentsize;
    wr_u32(&mut data, note_base, PT_LOAD);
    wr_u32(&mut data, note_base + 4, PF_R);
    wr_u64(&mut data, note_base + 8, new_seg_off);
    wr_u64(&mut data, note_base + 16, new_seg_vaddr);
    wr_u64(&mut data, note_base + 24, new_seg_vaddr);
    wr_u64(&mut data, note_base + 32, total_seg_len);
    wr_u64(&mut data, note_base + 40, total_seg_len);
    wr_u64(&mut data, note_base + 48, seg_align);

    // Update PT_DYNAMIC
    let dyn_ph_base = e_phoff + dyn_p.idx * e_phentsize;
    wr_u64(&mut data, dyn_ph_base + 8, new_seg_off + dyn_rel);
    wr_u64(&mut data, dyn_ph_base + 16, new_dyn_vaddr);
    wr_u64(&mut data, dyn_ph_base + 24, new_dyn_vaddr);
    wr_u64(&mut data, dyn_ph_base + 32, new_dyn_bytes_len);
    wr_u64(&mut data, dyn_ph_base + 40, new_dyn_bytes_len);

    // Keep section headers consistent for readelf / inspection tools
    if e_shoff > 0 && e_shentsize >= 64 && e_shoff + e_shnum * e_shentsize <= data.len() {
        for i in 0..e_shnum {
            let sb = e_shoff + i * e_shentsize;
            let sh_type = rd_u32(&data, sb + 4);
            let sh_addr = rd_u64(&data, sb + 16);
            let sh_offset = rd_u64(&data, sb + 24);
            if sh_type == 6 /* SHT_DYNAMIC */ && (sh_offset == dyn_p.p_offset || sh_addr == dyn_p.p_vaddr) {
                wr_u64(&mut data, sb + 16, new_dyn_vaddr);
                wr_u64(&mut data, sb + 24, new_seg_off + dyn_rel);
                wr_u64(&mut data, sb + 32, new_dyn_bytes_len);
            } else if sh_type == 3 /* SHT_STRTAB */ && (sh_offset == str_off as u64 || sh_addr == str_va) {
                wr_u64(&mut data, sb + 16, new_seg_vaddr + dynstr_rel);
                wr_u64(&mut data, sb + 24, new_seg_off + dynstr_rel);
                wr_u64(&mut data, sb + 32, new_dynstr.len() as u64);
            }
        }
    }

    Ok(Some(data))
}
