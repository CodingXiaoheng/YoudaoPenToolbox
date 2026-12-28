use crate::usb::{self, UsbDeviceInfo, UsbHandle};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

const CONTAINER_COMMAND: u16 = 1;
const CONTAINER_DATA: u16 = 2;
const CONTAINER_RESPONSE: u16 = 3;

const OP_OPEN_SESSION: u16 = 0x1002;
const OP_CLOSE_SESSION: u16 = 0x1003;
const OP_GET_STORAGE_IDS: u16 = 0x1004;
const OP_GET_STORAGE_INFO: u16 = 0x1005;
const OP_GET_OBJECT_HANDLES: u16 = 0x1007;
const OP_GET_OBJECT_INFO: u16 = 0x1008;
const OP_GET_OBJECT: u16 = 0x1009;
const OP_DELETE_OBJECT: u16 = 0x100B;
const OP_SEND_OBJECT_INFO: u16 = 0x100C;
const OP_SEND_OBJECT: u16 = 0x100D;
const OP_GET_PARTIAL_OBJECT_64: u16 = 0x95C1;
const OP_GET_OBJECT_PROP_VALUE: u16 = 0x9803;
const OP_SET_OBJECT_PROP_VALUE: u16 = 0x9804;

const PROP_OBJECT_SIZE: u16 = 0xDC04;
const PROP_OBJECT_FILE_NAME: u16 = 0xDC07;
const FMT_UNDEFINED: u16 = 0x3000;
const FMT_ASSOCIATION: u16 = 0x3001;
const STORAGE_BACKUP_ID: u32 = 0x0002_0001;
const RESP_OK: u16 = 0x2001;
const ROOT_PARENT: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone)]
pub struct MtpRemoteEntry {
    pub handle: u32,
    pub storage_id: u32,
    pub parent: u32,
    pub is_dir: bool,
    pub read_only: bool,
    pub name: String,
    pub full_path: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct MtpStorageSummary {
    pub storage_id: u32,
    pub description: String,
    pub max_capacity: u64,
    pub free_space: u64,
}

pub struct MtpClient {
    handle: Box<dyn UsbHandle>,
    ep_in: u8,
    ep_out: u8,
    tx_id: u32,
}

impl MtpClient {
    pub fn connect(dev: &UsbDeviceInfo) -> Result<Self, String> {
        let handle = usb::open_device(dev)?;
        Self::from_handle(dev, handle)
    }

    pub fn from_handle(dev: &UsbDeviceInfo, mut handle: Box<dyn UsbHandle>) -> Result<Self, String> {
        let iface = dev
            .interfaces
            .iter()
            .find(|i| i.class == 0x06 && i.subclass == 0x01 && i.protocol == 0x01)
            .map(|i| i.iface_num)
            .ok_or_else(|| {
                #[cfg(target_os = "windows")]
                {
                    let cli_name = std::env::args()
                        .next()
                        .and_then(|s| {
                            std::path::Path::new(&s)
                                .file_stem()
                                .and_then(|n| n.to_str())
                                .map(str::to_owned)
                        })
                        .unwrap_or_else(|| "rk-rescue".to_string());
                    format!(
                        "MTP storage is mounted natively in Windows Explorer ('This PC' -> {}); open Explorer or use `{cli_name} shell`",
                        dev.product.as_deref().unwrap_or("Rockchip Rescue Device")
                    )
                }
                #[cfg(not(target_os = "windows"))]
                {
                    "MTP USB interface (06:01:01) not found on rescue device".to_string()
                }
            })?;
        handle.claim_interface(iface, true)?;
        let (ep_in, ep_out) = handle
            .endpoints(iface)
            .ok_or_else(|| "MTP interface bulk endpoints missing".to_string())?;
        let mut cli = Self {
            handle,
            ep_in,
            ep_out,
            tx_id: 1,
        };
        if let Err(e) = cli.command_no_data(OP_OPEN_SESSION, &[1]) {
            if e.contains("0x201e") {
                let _ = cli.command_no_data(OP_CLOSE_SESSION, &[]);
                cli.command_no_data(OP_OPEN_SESSION, &[1])?;
            } else {
                return Err(e);
            }
        }
        Ok(cli)
    }

    fn next_tx(&mut self) -> u32 {
        let id = self.tx_id;
        self.tx_id = self.tx_id.wrapping_add(1).max(1);
        id
    }

    fn send_cmd(&mut self, op: u16, params: &[u32]) -> Result<u32, String> {
        let tx = self.next_tx();
        let len = (12 + params.len() * 4) as u32;
        let mut pkt = Vec::with_capacity(len as usize);
        pkt.extend_from_slice(&len.to_le_bytes());
        pkt.extend_from_slice(&CONTAINER_COMMAND.to_le_bytes());
        pkt.extend_from_slice(&op.to_le_bytes());
        pkt.extend_from_slice(&tx.to_le_bytes());
        for &p in params {
            pkt.extend_from_slice(&p.to_le_bytes());
        }
        self.handle.bulk_write(self.ep_out, &pkt, 5000)?;
        Ok(tx)
    }

    fn read_response(&mut self) -> Result<(u16, Vec<u32>), String> {
        let mut buf = [0u8; 512];
        let n = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
        if n < 12 {
            return Err(format!("Short MTP response ({n} B)"));
        }
        let kind = u16::from_le_bytes(buf[4..6].try_into().unwrap());
        let code = u16::from_le_bytes(buf[6..8].try_into().unwrap());
        if kind != CONTAINER_RESPONSE {
            return Err(format!("Expected MTP response container, got kind={kind}"));
        }
        let mut params = Vec::new();
        for c in buf[12..n].chunks_exact(4) {
            params.push(u32::from_le_bytes(c.try_into().unwrap()));
        }
        if code != RESP_OK {
            return Err(format!("MTP error 0x{code:04x}"));
        }
        Ok((code, params))
    }

    fn send_data_container(&mut self, op: u16, tx_id: u32, payload: &[u8]) -> Result<(), String> {
        let total = 12usize + payload.len();
        let mut pkt = Vec::with_capacity(total);
        pkt.extend_from_slice(&(total as u32).to_le_bytes());
        pkt.extend_from_slice(&CONTAINER_DATA.to_le_bytes());
        pkt.extend_from_slice(&op.to_le_bytes());
        pkt.extend_from_slice(&tx_id.to_le_bytes());
        pkt.extend_from_slice(payload);
        self.handle.bulk_write(self.ep_out, &pkt, 10000)?;
        if total % 512 == 0 {
            let _ = self.handle.bulk_write(self.ep_out, &[], 5000);
        }
        Ok(())
    }

    fn command_no_data(&mut self, op: u16, params: &[u32]) -> Result<Vec<u32>, String> {
        self.send_cmd(op, params)?;
        let (_, rp) = self.read_response()?;
        Ok(rp)
    }

    fn command_data_in(&mut self, op: u16, params: &[u32]) -> Result<Vec<u8>, String> {
        self.send_cmd(op, params)?;
        let mut buf = vec![0u8; 65536];
        let n = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
        if n < 12 {
            return Err(format!("Short MTP data header ({n} B)"));
        }
        let total = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
        let kind = u16::from_le_bytes(buf[4..6].try_into().unwrap());
        if kind == CONTAINER_RESPONSE {
            let code = u16::from_le_bytes(buf[6..8].try_into().unwrap());
            return Err(format!("MTP opcode 0x{op:04x} failed with 0x{code:04x}"));
        }
        if kind != CONTAINER_DATA || total < 12 {
            return Err(format!("Unexpected MTP data container kind={kind}, total={total}"));
        }

        let mut payload = buf[12..n.min(total)].to_vec();
        let expected_payload = total - 12;
        while payload.len() < expected_payload {
            let m = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
            if m == 0 {
                break;
            }
            let need = expected_payload - payload.len();
            payload.extend_from_slice(&buf[..m.min(need)]);
        }
        // Consume ZLP if total was an exact multiple of 512 and last read ended exactly at expected_payload
        if total % 512 == 0 && n == total {
            // Check if ZLP is queued by letting next read_response handle or checking response container
        }

        // Read response container (if a ZLP arrived first, read again)
        let mut resp_buf = [0u8; 512];
        let mut rn = self.handle.bulk_read(self.ep_in, &mut resp_buf, 10000)?;
        if rn == 0 {
            rn = self.handle.bulk_read(self.ep_in, &mut resp_buf, 10000)?;
        }
        if rn < 12 {
            return Err(format!("Short MTP response after data ({rn} B)"));
        }
        let r_code = u16::from_le_bytes(resp_buf[6..8].try_into().unwrap());
        if r_code != RESP_OK {
            return Err(format!("MTP opcode 0x{op:04x} returned 0x{r_code:04x}"));
        }
        Ok(payload)
    }

    pub fn list_storages(&mut self) -> Result<Vec<MtpStorageSummary>, String> {
        let data = self.command_data_in(OP_GET_STORAGE_IDS, &[])?;
        if data.len() < 4 {
            return Ok(vec![]);
        }
        let cnt = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let mut out = Vec::new();
        for i in 0..cnt {
            if 4 + i * 4 + 4 > data.len() {
                break;
            }
            let sid = u32::from_le_bytes(data[4 + i * 4..8 + i * 4].try_into().unwrap());
            let info = self.command_data_in(OP_GET_STORAGE_INFO, &[sid])?;
            let max_cap = if info.len() >= 14 {
                u64::from_le_bytes(info[6..14].try_into().unwrap())
            } else {
                0
            };
            let free = if info.len() >= 22 {
                u64::from_le_bytes(info[14..22].try_into().unwrap())
            } else {
                0
            };
            let desc = if info.len() > 26 {
                parse_mtp_str(&info[26..]).map(|x| x.0).unwrap_or_default()
            } else {
                String::new()
            };
            out.push(MtpStorageSummary {
                storage_id: sid,
                description: desc,
                max_capacity: max_cap,
                free_space: free,
            });
        }
        Ok(out)
    }

    pub fn list_entries(&mut self, storage_id: u32) -> Result<Vec<MtpRemoteEntry>, String> {
        // Storage 1 (Partitions) lists partition folders at root by default; Storage 2 (Backup) expands Partitions/ & Logs
        let max_depth = if storage_id == 0x0001_0001 { 0 } else { 2 };
        self.list_entries_depth(storage_id, max_depth)
    }

    pub fn list_entries_depth(&mut self, storage_id: u32, max_depth: usize) -> Result<Vec<MtpRemoteEntry>, String> {
        let mut entries = Vec::new();
        self.walk_dir(storage_id, ROOT_PARENT, "", 0, max_depth, &mut entries)?;
        Ok(entries)
    }

    pub fn list_children(&mut self, storage_id: u32, parent: u32) -> Result<Vec<MtpRemoteEntry>, String> {
        let mut entries = Vec::new();
        self.walk_dir(storage_id, parent, "", 0, 0, &mut entries)?;
        Ok(entries)
    }

    pub fn list_path(&mut self, remote_path: &str) -> Result<Vec<MtpRemoteEntry>, String> {
        let clean = remote_path.trim_matches('/');
        if clean.is_empty() {
            let mut all = Vec::new();
            for st in self.list_storages()? {
                all.extend(self.list_entries(st.storage_id)?);
            }
            return Ok(all);
        }
        let entry = self
            .resolve_path(clean)?
            .ok_or_else(|| format!("Remote MTP path '{remote_path}' not found"))?;
        if !entry.is_dir {
            return Ok(vec![entry]);
        }
        let mut children = Vec::new();
        self.walk_dir(entry.storage_id, entry.handle, &entry.full_path, 0, 0, &mut children)?;
        Ok(children)
    }

    pub fn resolve_path(&mut self, remote_path: &str) -> Result<Option<MtpRemoteEntry>, String> {
        let segs: Vec<&str> = remote_path
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if segs.is_empty() {
            return Ok(None);
        }

        for st in self.list_storages()? {
            let mut cur_parent = ROOT_PARENT;
            let mut prefix = String::new();
            let mut matched_entry: Option<MtpRemoteEntry> = None;

            for (idx, &seg) in segs.iter().enumerate() {
                let mut children = Vec::new();
                self.walk_dir(st.storage_id, cur_parent, &prefix, 0, 0, &mut children)?;
                let Some(found) = children.into_iter().find(|c| c.name == seg) else {
                    matched_entry = None;
                    break;
                };
                if idx + 1 < segs.len() && !found.is_dir {
                    matched_entry = None;
                    break;
                }
                cur_parent = found.handle;
                prefix = found.full_path.clone();
                matched_entry = Some(found);
            }

            if matched_entry.is_some() {
                return Ok(matched_entry);
            }
        }
        Ok(None)
    }

    fn walk_dir(
        &mut self,
        storage_id: u32,
        parent: u32,
        prefix: &str,
        depth: usize,
        max_depth: usize,
        out: &mut Vec<MtpRemoteEntry>,
    ) -> Result<(), String> {
        if depth > max_depth {
            return Ok(());
        }
        let raw = self.command_data_in(OP_GET_OBJECT_HANDLES, &[storage_id, 0, parent])?;
        if raw.len() < 4 {
            return Ok(());
        }
        let cnt = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
        for i in 0..cnt {
            if 4 + i * 4 + 4 > raw.len() {
                break;
            }
            let h = u32::from_le_bytes(raw[4 + i * 4..8 + i * 4].try_into().unwrap());
            let info = self.command_data_in(OP_GET_OBJECT_INFO, &[h])?;
            if info.len() < 53 {
                continue;
            }
            let fmt = u16::from_le_bytes(info[4..6].try_into().unwrap());
            let protection = u16::from_le_bytes(info[6..8].try_into().unwrap());
            let size32 = u32::from_le_bytes(info[8..12].try_into().unwrap());
            let is_dir = fmt == FMT_ASSOCIATION;
            let read_only = protection != 0 || storage_id == STORAGE_BACKUP_ID;
            let name = parse_mtp_str(&info[52..]).map(|x| x.0).unwrap_or_default();
            let full_path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };

            let size = if size32 == 0xFFFF_FFFF && !is_dir {
                let pval = self.command_data_in(OP_GET_OBJECT_PROP_VALUE, &[h, PROP_OBJECT_SIZE as u32])?;
                if pval.len() >= 8 {
                    u64::from_le_bytes(pval[0..8].try_into().unwrap())
                } else {
                    size32 as u64
                }
            } else {
                size32 as u64
            };

            out.push(MtpRemoteEntry {
                handle: h,
                storage_id,
                parent,
                is_dir,
                read_only,
                name: name.clone(),
                full_path: full_path.clone(),
                size,
            });
            if is_dir && depth < max_depth {
                self.walk_dir(storage_id, h, &full_path, depth + 1, max_depth, out)?;
            }
        }
        Ok(())
    }

    pub fn pull_to_writer<W: Write>(
        &mut self,
        handle: u32,
        offset: u64,
        length: Option<u64>,
        writer: &mut W,
    ) -> Result<(u64, String), String> {
        let hint = length.unwrap_or(0);
        self.pull_to_writer_with_progress(handle, offset, length, hint, writer, None, |_, _| {})
    }

    pub fn pull_to_writer_with_progress<W: Write>(
        &mut self,
        handle: u32,
        offset: u64,
        length: Option<u64>,
        total_hint: u64,
        writer: &mut W,
        cancel: Option<&AtomicBool>,
        mut on_progress: impl FnMut(u64, u64),
    ) -> Result<(u64, String), String> {
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut last_reported = 0u64;
        let check_cancel = || -> Result<(), String> {
            if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
                Err("Cancelled".into())
            } else {
                Ok(())
            }
        };

        if offset > 0 || length.is_some() {
            check_cancel()?;
            let max_len = length.unwrap_or(16 * 1024 * 1024).min(u32::MAX as u64) as u32;
            let lo = (offset & 0xFFFF_FFFF) as u32;
            let hi = (offset >> 32) as u32;
            let data = self.command_data_in(OP_GET_PARTIAL_OBJECT_64, &[handle, lo, hi, max_len])?;
            writer.write_all(&data).map_err(|e| e.to_string())?;
            hasher.update(&data);
            written += data.len() as u64;
            on_progress(written, total_hint.max(written));
        } else {
            self.send_cmd(OP_GET_OBJECT, &[handle])?;
            let mut buf = vec![0u8; 65536];
            let n = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
            if n < 12 {
                return Err("Short MTP GetObject header".into());
            }
            let total_u32 = u32::from_le_bytes(buf[0..4].try_into().unwrap());
            let kind = u16::from_le_bytes(buf[4..6].try_into().unwrap());
            if kind != CONTAINER_DATA {
                return Err(format!("GetObject unexpected kind={kind}"));
            }
            let first = &buf[12..n];
            writer.write_all(first).map_err(|e| e.to_string())?;
            hasher.update(first);
            written += first.len() as u64;

            if total_u32 != 0xFFFF_FFFF {
                let expected = (total_u32 as u64).saturating_sub(12);
                let eff_total = if total_hint > 0 { total_hint } else { expected };
                while written < expected {
                    check_cancel()?;
                    let m = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
                    if m == 0 {
                        break;
                    }
                    let take = (expected - written).min(m as u64) as usize;
                    writer.write_all(&buf[..take]).map_err(|e| e.to_string())?;
                    hasher.update(&buf[..take]);
                    written += take as u64;
                    if written.saturating_sub(last_reported) >= 262_144 {
                        on_progress(written, eff_total);
                        last_reported = written;
                    }
                }
                on_progress(written, eff_total);
            } else {
                // Stream until short packet or response container
                loop {
                    check_cancel()?;
                    let m = self.handle.bulk_read(self.ep_in, &mut buf, 10000)?;
                    if m == 0 {
                        break;
                    }
                    writer.write_all(&buf[..m]).map_err(|e| e.to_string())?;
                    hasher.update(&buf[..m]);
                    written += m as u64;
                    if written.saturating_sub(last_reported) >= 262_144 {
                        on_progress(written, total_hint);
                        last_reported = written;
                    }
                    if m < 65536 && m % 512 != 0 {
                        break;
                    }
                }
                on_progress(written, total_hint.max(written));
            }
            let mut resp_buf = [0u8; 512];
            let mut rn = self.handle.bulk_read(self.ep_in, &mut resp_buf, 10000)?;
            if rn == 0 {
                rn = self.handle.bulk_read(self.ep_in, &mut resp_buf, 10000)?;
            }
            if rn < 12 || u16::from_le_bytes(resp_buf[6..8].try_into().unwrap()) != RESP_OK {
                return Err("MTP GetObject response error".into());
            }
        }

        let digest = format!("{:x}", hasher.finalize());
        Ok((written, digest))
    }

    pub fn mkdir(&mut self, storage_id: u32, parent: u32, name: &str) -> Result<u32, String> {
        let info = build_object_info_bytes(storage_id, parent, FMT_ASSOCIATION, 0, name);
        let tx = self.send_cmd(OP_SEND_OBJECT_INFO, &[storage_id, parent])?;
        self.send_data_container(OP_SEND_OBJECT_INFO, tx, &info)?;
        let (_, rp) = self.read_response()?;
        Ok(rp.get(2).copied().unwrap_or(0))
    }

    pub fn upload_from_reader<R: Read>(
        &mut self,
        storage_id: u32,
        parent: u32,
        name: &str,
        size: u64,
        reader: &mut R,
        cancel: Option<&AtomicBool>,
        mut on_progress: impl FnMut(u64, u64),
    ) -> Result<u32, String> {
        let info = build_object_info_bytes(storage_id, parent, FMT_UNDEFINED, size, name);
        let tx = self.send_cmd(OP_SEND_OBJECT_INFO, &[storage_id, parent])?;
        self.send_data_container(OP_SEND_OBJECT_INFO, tx, &info)?;
        let (_, rp) = self.read_response()?;
        let new_handle = rp.get(2).copied().unwrap_or(0);

        let tx2 = self.send_cmd(OP_SEND_OBJECT, &[])?;
        let total_u32 = match 12u64.checked_add(size) {
            Some(s) if s < 0xFFFF_FFFF => s as u32,
            _ => 0xFFFF_FFFF,
        };
        let mut hdr = [0u8; 12];
        hdr[0..4].copy_from_slice(&total_u32.to_le_bytes());
        hdr[4..6].copy_from_slice(&CONTAINER_DATA.to_le_bytes());
        hdr[6..8].copy_from_slice(&OP_SEND_OBJECT.to_le_bytes());
        hdr[8..12].copy_from_slice(&tx2.to_le_bytes());

        let mut buf = vec![0u8; 65536];
        buf[..12].copy_from_slice(&hdr);
        let mut sent = 0u64;
        let mut last_reported = 0u64;

        let first_n = loop {
            match reader.read(&mut buf[12..]) {
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("read upload source: {e}")),
            }
        };
        self.handle
            .bulk_write(self.ep_out, &buf[..12 + first_n], 10000)?;
        sent += first_n as u64;

        if first_n > 0 {
            loop {
                if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
                    return Err("Cancelled".into());
                }
                let n = loop {
                    match reader.read(&mut buf) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(format!("read upload source: {e}")),
                    }
                };
                if n == 0 {
                    break;
                }
                self.handle.bulk_write(self.ep_out, &buf[..n], 10000)?;
                sent += n as u64;
                if sent.saturating_sub(last_reported) >= 262_144 {
                    on_progress(sent, size.max(sent));
                    last_reported = sent;
                }
            }
        }
        if (12 + sent) % 512 == 0 {
            let _ = self.handle.bulk_write(self.ep_out, &[], 5000);
        }
        on_progress(sent, size.max(sent));
        let _ = self.read_response()?;
        Ok(new_handle)
    }

    pub fn delete_object(&mut self, handle: u32) -> Result<(), String> {
        self.command_no_data(OP_DELETE_OBJECT, &[handle])?;
        Ok(())
    }

    pub fn rename_object(&mut self, handle: u32, new_name: &str) -> Result<(), String> {
        let tx = self.send_cmd(
            OP_SET_OBJECT_PROP_VALUE,
            &[handle, PROP_OBJECT_FILE_NAME as u32],
        )?;
        let payload = encode_mtp_str(new_name);
        self.send_data_container(OP_SET_OBJECT_PROP_VALUE, tx, &payload)?;
        let _ = self.read_response()?;
        Ok(())
    }
}

impl Drop for MtpClient {
    fn drop(&mut self) {
        let _ = self.command_no_data(OP_CLOSE_SESSION, &[]);
    }
}

fn encode_mtp_str(s: &str) -> Vec<u8> {
    if s.is_empty() {
        return vec![0];
    }
    let mut units: Vec<u16> = s.encode_utf16().take(254).collect();
    units.push(0);
    let mut out = Vec::with_capacity(1 + units.len() * 2);
    out.push(units.len() as u8);
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn build_object_info_bytes(
    storage_id: u32,
    parent: u32,
    format: u16,
    size: u64,
    name: &str,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 + name.len() * 2);
    buf.extend_from_slice(&storage_id.to_le_bytes()); // 0..4
    buf.extend_from_slice(&format.to_le_bytes()); // 4..6
    buf.extend_from_slice(&0u16.to_le_bytes()); // 6..8 ProtectionStatus
    buf.extend_from_slice(&(size.min(0xFFFF_FFFF) as u32).to_le_bytes()); // 8..12 CompressedSize
    buf.extend_from_slice(&0u16.to_le_bytes()); // 12..14 ThumbFormat
    buf.extend_from_slice(&[0u8; 24]); // 14..38 thumb & image dimensions
    buf.extend_from_slice(&parent.to_le_bytes()); // 38..42 ParentObject
    buf.extend_from_slice(&(if format == FMT_ASSOCIATION { 1u16 } else { 0u16 }).to_le_bytes()); // 42..44 AssociationType
    buf.extend_from_slice(&0u32.to_le_bytes()); // 44..48 AssociationDesc
    buf.extend_from_slice(&0u32.to_le_bytes()); // 48..52 SequenceNumber
    buf.extend_from_slice(&encode_mtp_str(name)); // 52.. Filename
    buf.push(0); // DateCreated
    buf.push(0); // DateModified
    buf.push(0); // Keywords
    buf
}

fn parse_mtp_str(data: &[u8]) -> Option<(String, usize)> {
    if data.is_empty() {
        return None;
    }
    let cnt = data[0] as usize;
    if cnt == 0 {
        return Some((String::new(), 1));
    }
    let need = 1 + cnt * 2;
    if data.len() < need {
        return None;
    }
    let mut u16s = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let u = u16::from_le_bytes([data[1 + i * 2], data[1 + i * 2 + 1]]);
        if u != 0 {
            u16s.push(u);
        }
    }
    Some((String::from_utf16_lossy(&u16s), need))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::{DeviceMode, UsbInterfaceDesc};
    use std::collections::VecDeque;
    use std::io::Cursor;

    struct MockMtpHandle {
        rx_queue: VecDeque<Vec<u8>>,
        tx_log: Vec<(u8, Vec<u8>)>,
    }

    impl MockMtpHandle {
        fn new(rx: Vec<Vec<u8>>) -> Self {
            Self {
                rx_queue: rx.into(),
                tx_log: Vec::new(),
            }
        }
    }

    impl UsbHandle for MockMtpHandle {
        fn claim_interface(&mut self, _iface: u8, _detach: bool) -> Result<(), String> {
            Ok(())
        }
        fn control_out(&mut self, _: u8, _: u8, _: u16, _: u16, _: &[u8], _: u32) -> Result<usize, String> {
            Ok(0)
        }
        fn bulk_write(&mut self, ep: u8, data: &[u8], _: u32) -> Result<usize, String> {
            self.tx_log.push((ep, data.to_vec()));
            Ok(data.len())
        }
        fn bulk_read(&mut self, _ep: u8, buf: &mut [u8], _: u32) -> Result<usize, String> {
            let pkt = self.rx_queue.pop_front().ok_or_else(|| "mock rx empty".to_string())?;
            let n = pkt.len().min(buf.len());
            buf[..n].copy_from_slice(&pkt[..n]);
            Ok(n)
        }
        fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
            if iface == 0 { Some((0x81, 0x01)) } else { None }
        }
    }

    fn resp_pkt(code: u16, tx: u32, params: &[u32]) -> Vec<u8> {
        let len = (12 + params.len() * 4) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&CONTAINER_RESPONSE.to_le_bytes());
        v.extend_from_slice(&code.to_le_bytes());
        v.extend_from_slice(&tx.to_le_bytes());
        for p in params {
            v.extend_from_slice(&p.to_le_bytes());
        }
        v
    }

    fn data_pkt(op: u16, tx: u32, payload: &[u8]) -> Vec<u8> {
        let len = (12 + payload.len()) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&CONTAINER_DATA.to_le_bytes());
        v.extend_from_slice(&op.to_le_bytes());
        v.extend_from_slice(&tx.to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn dummy_dev() -> UsbDeviceInfo {
        UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x0011,
            bcd_usb: 0x0200,
            mode: DeviceMode::RescueMtpAdb,
            product: Some("Rockchip Rescue".into()),
            serial: None,
            bus_num: 0,
            dev_addr: 0,
            sysfs_path: String::new(),
            interfaces: vec![UsbInterfaceDesc {
                iface_num: 0,
                class: 0x06,
                subclass: 0x01,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x81),
                ep_out: Some(0x01),
            }],
        }
    }

    #[test]
    fn mtp_write_ops_and_progress_cancel() {
        // Queue responses for: OpenSession, mkdir, upload (SendObjInfo + SendObj), rename, delete, pull(cancelled), CloseSession
        let rx = vec![
            resp_pkt(RESP_OK, 1, &[]),
            resp_pkt(RESP_OK, 2, &[0x0001_0001, 5, 42]),
            resp_pkt(RESP_OK, 3, &[0x0001_0001, 5, 43]),
            resp_pkt(RESP_OK, 4, &[]),
            resp_pkt(RESP_OK, 5, &[]),
            resp_pkt(RESP_OK, 6, &[]),
            data_pkt(OP_GET_OBJECT, 7, b"hello world"),
            resp_pkt(RESP_OK, 8, &[]),
        ];
        let mock = Box::new(MockMtpHandle::new(rx));
        let mut cli = MtpClient::from_handle(&dummy_dev(), mock).unwrap();

        let dir_h = cli.mkdir(0x0001_0001, 5, "testdir").unwrap();
        assert_eq!(dir_h, 42);

        let mut src = Cursor::new(b"abc123".to_vec());
        let mut seen = (0u64, 0u64);
        let file_h = cli
            .upload_from_reader(0x0001_0001, 5, "note.txt", 6, &mut src, None, |s, t| {
                seen = (s, t);
            })
            .unwrap();
        assert_eq!(file_h, 43);
        assert_eq!(seen, (6, 6));

        cli.rename_object(43, "renamed.txt").unwrap();
        cli.delete_object(43).unwrap();

        let cancel = AtomicBool::new(true);
        let mut out = Vec::new();
        let err = cli
            .pull_to_writer_with_progress(43, 0, Some(5), 5, &mut out, Some(&cancel), |_, _| {})
            .unwrap_err();
        assert_eq!(err, "Cancelled");
    }
}
