use crate::protocol::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Component, Path, PathBuf};

pub const STORAGE_FS_ID: u32 = 0x0001_0001;
pub const STORAGE_BACKUP_ID: u32 = 0x0002_0001;

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct ProbePartition {
    pub name: String,
    pub dev_name: String,
    pub part_num: u32,
    pub start_sector: u64,
    pub sectors: u64,
    pub size_bytes: u64,
    pub fstype: String,
    pub mount_point: Option<String>,
    pub mount_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeBootPart {
    pub dev_name: String,
    pub size_bytes: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct RescueDeviceState {
    pub soc_compatible: String,
    pub rescue_model: String,
    pub detected_board_model: Option<String>,
    pub detected_board_compatible: Vec<String>,
    pub serial_number: String,
    pub disk_dev: String,
    pub disk_name: String,
    pub disk_size_bytes: u64,
    pub boot_parts: Vec<ProbeBootPart>,
    pub partitions: Vec<ProbePartition>,
    pub active_slot: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupSliceEntry {
    pub path: String,
    pub source: String,
    pub offset: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct SavedFileMeta {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum ObjectBacking {
    RealDir {
        path: PathBuf,
        part_root: PathBuf,
        entry_path: PathBuf,
        force_ro: bool,
    },
    RealFile(PathBuf),
    SymlinkFile {
        link_path: PathBuf,
        target_path: PathBuf,
    },
    VirtualDir,
    VirtualBytes(Vec<u8>),
    BlockSlice {
        dev_path: PathBuf,
        offset: u64,
        len: u64,
    },
}

#[derive(Debug, Clone)]
pub struct MtpObject {
    pub handle: u32,
    pub storage_id: u32,
    pub parent: u32,
    pub name: String,
    pub format: u16,
    pub size: u64,
    pub read_only: bool,
    pub date_modified: String,
    pub backing: ObjectBacking,
}

#[allow(dead_code)]
pub struct PendingUpload {
    pub handle: u32,
    pub storage_id: u32,
    pub parent: u32,
    pub name: String,
    pub dest_path: PathBuf,
    pub parent_dir: PathBuf,
    pub expected_size: u64,
}

pub struct StorageManager {
    pub fs_root: PathBuf,
    pub logs_dir: Option<PathBuf>,
    pub friendly_name: String,
    pub serial: String,
    pub partition_order: Vec<String>,
    pub objects: HashMap<u32, MtpObject>,
    pub child_index: HashMap<(u32, String), u32>,
    pub deleted_meta: HashMap<PathBuf, SavedFileMeta>,
    pub next_handle: u32,
    pub pending_upload: Option<PendingUpload>,
    pub backup_logs_handle: Option<u32>,
}

impl StorageManager {
    pub fn new(fs_root: PathBuf, state_json: Option<&Path>) -> Self {
        let state = state_json
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<RescueDeviceState>(&s).ok());

        let logs_dir = state_json
            .and_then(|p| p.parent())
            .map(|p| p.join("device_logs"));

        let friendly_name = state
            .as_ref()
            .and_then(|s| s.detected_board_model.clone())
            .or_else(|| state.as_ref().map(|s| s.rescue_model.clone()))
            .unwrap_or_else(|| "Rockchip Rescue MTP".to_string());
        let serial = state
            .as_ref()
            .map(|s| s.serial_number.clone())
            .unwrap_or_else(|| "RK-RESCUE-0001".to_string());
        let partition_order = state
            .as_ref()
            .map(|s| s.partitions.iter().map(|p| p.name.clone()).collect())
            .unwrap_or_default();

        let mut mgr = Self {
            fs_root,
            logs_dir,
            friendly_name,
            serial,
            partition_order,
            objects: HashMap::new(),
            child_index: HashMap::new(),
            deleted_meta: HashMap::new(),
            next_handle: 1,
            pending_upload: None,
            backup_logs_handle: None,
        };

        mgr.init_virtual_backup_objects(state.as_ref());
        mgr.scan_root_partitions();
        mgr
    }

    fn alloc_handle(&mut self) -> u32 {
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        h
    }

    fn init_virtual_backup_objects(&mut self, state: Option<&RescueDeviceState>) {
        if let Some(ref ldir) = self.logs_dir.clone() {
            if ldir.is_dir() {
                let lh = self.alloc_handle();
                self.backup_logs_handle = Some(lh);
                self.objects.insert(
                    lh,
                    MtpObject {
                        handle: lh,
                        storage_id: STORAGE_BACKUP_ID,
                        parent: 0,
                        name: "00_Device_Logs".to_string(),
                        format: FMT_ASSOCIATION,
                        size: 0,
                        read_only: true,
                        date_modified: "20261203T000000".to_string(),
                        backing: ObjectBacking::RealDir {
                            path: ldir.clone(),
                            part_root: ldir.clone(),
                            entry_path: ldir.clone(),
                            force_ro: true,
                        },
                    },
                );
                self.scan_dir_children(lh);
            }
        }

        let Some(st) = state else { return };
        let mut manifest_entries = Vec::new();
        let disk_path = PathBuf::from(&st.disk_dev);

        // 1. 01_gpt_and_loader_4MB.img (first 4 MiB of eMMC)
        let head_len = st.disk_size_bytes.min(4 * 1024 * 1024);
        if head_len > 0 {
            self.add_virtual_slice(
                0,
                "01_gpt_and_loader_4MB.img",
                &disk_path,
                0,
                head_len,
                &mut manifest_entries,
            );
        }

        // 2. 02_bootchain_backup.img (everything up to system_a/system/rootfs)
        let bootchain_end_sec = st
            .partitions
            .iter()
            .find(|p| matches!(p.name.as_str(), "system_a" | "system" | "rootfs" | "super"))
            .map(|p| p.start_sector)
            .unwrap_or(262144); // fallback 128 MiB
        let bootchain_len = (bootchain_end_sec * 512).min(st.disk_size_bytes);
        if bootchain_len > head_len {
            self.add_virtual_slice(
                0,
                "02_bootchain_backup.img",
                &disk_path,
                0,
                bootchain_len,
                &mut manifest_entries,
            );
        }

        // 3. 03_firmware_without_userdisk.img (excludes trailing userdisk/data bulk partition if huge)
        let no_ud_end_sec = st
            .partitions
            .iter()
            .filter(|p| p.name != "userdisk")
            .map(|p| p.start_sector + p.sectors)
            .max()
            .unwrap_or(st.disk_size_bytes / 512);
        let no_ud_len = (no_ud_end_sec * 512).min(st.disk_size_bytes);
        if no_ud_len > 0 && no_ud_len < st.disk_size_bytes {
            self.add_virtual_slice(
                0,
                "03_firmware_without_userdisk.img",
                &disk_path,
                0,
                no_ud_len,
                &mut manifest_entries,
            );
        }

        // 4. 04_full_emmc_raw.img (full 1:1 eMMC raw image)
        if st.disk_size_bytes > 0 {
            self.add_virtual_slice(
                0,
                "04_full_emmc_raw.img",
                &disk_path,
                0,
                st.disk_size_bytes,
                &mut manifest_entries,
            );
        }

        // 5. Partitions/ folder with every GPT partition + mmcblkboot0/1
        let part_dir_h = self.alloc_handle();
        self.objects.insert(
            part_dir_h,
            MtpObject {
                handle: part_dir_h,
                storage_id: STORAGE_BACKUP_ID,
                parent: 0,
                name: "Partitions".to_string(),
                format: FMT_ASSOCIATION,
                size: 0,
                read_only: true,
                date_modified: "20261203T000000".to_string(),
                backing: ObjectBacking::VirtualDir,
            },
        );

        for p in &st.partitions {
            let pdev = PathBuf::from(format!("/dev/{}", p.dev_name));
            let fname = format!("{}.img", p.name);
            self.add_virtual_slice(
                part_dir_h,
                &fname,
                &pdev,
                0,
                p.size_bytes,
                &mut manifest_entries,
            );
        }

        for bp in &st.boot_parts {
            let pdev = PathBuf::from(format!("/dev/{}", bp.dev_name));
            let fname = format!("{}.img", bp.dev_name);
            self.add_virtual_slice(
                part_dir_h,
                &fname,
                &pdev,
                0,
                bp.size_bytes,
                &mut manifest_entries,
            );
        }

        // 6. 00_backup_manifest.json
        let manifest_json = serde_json::to_vec_pretty(&manifest_entries).unwrap_or_default();
        let mh = self.alloc_handle();
        self.objects.insert(
            mh,
            MtpObject {
                handle: mh,
                storage_id: STORAGE_BACKUP_ID,
                parent: 0,
                name: "00_backup_manifest.json".to_string(),
                format: FMT_TEXT,
                size: manifest_json.len() as u64,
                read_only: true,
                date_modified: "20261203T000000".to_string(),
                backing: ObjectBacking::VirtualBytes(manifest_json),
            },
        );
    }

    fn add_virtual_slice(
        &mut self,
        parent: u32,
        name: &str,
        dev_path: &Path,
        offset: u64,
        len: u64,
        manifest: &mut Vec<BackupSliceEntry>,
    ) {
        let h = self.alloc_handle();
        let prefix = if parent == 0 { "" } else { "Partitions/" };
        manifest.push(BackupSliceEntry {
            path: format!("{prefix}{name}"),
            source: dev_path.display().to_string(),
            offset,
            size_bytes: len,
        });
        self.objects.insert(
            h,
            MtpObject {
                handle: h,
                storage_id: STORAGE_BACKUP_ID,
                parent,
                name: name.to_string(),
                format: FMT_UNDEFINED,
                size: len,
                read_only: true,
                date_modified: "20261203T000000".to_string(),
                backing: ObjectBacking::BlockSlice {
                    dev_path: dev_path.to_path_buf(),
                    offset,
                    len,
                },
            },
        );
    }

    /// Scans `self.fs_root` so ONLY partition directories are exposed in the root of Storage 1.
    pub fn scan_root_partitions(&mut self) {
        let root = self.fs_root.clone();
        let Ok(entries) = fs::read_dir(&root) else { return };
        let mut raw_dirs: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if !meta.file_type().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            raw_dirs.push((name, path, meta));
        }

        // Sort partitions in GPT order if known, otherwise alphabetically
        let order_map: HashMap<&str, usize> = self
            .partition_order
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect();
        raw_dirs.sort_by(|a, b| {
            let oa = order_map.get(a.0.as_str()).copied().unwrap_or(usize::MAX);
            let ob = order_map.get(b.0.as_str()).copied().unwrap_or(usize::MAX);
            oa.cmp(&ob).then_with(|| a.0.cmp(&b.0))
        });

        let mut seen_names = HashSet::new();
        for (name, path, meta) in raw_dirs {
            seen_names.insert(name.clone());
            let mtime = format_mtime(meta.mtime());
            let ro = is_path_read_only(&path);
            let key = (0u32, name.clone());
            if let Some(&existing_h) = self.child_index.get(&key) {
                if let Some(obj) = self.objects.get_mut(&existing_h) {
                    obj.date_modified = mtime;
                    obj.read_only = ro;
                }
            } else {
                let h = self.alloc_handle();
                self.child_index.insert(key, h);
                self.objects.insert(
                    h,
                    MtpObject {
                        handle: h,
                        storage_id: STORAGE_FS_ID,
                        parent: 0,
                        name,
                        format: FMT_ASSOCIATION,
                        size: 0,
                        read_only: ro,
                        date_modified: mtime,
                        backing: ObjectBacking::RealDir {
                            path: path.clone(),
                            part_root: path.clone(),
                            entry_path: path,
                            force_ro: false,
                        },
                    },
                );
            }
        }

        let stale: Vec<u32> = self
            .objects
            .values()
            .filter(|o| o.storage_id == STORAGE_FS_ID && o.parent == 0 && !seen_names.contains(&o.name))
            .map(|o| o.handle)
            .collect();
        for h in stale {
            self.remove_handle_recursive(h);
        }
    }

    /// Scans immediate children of a single `RealDir` object on demand (never crawls recursively).
    pub fn scan_dir_children(&mut self, parent_handle: u32) {
        let Some(parent_obj) = self.objects.get(&parent_handle).cloned() else {
            return;
        };
        let ObjectBacking::RealDir {
            path: dir_path,
            part_root,
            force_ro,
            ..
        } = parent_obj.backing
        else {
            return;
        };
        let storage_id = parent_obj.storage_id;
        let fs_ro = force_ro || is_path_read_only(&dir_path);

        let Ok(entries) = fs::read_dir(&dir_path) else { return };
        let mut raw_entries: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(lmeta) = fs::symlink_metadata(&path) else { continue };
            let name = entry.file_name().to_string_lossy().to_string();
            raw_entries.push((name, path, lmeta));
        }
        raw_entries.sort_by(|a, b| a.0.cmp(&b.0));

        let mut seen_names = HashSet::new();
        for (name, path, lmeta) in raw_entries {
            let ft = lmeta.file_type();
            let (format, size, read_only, mtime, backing) = if ft.is_dir() {
                (
                    FMT_ASSOCIATION,
                    0u64,
                    fs_ro,
                    format_mtime(lmeta.mtime()),
                    ObjectBacking::RealDir {
                        path: path.clone(),
                        part_root: part_root.clone(),
                        entry_path: path,
                        force_ro,
                    },
                )
            } else if ft.is_file() {
                (
                    FMT_UNDEFINED,
                    lmeta.len(),
                    fs_ro,
                    format_mtime(lmeta.mtime()),
                    ObjectBacking::RealFile(path),
                )
            } else if ft.is_symlink() {
                let Some((resolved, tmeta)) = resolve_symlink_in_partition(&path, &part_root) else {
                    continue;
                };
                if tmeta.file_type().is_dir() {
                    (
                        FMT_ASSOCIATION,
                        0u64,
                        fs_ro,
                        format_mtime(tmeta.mtime()),
                        ObjectBacking::RealDir {
                            path: resolved,
                            part_root: part_root.clone(),
                            entry_path: path,
                            force_ro,
                        },
                    )
                } else if tmeta.file_type().is_file() {
                    (
                        FMT_UNDEFINED,
                        tmeta.len(),
                        true, // Protect symlink targets from accidental replacement via MTP delete+upload
                        format_mtime(tmeta.mtime()),
                        ObjectBacking::SymlinkFile {
                            link_path: path,
                            target_path: resolved,
                        },
                    )
                } else {
                    continue;
                }
            } else {
                // Skip FIFOs, sockets, and device nodes
                continue;
            };

            seen_names.insert(name.clone());
            let key = (parent_handle, name.clone());
            if let Some(&existing_h) = self.child_index.get(&key) {
                if let Some(obj) = self.objects.get_mut(&existing_h) {
                    obj.format = format;
                    obj.size = size;
                    obj.read_only = read_only;
                    obj.date_modified = mtime;
                    obj.backing = backing;
                }
            } else {
                let h = self.alloc_handle();
                self.child_index.insert(key, h);
                self.objects.insert(
                    h,
                    MtpObject {
                        handle: h,
                        storage_id,
                        parent: parent_handle,
                        name,
                        format,
                        size,
                        read_only,
                        date_modified: mtime,
                        backing,
                    },
                );
            }
        }

        let stale: Vec<u32> = self
            .objects
            .values()
            .filter(|o| o.storage_id == storage_id && o.parent == parent_handle && !seen_names.contains(&o.name))
            .map(|o| o.handle)
            .collect();
        for h in stale {
            self.remove_handle_recursive(h);
        }
    }

    fn remove_handle_recursive(&mut self, handle: u32) {
        let kids: Vec<u32> = self
            .objects
            .values()
            .filter(|o| o.parent == handle)
            .map(|o| o.handle)
            .collect();
        for k in kids {
            self.remove_handle_recursive(k);
        }
        if let Some(obj) = self.objects.remove(&handle) {
            self.child_index.remove(&(obj.parent, obj.name));
        }
    }

    fn refresh_single_object(&mut self, handle: u32) {
        let Some(obj) = self.objects.get(&handle).cloned() else { return };
        match obj.backing {
            ObjectBacking::RealFile(ref p) => {
                if let Ok(m) = fs::symlink_metadata(p) {
                    let ro = is_path_read_only(p);
                    if let Some(mut_obj) = self.objects.get_mut(&handle) {
                        mut_obj.size = m.len();
                        mut_obj.date_modified = format_mtime(m.mtime());
                        mut_obj.read_only = ro;
                    }
                }
            }
            ObjectBacking::SymlinkFile { ref target_path, .. } => {
                if let Ok(m) = fs::metadata(target_path) {
                    if let Some(mut_obj) = self.objects.get_mut(&handle) {
                        mut_obj.size = m.len();
                        mut_obj.date_modified = format_mtime(m.mtime());
                    }
                }
            }
            ObjectBacking::RealDir { ref path, force_ro, .. } => {
                let ro = force_ro || is_path_read_only(path);
                if let Some(mut_obj) = self.objects.get_mut(&handle) {
                    mut_obj.read_only = ro;
                }
            }
            _ => {}
        }
    }

    pub fn refresh_for_parent(&mut self, storage_id: u32, parent_handle: u32) {
        if parent_handle == 0xFFFF_FFFF || parent_handle == 0 {
            // Ensure dynamic 00_Device_Logs folder appears if created after startup
            if self.backup_logs_handle.is_none() {
                if let Some(ref ldir) = self.logs_dir.clone() {
                    if ldir.is_dir() {
                        let lh = self.alloc_handle();
                        self.backup_logs_handle = Some(lh);
                        self.objects.insert(
                            lh,
                            MtpObject {
                                handle: lh,
                                storage_id: STORAGE_BACKUP_ID,
                                parent: 0,
                                name: "00_Device_Logs".to_string(),
                                format: FMT_ASSOCIATION,
                                size: 0,
                                read_only: true,
                                date_modified: "20261203T000000".to_string(),
                                backing: ObjectBacking::RealDir {
                                    path: ldir.clone(),
                                    part_root: ldir.clone(),
                                    entry_path: ldir.clone(),
                                    force_ro: true,
                                },
                            },
                        );
                    }
                }
            }
            if storage_id == STORAGE_FS_ID || storage_id == 0xFFFF_FFFF {
                self.scan_root_partitions();
            }
            if parent_handle == 0 && (storage_id == STORAGE_BACKUP_ID || storage_id == 0xFFFF_FFFF) {
                if let Some(lh) = self.backup_logs_handle {
                    self.scan_dir_children(lh);
                }
            }
        } else {
            self.scan_dir_children(parent_handle);
        }
    }

    /// MTP 1.1 `GetObjectHandles` / `GetNumObjects`:
    /// - `parent == 0xFFFFFFFF` (`LIBMTP_FILES_AND_FOLDERS_ROOT`): ONLY root-level objects (`o.parent == 0`)
    /// - `parent == 0x00000000` (`PTP_GOH_ALL_ASSOCS`): all objects on the storage
    /// - `parent == H`: immediate children of folder `H` (`o.parent == H`)
    pub fn get_handles(&mut self, storage_id: u32, format: u32, parent: u32) -> Vec<u32> {
        self.refresh_for_parent(storage_id, parent);
        let mut handles: Vec<u32> = self
            .objects
            .values()
            .filter(|o| storage_id == 0xFFFF_FFFF || o.storage_id == storage_id)
            .filter(|o| format == 0 || o.format as u32 == format)
            .filter(|o| {
                if parent == 0xFFFF_FFFF {
                    o.parent == 0
                } else if parent == 0 {
                    true
                } else {
                    o.parent == parent
                }
            })
            .map(|o| o.handle)
            .collect();
        handles.sort_unstable();
        handles
    }

    pub fn get_storage_ids(&self) -> Vec<u32> {
        let has_backup = self.objects.values().any(|o| o.storage_id == STORAGE_BACKUP_ID);
        if has_backup {
            vec![STORAGE_FS_ID, STORAGE_BACKUP_ID]
        } else {
            vec![STORAGE_FS_ID]
        }
    }

    fn compute_partitions_capacity(&self) -> (u64, u64) {
        let root_dev = fs::symlink_metadata(&self.fs_root).map(|m| m.dev()).ok();
        let mut seen_devs = HashSet::new();
        let mut total_sum = 0u64;
        let mut free_sum = 0u64;

        if let Ok(entries) = fs::read_dir(&self.fs_root) {
            for entry in entries.flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else { continue };
                if !meta.file_type().is_dir() {
                    continue;
                }
                let dev = meta.dev();
                if Some(dev) == root_dev {
                    continue;
                }
                if seen_devs.insert(dev) {
                    if let Some((t, f)) = statvfs_bytes(&p) {
                        total_sum = total_sum.saturating_add(t);
                        free_sum = free_sum.saturating_add(f);
                    }
                }
            }
        }

        if total_sum > 0 {
            (total_sum, free_sum)
        } else {
            statvfs_bytes(&self.fs_root)
                .filter(|&(t, _)| t > 0)
                .unwrap_or((16 * 1024 * 1024 * 1024, 4 * 1024 * 1024 * 1024))
        }
    }

    pub fn build_storage_info(&self, storage_id: u32) -> Option<Vec<u8>> {
        let mut w = MtpWriter::new();
        match storage_id {
            STORAGE_FS_ID => {
                let (total, free) = self.compute_partitions_capacity();
                w.u16(0x0003); // Fixed RAM/Flash
                w.u16(0x0002); // Generic Hierarchical
                w.u16(0x0000); // Read-Write
                w.u64(total);
                w.u64(free);
                w.u32(0xFFFF_FFFF);
                w.mtp_str("Partitions");
                w.mtp_str("RESCUE-PARTS");
                Some(w.buf)
            }
            STORAGE_BACKUP_ID => {
                let total: u64 = self
                    .objects
                    .values()
                    .filter(|o| o.storage_id == STORAGE_BACKUP_ID)
                    .map(|o| o.size)
                    .sum();
                w.u16(0x0003); // Fixed
                w.u16(0x0002); // Generic Hierarchical
                w.u16(0x0001); // Read-Only
                w.u64(total);
                w.u64(0);
                w.u32(0xFFFF_FFFF);
                w.mtp_str("Firmware Backup & Logs (Read-Only)");
                w.mtp_str("RESCUE-BAK");
                Some(w.buf)
            }
            _ => None,
        }
    }

    pub fn build_object_info(&mut self, handle: u32) -> Option<Vec<u8>> {
        self.refresh_single_object(handle);
        let o = self.objects.get(&handle)?;
        let mut w = MtpWriter::new();
        w.u32(o.storage_id);
        w.u16(o.format);
        w.u16(if o.read_only { 0x0001 } else { 0x0000 });
        w.u32(o.size.min(0xFFFF_FFFF) as u32);
        w.u16(0); // ThumbFormat
        w.u32(0); // ThumbCompressedSize
        w.u32(0); // ThumbPixWidth
        w.u32(0); // ThumbPixHeight
        w.u32(0); // ImagePixWidth
        w.u32(0); // ImagePixHeight
        w.u32(0); // ImageBitDepth
        w.u32(o.parent);
        w.u16(if o.format == FMT_ASSOCIATION { 1 } else { 0 }); // AssociationType
        w.u32(0); // AssociationDesc
        w.u32(0); // SequenceNumber
        w.mtp_str(&o.name);
        w.mtp_str(&o.date_modified); // DateCreated
        w.mtp_str(&o.date_modified); // DateModified
        w.mtp_str(""); // Keywords
        Some(w.buf)
    }

    pub fn build_object_prop_value(&mut self, handle: u32, prop: u16) -> Result<Vec<u8>, u16> {
        self.refresh_single_object(handle);
        let o = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?;
        let mut w = MtpWriter::new();
        match prop {
            PROP_STORAGE_ID => w.u32(o.storage_id),
            PROP_OBJECT_FORMAT => w.u16(o.format),
            PROP_PROTECTION_STATUS => w.u16(if o.read_only { 1 } else { 0 }),
            PROP_OBJECT_SIZE => w.u64(o.size),
            PROP_OBJECT_FILE_NAME | PROP_NAME => w.mtp_str(&o.name),
            PROP_DATE_MODIFIED => w.mtp_str(&o.date_modified),
            PROP_PARENT_OBJECT => w.u32(o.parent),
            PROP_PERSISTENT_UID => w.u128(((o.storage_id as u128) << 64) | (o.handle as u128)),
            _ => return Err(RESP_OBJECT_PROP_NOT_SUPPORTED),
        }
        Ok(w.buf)
    }

    pub fn build_object_prop_list(
        &mut self,
        handle: u32,
        format: u32,
        prop_code: u32,
        _group: u32,
        depth: u32,
    ) -> Result<Vec<u8>, u16> {
        let handles: Vec<u32> = if handle == 0xFFFF_FFFF {
            // Root-level objects only (never dump recursive partition trees)
            self.get_handles(0xFFFF_FFFF, format, 0xFFFF_FFFF)
        } else if handle == 0 {
            if depth == 0 {
                vec![]
            } else {
                self.get_handles(0xFFFF_FFFF, format, 0xFFFF_FFFF)
            }
        } else {
            if !self.objects.contains_key(&handle) {
                return Err(RESP_INVALID_OBJECT_HANDLE);
            }
            self.refresh_single_object(handle);
            let mut list = vec![handle];
            if depth > 0 {
                let kids = self.get_handles(0xFFFF_FFFF, format, handle);
                list.extend(kids);
            }
            list
        };

        let props: Vec<u16> = if prop_code == 0 || prop_code == 0xFFFF_FFFF {
            ALL_OBJECT_PROPS.to_vec()
        } else {
            let p = prop_code as u16;
            if !ALL_OBJECT_PROPS.contains(&p) {
                return Err(RESP_OBJECT_PROP_NOT_SUPPORTED);
            }
            vec![p]
        };

        let mut w = MtpWriter::new();
        w.u32((handles.len() * props.len()) as u32);
        for h in handles {
            let Some(o) = self.objects.get(&h) else { continue };
            for &prop in &props {
                w.u32(o.handle);
                w.u16(prop);
                match prop {
                    PROP_STORAGE_ID => {
                        w.u16(TYPE_UINT32);
                        w.u32(o.storage_id);
                    }
                    PROP_OBJECT_FORMAT => {
                        w.u16(TYPE_UINT16);
                        w.u16(o.format);
                    }
                    PROP_PROTECTION_STATUS => {
                        w.u16(TYPE_UINT16);
                        w.u16(if o.read_only { 1 } else { 0 });
                    }
                    PROP_OBJECT_SIZE => {
                        w.u16(TYPE_UINT64);
                        w.u64(o.size);
                    }
                    PROP_OBJECT_FILE_NAME | PROP_NAME => {
                        w.u16(TYPE_STR);
                        w.mtp_str(&o.name);
                    }
                    PROP_DATE_MODIFIED => {
                        w.u16(TYPE_STR);
                        w.mtp_str(&o.date_modified);
                    }
                    PROP_PARENT_OBJECT => {
                        w.u16(TYPE_UINT32);
                        w.u32(o.parent);
                    }
                    PROP_PERSISTENT_UID => {
                        w.u16(TYPE_UINT128);
                        w.u128(((o.storage_id as u128) << 64) | (o.handle as u128));
                    }
                    _ => {}
                }
            }
        }
        Ok(w.buf)
    }

    fn record_saved_meta(&mut self, path: &Path) {
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_file() {
                if self.deleted_meta.len() > 256 {
                    self.deleted_meta.clear();
                }
                self.deleted_meta.insert(
                    path.to_path_buf(),
                    SavedFileMeta {
                        mode: meta.mode() & 0o7777,
                        uid: meta.uid(),
                        gid: meta.gid(),
                    },
                );
            }
        }
    }

    pub fn prepare_upload(&mut self, storage_id: u32, parent: u32, info_data: &[u8]) -> Result<(u32, u32, u32), u16> {
        if storage_id == STORAGE_BACKUP_ID {
            return Err(RESP_STORE_READ_ONLY);
        }
        if storage_id != STORAGE_FS_ID && storage_id != 0 && storage_id != 0xFFFF_FFFF {
            return Err(RESP_INVALID_STORAGE_ID);
        }
        // Disallow creating loose files/folders in Storage 1 root outside any partition folder
        if parent == 0 || parent == 0xFFFF_FFFF {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        if info_data.len() < 53 {
            return Err(RESP_NO_VALID_OBJECT_INFO);
        }
        let format = u16::from_le_bytes([info_data[4], info_data[5]]);
        let size = u32::from_le_bytes([info_data[8], info_data[9], info_data[10], info_data[11]]) as u64;
        let (name, _) = parse_mtp_str(&info_data[52..]).ok_or(RESP_NO_VALID_OBJECT_INFO)?;
        if name.is_empty() || name.contains('/') || name.contains('\0') || name == "." || name == ".." {
            return Err(RESP_INVALID_PARAMETER);
        }

        let (parent_dir, part_root, parent_storage, force_ro) = match self.objects.get(&parent) {
            Some(MtpObject {
                storage_id: sid,
                backing:
                    ObjectBacking::RealDir {
                        path,
                        part_root,
                        force_ro,
                        ..
                    },
                ..
            }) => (path.clone(), part_root.clone(), *sid, *force_ro),
            _ => return Err(RESP_INVALID_OBJECT_HANDLE),
        };

        if parent_storage == STORAGE_BACKUP_ID || force_ro || is_path_read_only(&parent_dir) {
            return Err(RESP_STORE_READ_ONLY);
        }

        let dest = parent_dir.join(&name);
        if format == FMT_ASSOCIATION {
            fs::create_dir_all(&dest).map_err(|_| RESP_ACCESS_DENIED)?;
            sync_dir(&parent_dir);
            let mtime = fs::symlink_metadata(&dest)
                .map(|m| format_mtime(m.mtime()))
                .unwrap_or_else(|_| "20261203T000000".to_string());
            let key = (parent, name.clone());
            let h = if let Some(&existing_h) = self.child_index.get(&key) {
                if let Some(obj) = self.objects.get_mut(&existing_h) {
                    obj.format = FMT_ASSOCIATION;
                    obj.size = 0;
                    obj.read_only = false;
                    obj.date_modified = mtime;
                    obj.backing = ObjectBacking::RealDir {
                        path: dest.clone(),
                        part_root,
                        entry_path: dest,
                        force_ro: false,
                    };
                }
                existing_h
            } else {
                let h = self.alloc_handle();
                self.child_index.insert(key, h);
                self.objects.insert(
                    h,
                    MtpObject {
                        handle: h,
                        storage_id: STORAGE_FS_ID,
                        parent,
                        name,
                        format: FMT_ASSOCIATION,
                        size: 0,
                        read_only: false,
                        date_modified: mtime,
                        backing: ObjectBacking::RealDir {
                            path: dest.clone(),
                            part_root,
                            entry_path: dest,
                            force_ro: false,
                        },
                    },
                );
                h
            };
            return Ok((STORAGE_FS_ID, parent, h));
        }

        // Reject overwriting a directory or symlink with a plain file
        if let Ok(existing_meta) = fs::symlink_metadata(&dest) {
            if existing_meta.file_type().is_dir() || existing_meta.file_type().is_symlink() {
                return Err(RESP_OBJECT_WRITE_PROTECTED);
            }
            if !self.deleted_meta.contains_key(&dest) {
                self.record_saved_meta(&dest);
            }
        }

        // Remove any existing handle at (parent, name) so overwrites never produce duplicate handles
        if let Some(&old_h) = self.child_index.get(&(parent, name.clone())) {
            self.remove_handle_recursive(old_h);
        }

        // Create empty file immediately so handle exists, then SendObject streams payload into it
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&dest)
            .map_err(|_| RESP_ACCESS_DENIED)?;
        drop(f);
        if let Some(&saved) = self.deleted_meta.get(&dest) {
            apply_saved_meta(&dest, saved);
        }

        let mtime = fs::symlink_metadata(&dest)
            .map(|m| format_mtime(m.mtime()))
            .unwrap_or_else(|_| "20261203T000000".to_string());
        let h = self.alloc_handle();
        self.child_index.insert((parent, name.clone()), h);
        self.objects.insert(
            h,
            MtpObject {
                handle: h,
                storage_id: STORAGE_FS_ID,
                parent,
                name: name.clone(),
                format,
                size: 0,
                read_only: false,
                date_modified: mtime,
                backing: ObjectBacking::RealFile(dest.clone()),
            },
        );
        self.pending_upload = Some(PendingUpload {
            handle: h,
            storage_id: STORAGE_FS_ID,
            parent,
            name,
            dest_path: dest,
            parent_dir,
            expected_size: size,
        });
        Ok((STORAGE_FS_ID, parent, h))
    }

    pub fn stream_pending_upload<R: Read>(&mut self, reader: &mut R, payload_len: Option<u64>) -> Result<(), u16> {
        let pending = self.pending_upload.take().ok_or(RESP_NO_VALID_OBJECT_INFO)?;
        let mut f = OpenOptions::new()
            .write(true)
            .truncate(true)
            .create(true)
            .open(&pending.dest_path)
            .map_err(|_| RESP_ACCESS_DENIED)?;

        let mut buf = vec![0u8; 262_144];
        let mut written = 0u64;
        match payload_len {
            Some(expected) => {
                while written < expected {
                    let want = (expected - written).min(buf.len() as u64) as usize;
                    let m = match reader.read(&mut buf[..want]) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return Err(RESP_GENERAL_ERROR),
                    };
                    f.write_all(&buf[..m]).map_err(|_| RESP_STORE_FULL)?;
                    written += m as u64;
                }
            }
            None => {
                let target = if pending.expected_size < 0xFFFF_FFFF {
                    Some(pending.expected_size)
                } else {
                    None
                };
                loop {
                    if let Some(t) = target {
                        if written >= t {
                            break;
                        }
                    }
                    let m = match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return Err(RESP_GENERAL_ERROR),
                    };
                    f.write_all(&buf[..m]).map_err(|_| RESP_STORE_FULL)?;
                    written += m as u64;
                    if m < 512 || m % 512 != 0 {
                        break;
                    }
                }
            }
        }

        if let Some(saved) = self.deleted_meta.remove(&pending.dest_path) {
            apply_saved_meta(&pending.dest_path, saved);
        }
        let _ = f.sync_all();
        drop(f);
        sync_dir(&pending.parent_dir);

        let mtime = fs::symlink_metadata(&pending.dest_path)
            .map(|m| format_mtime(m.mtime()))
            .unwrap_or_else(|_| "20261203T000000".to_string());
        if let Some(obj) = self.objects.get_mut(&pending.handle) {
            obj.size = written;
            obj.date_modified = mtime;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn write_pending_upload(&mut self, mut data: &[u8]) -> Result<(), u16> {
        let len = data.len() as u64;
        self.stream_pending_upload(&mut data, Some(len))
    }

    pub fn begin_edit_object(&mut self, handle: u32) -> Result<(), u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?;
        if obj.read_only || obj.storage_id == STORAGE_BACKUP_ID {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        match &obj.backing {
            ObjectBacking::RealFile(p) => {
                if is_path_read_only(p) {
                    return Err(RESP_STORE_READ_ONLY);
                }
                Ok(())
            }
            _ => Err(RESP_OBJECT_WRITE_PROTECTED),
        }
    }

    pub fn write_partial_object(&mut self, handle: u32, offset: u64, data: &[u8]) -> Result<u32, u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?.clone();
        if obj.read_only || obj.storage_id == STORAGE_BACKUP_ID {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        let ObjectBacking::RealFile(ref p) = obj.backing else {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        };
        if is_path_read_only(p) {
            return Err(RESP_STORE_READ_ONLY);
        }
        let f = OpenOptions::new()
            .write(true)
            .open(p)
            .map_err(|_| RESP_ACCESS_DENIED)?;
        write_all_at(&f, data, offset).map_err(|_| RESP_STORE_FULL)?;
        let new_end = offset.saturating_add(data.len() as u64);
        if let Some(mut_obj) = self.objects.get_mut(&handle) {
            mut_obj.size = mut_obj.size.max(new_end);
        }
        Ok(data.len() as u32)
    }

    pub fn truncate_object(&mut self, handle: u32, new_size: u64) -> Result<(), u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?.clone();
        if obj.read_only || obj.storage_id == STORAGE_BACKUP_ID {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        let ObjectBacking::RealFile(ref p) = obj.backing else {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        };
        if is_path_read_only(p) {
            return Err(RESP_STORE_READ_ONLY);
        }
        let f = OpenOptions::new()
            .write(true)
            .open(p)
            .map_err(|_| RESP_ACCESS_DENIED)?;
        f.set_len(new_size).map_err(|_| RESP_ACCESS_DENIED)?;
        if let Some(mut_obj) = self.objects.get_mut(&handle) {
            mut_obj.size = new_size;
        }
        Ok(())
    }

    pub fn end_edit_object(&mut self, handle: u32) -> Result<(), u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?.clone();
        if let ObjectBacking::RealFile(ref p) = obj.backing {
            if let Ok(f) = OpenOptions::new().write(true).open(p) {
                let _ = f.sync_all();
            }
            if let Some(parent_dir) = p.parent() {
                sync_dir(parent_dir);
            }
        }
        self.refresh_single_object(handle);
        Ok(())
    }

    pub fn delete_object(&mut self, handle: u32) -> Result<(), u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?.clone();
        // Never allow deleting Backup objects or top-level partition mountpoint folders (parent == 0)
        if obj.read_only || obj.storage_id == STORAGE_BACKUP_ID || obj.parent == 0 {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        match &obj.backing {
            ObjectBacking::RealFile(p) => {
                if is_path_read_only(p) {
                    return Err(RESP_STORE_READ_ONLY);
                }
                self.record_saved_meta(p);
                let parent_dir = p.parent().map(|d| d.to_path_buf());
                fs::remove_file(p).map_err(|_| RESP_ACCESS_DENIED)?;
                if let Some(d) = parent_dir {
                    sync_dir(&d);
                }
            }
            ObjectBacking::RealDir {
                path,
                entry_path,
                force_ro,
                ..
            } => {
                if *force_ro || is_path_read_only(entry_path) {
                    return Err(RESP_STORE_READ_ONLY);
                }
                let parent_dir = entry_path.parent().map(|d| d.to_path_buf());
                let is_link = fs::symlink_metadata(entry_path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if is_link {
                    fs::remove_file(entry_path).map_err(|_| RESP_ACCESS_DENIED)?;
                } else {
                    fs::remove_dir_all(path).map_err(|_| RESP_ACCESS_DENIED)?;
                }
                if let Some(d) = parent_dir {
                    sync_dir(&d);
                }
            }
            _ => return Err(RESP_OBJECT_WRITE_PROTECTED),
        }
        self.remove_handle_recursive(handle);
        Ok(())
    }

    pub fn rename_object(&mut self, handle: u32, new_name: &str) -> Result<(), u16> {
        if new_name.is_empty() || new_name.contains('/') || new_name.contains('\0') || new_name == "." || new_name == ".." {
            return Err(RESP_INVALID_PARAMETER);
        }
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?.clone();
        if obj.read_only || obj.storage_id == STORAGE_BACKUP_ID || obj.parent == 0 {
            return Err(RESP_OBJECT_WRITE_PROTECTED);
        }
        if new_name == obj.name {
            return Ok(());
        }
        let old_path = match &obj.backing {
            ObjectBacking::RealFile(p) => p.clone(),
            ObjectBacking::RealDir { entry_path, .. } => entry_path.clone(),
            _ => return Err(RESP_OBJECT_WRITE_PROTECTED),
        };
        let Some(parent_path) = old_path.parent() else {
            return Err(RESP_GENERAL_ERROR);
        };
        if is_path_read_only(parent_path) {
            return Err(RESP_STORE_READ_ONLY);
        }
        let new_path = parent_path.join(new_name);
        let overwritten_meta = fs::symlink_metadata(&new_path).ok().and_then(|m| {
            if m.file_type().is_file() {
                Some(SavedFileMeta {
                    mode: m.mode() & 0o7777,
                    uid: m.uid(),
                    gid: m.gid(),
                })
            } else {
                None
            }
        });

        // Clean up any pre-existing handle at (obj.parent, new_name) if atomic rename replaces target
        if let Some(&existing_h) = self.child_index.get(&(obj.parent, new_name.to_string())) {
            if existing_h != handle {
                self.remove_handle_recursive(existing_h);
            }
        }

        fs::rename(&old_path, &new_path).map_err(|_| RESP_ACCESS_DENIED)?;
        if let Some(saved) = overwritten_meta.or_else(|| self.deleted_meta.remove(&new_path)) {
            apply_saved_meta(&new_path, saved);
        }
        sync_dir(parent_path);

        self.child_index.remove(&(obj.parent, obj.name.clone()));
        self.child_index.insert((obj.parent, new_name.to_string()), handle);

        // Drop cached subtree handles on directory rename so next open rescans updated paths cleanly
        if obj.format == FMT_ASSOCIATION {
            let kids: Vec<u32> = self
                .objects
                .values()
                .filter(|o| o.parent == handle)
                .map(|o| o.handle)
                .collect();
            for k in kids {
                self.remove_handle_recursive(k);
            }
        }

        if let Some(mut_obj) = self.objects.get_mut(&handle) {
            mut_obj.name = new_name.to_string();
            mut_obj.backing = match &obj.backing {
                ObjectBacking::RealDir {
                    path,
                    part_root,
                    entry_path,
                    force_ro,
                } => {
                    let updated_target = if path == entry_path {
                        new_path.clone()
                    } else {
                        path.clone()
                    };
                    ObjectBacking::RealDir {
                        path: updated_target,
                        part_root: part_root.clone(),
                        entry_path: new_path,
                        force_ro: *force_ro,
                    }
                }
                _ => ObjectBacking::RealFile(new_path),
            };
        }
        Ok(())
    }

    pub fn read_slice(&self, handle: u32, offset: u64, len: usize, buf: &mut [u8]) -> Result<usize, u16> {
        let obj = self.objects.get(&handle).ok_or(RESP_INVALID_OBJECT_HANDLE)?;
        if offset >= obj.size {
            return Ok(0);
        }
        let avail = (obj.size - offset).min(len as u64).min(buf.len() as u64) as usize;
        match &obj.backing {
            ObjectBacking::VirtualBytes(v) => {
                let off = offset as usize;
                buf[..avail].copy_from_slice(&v[off..off + avail]);
                Ok(avail)
            }
            ObjectBacking::RealFile(p) => {
                let f = File::open(p).map_err(|_| RESP_ACCESS_DENIED)?;
                f.read_at(&mut buf[..avail], offset).map_err(|_| RESP_GENERAL_ERROR)
            }
            ObjectBacking::SymlinkFile { target_path, .. } => {
                let f = File::open(target_path).map_err(|_| RESP_ACCESS_DENIED)?;
                f.read_at(&mut buf[..avail], offset).map_err(|_| RESP_GENERAL_ERROR)
            }
            ObjectBacking::BlockSlice {
                dev_path,
                offset: base,
                ..
            } => {
                let f = File::open(dev_path).map_err(|_| RESP_ACCESS_DENIED)?;
                read_exact_at(&f, &mut buf[..avail], base + offset).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok(avail)
            }
            _ => Err(RESP_INVALID_PARAMETER),
        }
    }
}

/// Resolves a symlink strictly within `part_root` (remapping absolute `/...` links to `part_root/...`).
fn resolve_symlink_in_partition(link_path: &Path, part_root: &Path) -> Option<(PathBuf, fs::Metadata)> {
    let mut cur = link_path.to_path_buf();
    for _hop in 0..8 {
        let lmeta = fs::symlink_metadata(&cur).ok()?;
        if !lmeta.file_type().is_symlink() {
            return Some((cur, lmeta));
        }
        let target = fs::read_link(&cur).ok()?;
        let base = if target.is_absolute() {
            part_root.to_path_buf()
        } else {
            cur.parent()?.to_path_buf()
        };
        let rel_inside_part = base.strip_prefix(part_root).ok()?;
        let mut stack: Vec<std::ffi::OsString> = rel_inside_part
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_os_string()),
                _ => None,
            })
            .collect();

        for comp in target.components() {
            match comp {
                Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
                Component::ParentDir => {
                    stack.pop();
                }
                Component::Normal(s) => stack.push(s.to_os_string()),
            }
        }

        let mut next = part_root.to_path_buf();
        for seg in stack {
            next.push(seg);
        }
        cur = next;
    }
    None
}

fn apply_saved_meta(path: &Path, saved: SavedFileMeta) {
    if let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) {
        unsafe {
            let _ = libc::chmod(c_path.as_ptr(), saved.mode as libc::mode_t);
            let _ = libc::chown(c_path.as_ptr(), saved.uid, saved.gid);
        }
    }
}

fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

fn read_exact_at(f: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = f.read_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof"));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

fn write_all_at(f: &File, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = f.write_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "write zero"));
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

fn format_mtime(secs: i64) -> String {
    if secs <= 0 {
        return "20261203T000000".to_string();
    }
    // Simple UTC formatting without chrono dependency
    let days = secs / 86400;
    let rem = secs % 86400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Civil from days (Howard Hinnant algorithm)
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    format!("{yr:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}")
}

fn statvfs_bytes(path: &Path) -> Option<(u64, u64)> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } == 0 {
        let total = (st.f_blocks as u64).saturating_mul(st.f_frsize as u64);
        let free = (st.f_bavail as u64).saturating_mul(st.f_frsize as u64);
        Some((total, free))
    } else {
        None
    }
}

pub fn is_path_read_only(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } == 0 {
        (st.f_flag & (libc::ST_RDONLY as libc::c_ulong)) != 0
    } else {
        false
    }
}

pub fn build_object_prop_desc(prop: u16) -> Result<Vec<u8>, u16> {
    let mut w = MtpWriter::new();
    w.u16(prop);
    match prop {
        PROP_STORAGE_ID => {
            w.u16(TYPE_UINT32);
            w.u8(0); // Get
            w.u32(0);
            w.u32(0);
            w.u8(0);
        }
        PROP_OBJECT_FORMAT => {
            w.u16(TYPE_UINT16);
            w.u8(0);
            w.u16(0);
            w.u32(0);
            w.u8(0);
        }
        PROP_PROTECTION_STATUS => {
            w.u16(TYPE_UINT16);
            w.u8(0);
            w.u16(0);
            w.u32(0);
            w.u8(0);
        }
        PROP_OBJECT_SIZE => {
            w.u16(TYPE_UINT64);
            w.u8(0);
            w.u64(0);
            w.u32(0);
            w.u8(0);
        }
        PROP_OBJECT_FILE_NAME | PROP_NAME => {
            w.u16(TYPE_STR);
            w.u8(if prop == PROP_OBJECT_FILE_NAME { 1 } else { 0 });
            w.mtp_str("");
            w.u32(0);
            w.u8(0);
        }
        PROP_DATE_MODIFIED => {
            w.u16(TYPE_STR);
            w.u8(0);
            w.mtp_str("");
            w.u32(0);
            w.u8(3); // DateTime form
        }
        PROP_PARENT_OBJECT => {
            w.u16(TYPE_UINT32);
            w.u8(0);
            w.u32(0);
            w.u32(0);
            w.u8(0);
        }
        PROP_PERSISTENT_UID => {
            w.u16(TYPE_UINT128);
            w.u8(0);
            w.u128(0);
            w.u32(0);
            w.u8(0);
        }
        _ => return Err(RESP_OBJECT_PROP_NOT_SUPPORTED),
    }
    Ok(w.buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("rk_mtp_test_{tag}_{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn build_send_object_info_payload(format: u16, size: u32, filename: &str) -> Vec<u8> {
        let mut w = MtpWriter::new();
        w.u32(STORAGE_FS_ID);
        w.u16(format);
        w.u16(0);
        w.u32(size);
        for _ in 0..40 {
            w.u8(0);
        }
        w.mtp_str(filename);
        w.mtp_str("");
        w.mtp_str("");
        w.mtp_str("");
        w.buf
    }

    #[test]
    fn large_virtual_object_64bit_proplist_and_slice_read() {
        let root = temp_dir("64bit");
        fs::create_dir_all(root.join("userdata")).unwrap();

        let disk_file = root.join("fake_emmc.bin");
        let mut fake_data = vec![0u8; 4096];
        fake_data[1024..1032].copy_from_slice(b"RK3566OK");
        fs::write(&disk_file, &fake_data).unwrap();

        let mut mgr = StorageManager::new(root.clone(), None);
        let five_gib: u64 = 5 * 1024 * 1024 * 1024 + 12345;
        let h = mgr.alloc_handle();
        mgr.objects.insert(
            h,
            MtpObject {
                handle: h,
                storage_id: STORAGE_BACKUP_ID,
                parent: 0,
                name: "03_firmware_without_userdisk.img".to_string(),
                format: FMT_UNDEFINED,
                size: five_gib,
                read_only: true,
                date_modified: "20261203T000000".to_string(),
                backing: ObjectBacking::BlockSlice {
                    dev_path: disk_file,
                    offset: 1024,
                    len: 1024,
                },
            },
        );

        let info = mgr.build_object_info(h).unwrap();
        assert_eq!(u32::from_le_bytes(info[8..12].try_into().unwrap()), 0xFFFF_FFFF);

        let plist = mgr.build_object_prop_list(h, 0, PROP_OBJECT_SIZE as u32, 0, 0).unwrap();
        assert_eq!(u32::from_le_bytes(plist[0..4].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(plist[10..12].try_into().unwrap()), TYPE_UINT64);
        assert_eq!(u64::from_le_bytes(plist[12..20].try_into().unwrap()), five_gib);

        let mut out = [0u8; 8];
        let n = mgr.read_slice(h, 0, 8, &mut out).unwrap();
        assert_eq!(n, 8);
        assert_eq!(&out, b"RK3566OK");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn root_only_lists_partition_folders_not_nested_files() {
        let root = temp_dir("root_partitions");
        fs::write(root.join("stray_root_file.txt"), b"should_not_appear").unwrap();
        fs::create_dir_all(root.join("system_b/usr/bin")).unwrap();
        fs::write(root.join("system_b/usr/bin/adb_auth.sh"), b"#!/bin/sh\necho ok\n").unwrap();
        fs::create_dir_all(root.join("userdata/cfg")).unwrap();
        fs::write(root.join("userdata/cfg/app.json"), b"{}").unwrap();

        let mut mgr = StorageManager::new(root.clone(), None);
        // LIBMTP_FILES_AND_FOLDERS_ROOT = 0xFFFF_FFFF must ONLY return top-level partition folders!
        let root_handles = mgr.get_handles(STORAGE_FS_ID, 0, 0xFFFF_FFFF);
        let root_names: Vec<String> = root_handles
            .iter()
            .map(|h| mgr.objects[h].name.clone())
            .collect();
        assert_eq!(root_names, vec!["system_b", "userdata"]);

        // Navigating into system_b -> usr -> bin shows original hierarchy lazily
        let sys_h = root_handles[0];
        let sys_kids = mgr.get_handles(STORAGE_FS_ID, 0, sys_h);
        assert_eq!(sys_kids.len(), 1);
        assert_eq!(mgr.objects[&sys_kids[0]].name, "usr");

        let bin_kids = mgr.get_handles(STORAGE_FS_ID, 0, sys_kids[0]);
        assert_eq!(mgr.objects[&bin_kids[0]].name, "bin");

        let file_kids = mgr.get_handles(STORAGE_FS_ID, 0, bin_kids[0]);
        assert_eq!(mgr.objects[&file_kids[0]].name, "adb_auth.sh");

        // Re-querying root (0xFFFFFFFF) STILL only returns the 2 partition folders!
        let root_again = mgr.get_handles(STORAGE_FS_ID, 0, 0xFFFF_FFFF);
        assert_eq!(root_again.len(), 2);

        // Top-level partition mountpoint folder cannot be deleted or renamed
        assert_eq!(mgr.delete_object(sys_h), Err(RESP_OBJECT_WRITE_PROTECTED));
        assert_eq!(mgr.rename_object(sys_h, "hacked"), Err(RESP_OBJECT_WRITE_PROTECTED));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn kate_delete_and_reupload_preserves_executable_mode_and_in_place_edit() {
        let root = temp_dir("kate_save");
        let bin_dir = root.join("system_b/usr/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let script = bin_dir.join("adb_auth.sh");
        fs::write(&script, b"#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let mut mgr = StorageManager::new(root.clone(), None);
        let sys_h = mgr.get_handles(STORAGE_FS_ID, 0, 0xFFFF_FFFF)[0];
        let usr_h = mgr.get_handles(STORAGE_FS_ID, 0, sys_h)[0];
        let bin_h = mgr.get_handles(STORAGE_FS_ID, 0, usr_h)[0];
        let script_h = mgr.get_handles(STORAGE_FS_ID, 0, bin_h)[0];

        // 1. Kate / KIO Overwrite: DeleteObject(script_h) -> SendObjectInfo -> SendObject
        mgr.delete_object(script_h).unwrap();
        let info = build_send_object_info_payload(FMT_UNDEFINED, 17, "adb_auth.sh");
        let (_, _, new_h) = mgr.prepare_upload(STORAGE_FS_ID, bin_h, &info).unwrap();
        mgr.write_pending_upload(b"#!/bin/sh\nexit 0\n").unwrap();

        assert_eq!(fs::read(&script).unwrap(), b"#!/bin/sh\nexit 0\n");
        let mode = fs::symlink_metadata(&script).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o755, "executable permission must survive Kate save");
        assert_eq!(mgr.objects[&new_h].size, 17);

        // 2. Android direct in-place edit extensions (gvfs-mtp / FUSE)
        mgr.begin_edit_object(new_h).unwrap();
        mgr.truncate_object(new_h, 0).unwrap();
        let written = mgr.write_partial_object(new_h, 0, b"#!/bin/sh\necho hi\n").unwrap();
        assert_eq!(written, 18);
        mgr.end_edit_object(new_h).unwrap();
        assert_eq!(fs::read(&script).unwrap(), b"#!/bin/sh\necho hi\n");
        assert_eq!(mgr.objects[&new_h].size, 18);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn partition_confined_symlinks_resolved_safely() {
        let root = temp_dir("symlinks");
        let sys = root.join("system_b");
        fs::create_dir_all(sys.join("bin")).unwrap();
        fs::write(sys.join("bin/busybox"), b"ELF_BUSYBOX_BINARY").unwrap();
        symlink("bin/busybox", sys.join("linuxrc")).unwrap();
        symlink("/bin", sys.join("sbin_link")).unwrap();
        symlink("/nonexistent/host/file", sys.join("dangling")).unwrap();

        let mut mgr = StorageManager::new(root.clone(), None);
        let sys_h = mgr.get_handles(STORAGE_FS_ID, 0, 0xFFFF_FFFF)[0];
        let kids = mgr.get_handles(STORAGE_FS_ID, 0, sys_h);
        let names: Vec<String> = kids.iter().map(|h| mgr.objects[h].name.clone()).collect();
        // dangling symlink skipped; linuxrc and sbin_link exposed cleanly
        assert_eq!(names, vec!["bin", "linuxrc", "sbin_link"]);

        let linuxrc_h = *kids.iter().find(|&&h| mgr.objects[&h].name == "linuxrc").unwrap();
        assert_eq!(mgr.objects[&linuxrc_h].size, 18);
        let mut buf = [0u8; 18];
        assert_eq!(mgr.read_slice(linuxrc_h, 0, 18, &mut buf).unwrap(), 18);
        assert_eq!(&buf, b"ELF_BUSYBOX_BINARY");

        let _ = fs::remove_dir_all(root);
    }
}
