use crate::usb::{self, UsbDeviceInfo, UsbHandle};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::process::Command;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AdbDirEntry {
    pub name: String,
    pub mode: u32,
    pub size: u64,
    pub mtime: u32,
    pub is_dir: bool,
    pub is_symlink: bool,
}

const ADB_CNXN: u32 = 0x4e58_4e43;
const ADB_AUTH: u32 = 0x4854_5541;
const ADB_OPEN: u32 = 0x4e45_504f;
const ADB_OKAY: u32 = 0x5941_4b4f;
const ADB_WRTE: u32 = 0x4554_5257;
const ADB_CLSE: u32 = 0x4553_4c43;
const ADB_VERSION: u32 = 0x0100_0000;
const ADB_MAXDATA: u32 = 256 * 1024;
const ADB_AUTH_TOKEN: u32 = 1;
const ADB_AUTH_SIGNATURE: u32 = 2;
const ADB_AUTH_RSAPUBLICKEY: u32 = 3;

pub trait AdbSigner {
    fn sign_token(&mut self, token: &[u8]) -> Result<Vec<u8>, String>;
    fn public_key_adb(&mut self) -> Result<Vec<u8>, String>;
}

fn adb_hdr(cmd: u32, arg0: u32, arg1: u32, data: &[u8]) -> [u8; 24] {
    let csum: u32 = data.iter().map(|&b| b as u32).sum();
    let mut hdr = [0u8; 24];
    hdr[0..4].copy_from_slice(&cmd.to_le_bytes());
    hdr[4..8].copy_from_slice(&arg0.to_le_bytes());
    hdr[8..12].copy_from_slice(&arg1.to_le_bytes());
    hdr[12..16].copy_from_slice(&(data.len() as u32).to_le_bytes());
    hdr[16..20].copy_from_slice(&csum.to_le_bytes());
    hdr[20..24].copy_from_slice(&(cmd ^ 0xFFFF_FFFF).to_le_bytes());
    hdr
}

/// USB ADB framing sends the 24-byte `amessage` header and non-empty payload
/// as two distinct USB bulk transfers. ADB does NOT use trailing zero-length
/// packets (ZLPs) because the exact payload length is declared in `data_length`
/// and `adbd` issues exact-length `read(ep1, buf, data_length)` calls.
fn write_adb_pkt(
    handle: &mut dyn UsbHandle,
    ep_out: u8,
    cmd: u32,
    arg0: u32,
    arg1: u32,
    data: &[u8],
    timeout_ms: u32,
) -> Result<(), String> {
    let hdr = adb_hdr(cmd, arg0, arg1, data);
    handle.bulk_write(ep_out, &hdr, timeout_ms)?;
    if !data.is_empty() {
        handle.bulk_write(ep_out, data, timeout_ms)?;
    }
    Ok(())
}

fn read_adb_pkt(
    handle: &mut dyn UsbHandle,
    ep_in: u8,
    timeout_ms: u32,
) -> Result<(u32, u32, u32, Vec<u8>), String> {
    let mut hdr = [0u8; 24];
    let n = handle.bulk_read(ep_in, &mut hdr, timeout_ms)?;
    if n < 24 {
        return Err(format!("Short ADB header ({n} B)"));
    }
    let cmd = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
    let arg0 = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
    let arg1 = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    let len = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;
    let mut payload = vec![0u8; len];
    let mut got = 0usize;
    while got < len {
        let m = handle.bulk_read(ep_in, &mut payload[got..], timeout_ms)?;
        if m == 0 {
            break;
        }
        got += m;
    }
    Ok((cmd, arg0, arg1, payload))
}

fn configure_adb_cmd(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn connect_adb_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    signer: Option<&mut dyn AdbSigner>,
) -> Result<(u8, u8, usize), String> {
    let iface = dev
        .interfaces
        .iter()
        .find(|i| i.class == 0xFF && i.subclass == 0x42 && i.protocol == 0x01)
        .map(|i| i.iface_num)
        .ok_or_else(|| "ADB USB interface not found".to_string())?;

    handle.claim_interface(iface, true)?;
    let (ep_in, ep_out) = handle
        .endpoints(iface)
        .ok_or_else(|| "ADB bulk endpoints missing".to_string())?;

    write_adb_pkt(
        handle,
        ep_out,
        ADB_CNXN,
        ADB_VERSION,
        ADB_MAXDATA,
        b"host::rk-rescue\0",
        3000,
    )?;
    let (mut cmd, mut arg0, mut peer_maxdata, mut data) = read_adb_pkt(handle, ep_in, 4000)?;
    if cmd == ADB_AUTH && arg0 == ADB_AUTH_TOKEN {
        let Some(signer) = signer else {
            return Err("Device requires authenticated ADB; please use host 'adb' CLI".into());
        };
        let sig = signer.sign_token(&data)?;
        write_adb_pkt(
            handle,
            ep_out,
            ADB_AUTH,
            ADB_AUTH_SIGNATURE,
            0,
            &sig,
            3000,
        )?;
        let next = read_adb_pkt(handle, ep_in, 4000)?;
        cmd = next.0;
        arg0 = next.1;
        peer_maxdata = next.2;
        data = next.3;

        if cmd == ADB_AUTH && arg0 == ADB_AUTH_TOKEN {
            let _ = data;
            let pubkey = signer.public_key_adb()?;
            write_adb_pkt(
                handle,
                ep_out,
                ADB_AUTH,
                ADB_AUTH_RSAPUBLICKEY,
                0,
                &pubkey,
                3000,
            )?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                match read_adb_pkt(handle, ep_in, 3000) {
                    Ok((c, _a0, a1, _)) => {
                        cmd = c;
                        peer_maxdata = a1;
                        if cmd == ADB_CNXN {
                            break;
                        }
                        if std::time::Instant::now() > deadline {
                            return Err("Timed out waiting for ADB authorization on device".into());
                        }
                    }
                    Err(e) => {
                        if std::time::Instant::now() > deadline {
                            return Err(format!(
                                "Timed out waiting for ADB authorization on device ({e})"
                            ));
                        }
                    }
                }
            }
        }
    }
    if cmd != ADB_CNXN {
        return Err("Device requires authenticated ADB; please use host 'adb' CLI".into());
    }

    let max_payload = if peer_maxdata == 0 {
        4096
    } else {
        (peer_maxdata as usize).clamp(1024, ADB_MAXDATA as usize)
    };
    Ok((ep_in, ep_out, max_payload))
}

pub fn send_adb_service_with_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    service: &str,
    signer: Option<&mut dyn AdbSigner>,
) -> Result<String, String> {
    let (ep_in, ep_out, _max_payload) = connect_adb_handle(dev, handle, signer)?;

    let svc = format!("{service}\0");
    write_adb_pkt(handle, ep_out, ADB_OPEN, 1, 0, svc.as_bytes(), 3000)?;

    let stream_timeout_ms = if service.starts_with("reboot:") {
        3000
    } else {
        60_000
    };
    const MAX_SHELL_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
    let mut output = Vec::new();
    for _ in 0..65_536 {
        let Ok((c, a0, a1, data)) = read_adb_pkt(handle, ep_in, stream_timeout_ms) else {
            break;
        };
        match c {
            ADB_OKAY => {}
            ADB_WRTE => {
                if output.len() < MAX_SHELL_OUTPUT_BYTES {
                    let remain = MAX_SHELL_OUTPUT_BYTES - output.len();
                    let take = data.len().min(remain);
                    output.extend_from_slice(&data[..take]);
                }
                let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 1000);
            }
            ADB_CLSE => {
                let _ = (a1, write_adb_pkt(handle, ep_out, ADB_CLSE, 1, a0, &[], 1000));
                break;
            }
            _ => break,
        }
    }
    Ok(String::from_utf8_lossy(&output).to_string())
}

fn parse_sync_fail(rx_buf: &[u8]) -> Option<String> {
    if rx_buf.len() >= 8 && &rx_buf[0..4] == b"FAIL" {
        let msg_len = u32::from_le_bytes(rx_buf[4..8].try_into().unwrap()) as usize;
        if rx_buf.len() >= 8 + msg_len {
            let msg = String::from_utf8_lossy(&rx_buf[8..8 + msg_len]);
            return Some(format!("ADB sync push failed: {msg}"));
        }
    }
    None
}

pub fn rescue_push_reader_with_handle<R: std::io::Read>(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    reader: &mut R,
    remote_path: &str,
    mode: u32,
) -> Result<u64, String> {
    if remote_path.is_empty() {
        return Err("Remote path for ADB sync push cannot be empty".into());
    }

    let (ep_in, ep_out, max_payload) = connect_adb_handle(dev, handle, None)?;
    write_adb_pkt(handle, ep_out, ADB_OPEN, 1, 0, b"sync:\0", 5000)?;

    let remote_id = loop {
        let (c, a0, _a1, _data) = read_adb_pkt(handle, ep_in, 5000)?;
        match c {
            ADB_OKAY => break a0,
            ADB_CLSE => return Err("ADB sync service rejected by device".into()),
            _ => {
                return Err(format!(
                    "Unexpected ADB packet waiting for sync open: 0x{c:08x}"
                ));
            }
        }
    };

    let mut tx_buf: Vec<u8> = Vec::with_capacity(max_payload * 2);
    let mut rx_buf: Vec<u8> = Vec::new();

    let flush_tx = |handle: &mut dyn UsbHandle,
                    tx_buf: &mut Vec<u8>,
                    rx_buf: &mut Vec<u8>,
                    flush_all: bool|
     -> Result<(), String> {
        while tx_buf.len() >= max_payload || (flush_all && !tx_buf.is_empty()) {
            let take = tx_buf.len().min(max_payload);
            let chunk: Vec<u8> = tx_buf.drain(..take).collect();
            write_adb_pkt(handle, ep_out, ADB_WRTE, 1, remote_id, &chunk, 10_000)?;
            loop {
                let (c, a0, _a1, data) = read_adb_pkt(handle, ep_in, 15_000)?;
                match c {
                    ADB_OKAY => break,
                    ADB_WRTE => {
                        rx_buf.extend_from_slice(&data);
                        let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 2000);
                        if let Some(err_msg) = parse_sync_fail(rx_buf) {
                            let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
                            return Err(err_msg);
                        }
                    }
                    ADB_CLSE => {
                        if let Some(err_msg) = parse_sync_fail(rx_buf) {
                            return Err(err_msg);
                        }
                        return Err("ADB sync stream closed prematurely".into());
                    }
                    _ => {
                        return Err(format!(
                            "Unexpected ADB packet during sync push: 0x{c:08x}"
                        ));
                    }
                }
            }
        }
        Ok(())
    };

    // 1. SEND <remote_path>,<mode>
    let file_mode = 0o100000 | (if mode == 0 { 0o644 } else { mode & 0o777 });
    let spec = format!("{remote_path},{file_mode}");
    tx_buf.extend_from_slice(b"SEND");
    tx_buf.extend_from_slice(&(spec.len() as u32).to_le_bytes());
    tx_buf.extend_from_slice(spec.as_bytes());
    flush_tx(handle, &mut tx_buf, &mut rx_buf, false)?;

    // 2. DATA chunks
    let mut read_buf = vec![0u8; 32 * 1024];
    let mut total_sent = 0u64;
    loop {
        let n = loop {
            match reader.read(&mut read_buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("read upload source: {e}")),
            }
        };
        if n == 0 {
            break;
        }
        tx_buf.extend_from_slice(b"DATA");
        tx_buf.extend_from_slice(&(n as u32).to_le_bytes());
        tx_buf.extend_from_slice(&read_buf[..n]);
        total_sent += n as u64;
        flush_tx(handle, &mut tx_buf, &mut rx_buf, false)?;
    }

    // 3. DONE <mtime=0>
    tx_buf.extend_from_slice(b"DONE");
    tx_buf.extend_from_slice(&0u32.to_le_bytes());
    flush_tx(handle, &mut tx_buf, &mut rx_buf, true)?;

    // 4. Read final OKAY / FAIL response
    loop {
        if rx_buf.len() >= 8 {
            if &rx_buf[0..4] == b"OKAY" {
                let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
                return Ok(total_sent);
            }
            if &rx_buf[0..4] == b"FAIL" {
                let msg_len = u32::from_le_bytes(rx_buf[4..8].try_into().unwrap()) as usize;
                if rx_buf.len() >= 8 + msg_len {
                    let msg = String::from_utf8_lossy(&rx_buf[8..8 + msg_len]);
                    let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
                    return Err(format!("ADB sync push failed: {msg}"));
                }
            } else {
                let tag = String::from_utf8_lossy(&rx_buf[0..4]);
                let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
                return Err(format!("Unexpected ADB sync status: {tag}"));
            }
        }
        let (c, a0, _a1, data) = read_adb_pkt(handle, ep_in, 20_000)?;
        match c {
            ADB_WRTE => {
                rx_buf.extend_from_slice(&data);
                let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 2000);
            }
            ADB_OKAY => {}
            ADB_CLSE => {
                if let Some(err_msg) = parse_sync_fail(&rx_buf) {
                    return Err(err_msg);
                }
                if rx_buf.len() >= 4 && &rx_buf[0..4] == b"OKAY" {
                    return Ok(total_sent);
                }
                return Err("ADB sync stream closed before status response".into());
            }
            _ => {
                return Err(format!(
                    "Unexpected ADB packet waiting for sync status: 0x{c:08x}"
                ));
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
fn base_host_adb_cmd(dev: &UsbDeviceInfo) -> Command {
    let mut cmd = Command::new("adb");
    configure_adb_cmd(&mut cmd);
    #[cfg(unix)]
    cmd.env("ADB_VENDOR_KEYS", "/dev/null");
    if let Some(serial) = &dev.serial {
        if !serial.is_empty() {
            cmd.args(["-s", serial]);
        }
    }
    cmd
}

/// Returns true only when the host `adb` binary cannot talk to the target device
/// (missing server/device, offline, protocol fault), so falling back to raw USB is safe.
/// Remote command failures (non-zero shell exit code, EROFS on push, etc.) return false
/// so we NEVER yank USB Interface 1 away from an active host `adb` daemon.
#[cfg(not(target_os = "android"))]
fn is_host_adb_unavailable(stderr: &str) -> bool {
    let low = stderr.to_ascii_lowercase();
    low.contains("no devices/emulators found")
        || low.contains("device not found")
        || low.contains("device offline")
        || low.contains("device unauthorized")
        || low.contains("protocol fault")
        || low.contains("cannot connect to daemon")
        || low.contains("closed")
        || (low.contains("device '") && low.contains("' not found"))
        || low.contains("more than one device/emulator")
}

#[cfg(not(target_os = "android"))]
struct TempPushFile(std::path::PathBuf);

#[cfg(not(target_os = "android"))]
impl TempPushFile {
    fn create(prefix: &str) -> Result<Self, String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "{prefix}_{}_{}.tmp",
            std::process::id(),
            id
        ));
        Ok(Self(path))
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(not(target_os = "android"))]
impl Drop for TempPushFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(not(target_os = "android"))]
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn rescue_push_file(
    dev: &UsbDeviceInfo,
    local_path: &std::path::Path,
    remote_path: &str,
) -> Result<u64, String> {
    let mut f = std::fs::File::open(local_path)
        .map_err(|e| format!("open {}: {e}", local_path.display()))?;
    #[cfg_attr(target_os = "android", allow(unused_variables))]
    let total_bytes = f.metadata().map_err(|e| e.to_string())?.len();

    #[cfg(not(target_os = "android"))]
    {
        if let Ok(out) = base_host_adb_cmd(dev)
            .arg("push")
            .arg(local_path)
            .arg(remote_path)
            .output()
        {
            if out.status.success() {
                return Ok(total_bytes);
            }
            let err_s = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let out_s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let combined = if !err_s.is_empty() { err_s } else { out_s };
            if !is_host_adb_unavailable(&combined) {
                return Err(format!("adb push failed: {combined}"));
            }
        }
    }

    let mut handle = usb::open_device(dev)?;
    rescue_push_reader_with_handle(dev, &mut *handle, &mut f, remote_path, 0o644)
}

fn send_adb_service(dev: &UsbDeviceInfo, service: &str) -> Result<String, String> {
    let mut handle = usb::open_device(dev)?;
    send_adb_service_with_handle(dev, &mut *handle, service, None)
}

pub fn rescue_shell_with_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    shell_cmd: &str,
) -> Result<String, String> {
    send_adb_service_with_handle(dev, handle, &format!("shell:{shell_cmd}"), None)
}

pub fn reboot_with_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    target: &str,
    signer: Option<&mut dyn AdbSigner>,
) -> Result<(), String> {
    send_adb_service_with_handle(dev, handle, &format!("reboot:{target}"), signer).map(|_| ())
}

pub fn reboot_to_loader(dev: &UsbDeviceInfo) -> Result<(), String> {
    // Prefer host `adb` CLI if available (handles authenticated stock devices seamlessly)
    let mut cmd = Command::new("adb");
    configure_adb_cmd(&mut cmd);
    if let Some(serial) = &dev.serial {
        if !serial.is_empty() {
            cmd.args(["-s", serial]);
        }
    }
    cmd.args(["reboot", "loader"]);
    if let Ok(st) = cmd.status() {
        if st.success() {
            return Ok(());
        }
    }
    send_adb_service(dev, "reboot:loader").map(|_| ())
}

pub fn rescue_shell(dev: &UsbDeviceInfo, shell_cmd: &str) -> Result<String, String> {
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(out) = base_host_adb_cmd(dev).args(["shell", shell_cmd]).output() {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout).to_string());
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !is_host_adb_unavailable(&stderr) {
                // Host adb reached the device; remote command simply returned non-zero (e.g. exit 51/52).
                // Return its stdout directly instead of claiming raw USB and kicking host adb off Interface 1!
                return Ok(String::from_utf8_lossy(&out.stdout).to_string());
            }
        }
    }
    send_adb_service(dev, &format!("shell:{shell_cmd}"))
}

pub fn rescue_reboot(dev: &UsbDeviceInfo, mode: &str) -> Result<(), String> {
    let _ = rescue_shell(dev, &format!("rescue-ctl reboot {mode}"));
    Ok(())
}

pub fn rescue_push_reader<R: std::io::Read>(
    dev: &UsbDeviceInfo,
    reader: &mut R,
    remote_path: &str,
    mode: u32,
) -> Result<u64, String> {
    #[cfg(not(target_os = "android"))]
    {
        let tmp = TempPushFile::create("rk_rescue_push")?;
        let mut f = std::fs::File::create(tmp.path())
            .map_err(|e| format!("create temp push file: {e}"))?;
        let total = std::io::copy(reader, &mut f)
            .map_err(|e| format!("spool upload data: {e}"))?;
        let _ = f.flush();
        drop(f);

        if let Ok(out) = base_host_adb_cmd(dev)
            .arg("push")
            .arg(tmp.path())
            .arg(remote_path)
            .output()
        {
            if out.status.success() {
                let perm = mode & 0o777;
                if perm != 0 && perm != 0o644 {
                    let _ = rescue_shell(
                        dev,
                        &format!("chmod {:o} {}", perm, sh_single_quote(remote_path)),
                    );
                }
                return Ok(total);
            }
            let err_s = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let out_s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let combined = if !err_s.is_empty() { err_s } else { out_s };
            if !is_host_adb_unavailable(&combined) {
                return Err(format!("adb push failed: {combined}"));
            }
        }

        let mut rf = std::fs::File::open(tmp.path())
            .map_err(|e| format!("reopen temp push file: {e}"))?;
        let mut handle = usb::open_device(dev)?;
        return rescue_push_reader_with_handle(dev, &mut *handle, &mut rf, remote_path, mode);
    }
    #[cfg(target_os = "android")]
    {
        let mut handle = usb::open_device(dev)?;
        rescue_push_reader_with_handle(dev, &mut *handle, reader, remote_path, mode)
    }
}

fn open_sync_stream(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
) -> Result<(u8, u8, usize, u32), String> {
    let (ep_in, ep_out, max_payload) = connect_adb_handle(dev, handle, None)?;
    write_adb_pkt(handle, ep_out, ADB_OPEN, 1, 0, b"sync:\0", 5000)?;
    let remote_id = loop {
        let (c, a0, _a1, _data) = read_adb_pkt(handle, ep_in, 5000)?;
        match c {
            ADB_OKAY => break a0,
            ADB_CLSE => return Err("ADB sync service rejected by device".into()),
            _ => {
                return Err(format!(
                    "Unexpected ADB packet waiting for sync open: 0x{c:08x}"
                ));
            }
        }
    };
    Ok((ep_in, ep_out, max_payload, remote_id))
}

fn sync_send_req(
    handle: &mut dyn UsbHandle,
    ep_in: u8,
    ep_out: u8,
    remote_id: u32,
    tag: &[u8; 4],
    path: &str,
    rx_buf: &mut Vec<u8>,
) -> Result<(), String> {
    let pb = path.as_bytes();
    let mut req = Vec::with_capacity(8 + pb.len());
    req.extend_from_slice(tag);
    req.extend_from_slice(&(pb.len() as u32).to_le_bytes());
    req.extend_from_slice(pb);
    write_adb_pkt(handle, ep_out, ADB_WRTE, 1, remote_id, &req, 5000)?;
    loop {
        let (c, a0, _a1, data) = read_adb_pkt(handle, ep_in, 10_000)?;
        match c {
            ADB_OKAY => return Ok(()),
            ADB_WRTE => {
                rx_buf.extend_from_slice(&data);
                let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 2000);
            }
            ADB_CLSE => return Err("ADB sync stream closed during request".into()),
            _ => return Err(format!("Unexpected ADB packet in sync request: 0x{c:08x}")),
        }
    }
}

fn sync_read_more(
    handle: &mut dyn UsbHandle,
    ep_in: u8,
    ep_out: u8,
    rx_buf: &mut Vec<u8>,
) -> Result<bool, String> {
    loop {
        let (c, a0, _a1, data) = read_adb_pkt(handle, ep_in, 20_000)?;
        match c {
            ADB_WRTE => {
                rx_buf.extend_from_slice(&data);
                let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 2000);
                return Ok(false);
            }
            ADB_OKAY => continue,
            ADB_CLSE => {
                let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, a0, &[], 1000);
                return Ok(true);
            }
            _ => return Err(format!("Unexpected ADB packet in sync read: 0x{c:08x}")),
        }
    }
}

pub fn rescue_sync_list_with_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    remote_dir: &str,
) -> Result<Vec<AdbDirEntry>, String> {
    let (ep_in, ep_out, _max_payload, remote_id) = open_sync_stream(dev, handle)?;
    let mut rx_buf: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    let mut closed = false;
    sync_send_req(handle, ep_in, ep_out, remote_id, b"LIST", remote_dir, &mut rx_buf)?;

    let mut entries = Vec::new();
    loop {
        while rx_buf.len() - pos < 4 && !closed {
            closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
        }
        if rx_buf.len() - pos < 4 {
            break;
        }
        let mut tag = [0u8; 4];
        tag.copy_from_slice(&rx_buf[pos..pos + 4]);
        pos += 4;

        if &tag == b"DONE" {
            while rx_buf.len() - pos < 16 && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            break;
        } else if &tag == b"DENT" {
            while rx_buf.len() - pos < 16 && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            if rx_buf.len() - pos < 16 {
                return Err("Truncated ADB sync DENT header".into());
            }
            let mode = u32::from_le_bytes(rx_buf[pos..pos + 4].try_into().unwrap());
            let size = u32::from_le_bytes(rx_buf[pos + 4..pos + 8].try_into().unwrap()) as u64;
            let mtime = u32::from_le_bytes(rx_buf[pos + 8..pos + 12].try_into().unwrap());
            let name_len = u32::from_le_bytes(rx_buf[pos + 12..pos + 16].try_into().unwrap()) as usize;
            pos += 16;
            while rx_buf.len() - pos < name_len && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            if rx_buf.len() - pos < name_len {
                return Err("Truncated ADB sync DENT filename".into());
            }
            let name = String::from_utf8_lossy(&rx_buf[pos..pos + name_len]).to_string();
            pos += name_len;
            if pos >= 65536 {
                rx_buf.drain(..pos);
                pos = 0;
            }
            if name == "." || name == ".." {
                continue;
            }
            let ftype = mode & 0xf000;
            entries.push(AdbDirEntry {
                name,
                mode,
                size,
                mtime,
                is_dir: ftype == 0x4000,
                is_symlink: ftype == 0xa000,
            });
        } else if &tag == b"FAIL" {
            while rx_buf.len() - pos < 4 && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            let msg_len = if rx_buf.len() - pos >= 4 {
                let l = u32::from_le_bytes(rx_buf[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                l
            } else {
                0
            };
            while rx_buf.len() - pos < msg_len && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            let avail = (rx_buf.len() - pos).min(msg_len);
            let msg = String::from_utf8_lossy(&rx_buf[pos..pos + avail]).to_string();
            let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
            return Err(format!("ADB sync LIST failed: {msg}"));
        } else {
            break;
        }
    }

    let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
    Ok(entries)
}

pub fn rescue_sync_list(dev: &UsbDeviceInfo, remote_dir: &str) -> Result<Vec<AdbDirEntry>, String> {
    #[cfg(not(target_os = "android"))]
    {
        let qdir = sh_single_quote(remote_dir);
        let script = format!(
            "if [ ! -d {qdir} ]; then printf '__RK_ERR_NOTDIR__\\n'; exit 1; fi; for f in {qdir}/* {qdir}/.*; do [ -e \"$f\" ] || [ -L \"$f\" ] || continue; b=$(basename \"$f\"); [ \"$b\" = '.' ] || [ \"$b\" = '..' ] && continue; stat -c '%f %s %Y %n' \"$f\" 2>/dev/null; done; printf '__RK_LIST_OK__\\n'"
        );
        if let Ok(out) = base_host_adb_cmd(dev).args(["shell", &script]).output() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !is_host_adb_unavailable(&stderr) {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if stdout.contains("__RK_ERR_NOTDIR__") {
                    return Err(format!("ADB sync LIST failed: Not a directory: {remote_dir}"));
                }
                if stdout.contains("__RK_LIST_OK__") {
                    let prefix = remote_dir.trim_end_matches('/');
                    let mut entries = Vec::new();
                    for line in stdout.lines() {
                        let line = line.trim_end_matches('\r');
                        if line.is_empty() || line == "__RK_LIST_OK__" {
                            continue;
                        }
                        let mut parts = line.splitn(4, ' ');
                        let (Some(mode_hex), Some(size_s), Some(mtime_s), Some(full_p)) =
                            (parts.next(), parts.next(), parts.next(), parts.next())
                        else {
                            continue;
                        };
                        let Ok(mode) = u32::from_str_radix(mode_hex, 16) else {
                            continue;
                        };
                        let Ok(size) = size_s.parse::<u64>() else {
                            continue;
                        };
                        let mtime = mtime_s.parse::<u32>().unwrap_or(0);
                        let name = full_p
                            .strip_prefix(prefix)
                            .and_then(|r| r.strip_prefix('/'))
                            .or_else(|| full_p.rsplit('/').next())
                            .unwrap_or(full_p)
                            .to_string();
                        if name.is_empty() || name == "." || name == ".." {
                            continue;
                        }
                        let ftype = mode & 0xf000;
                        entries.push(AdbDirEntry {
                            name,
                            mode,
                            size,
                            mtime,
                            is_dir: ftype == 0x4000,
                            is_symlink: ftype == 0xa000,
                        });
                    }
                    return Ok(entries);
                }
            }
        }
    }
    let mut handle = usb::open_device(dev)?;
    rescue_sync_list_with_handle(dev, &mut *handle, remote_dir)
}

pub fn rescue_sync_pull_with_handle<W: Write>(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    remote_path: &str,
    writer: &mut W,
) -> Result<(u64, String), String> {
    let (ep_in, ep_out, _max_payload, remote_id) = open_sync_stream(dev, handle)?;
    let mut rx_buf: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    let mut closed = false;
    sync_send_req(handle, ep_in, ep_out, remote_id, b"RECV", remote_path, &mut rx_buf)?;

    let mut hasher = Sha256::new();
    let mut total = 0u64;

    loop {
        while rx_buf.len() - pos < 8 && !closed {
            closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
        }
        if rx_buf.len() - pos < 8 {
            break;
        }
        let mut tag = [0u8; 4];
        tag.copy_from_slice(&rx_buf[pos..pos + 4]);
        let len = u32::from_le_bytes(rx_buf[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;

        if &tag == b"DATA" {
            let mut need = len;
            while need > 0 {
                if rx_buf.len() == pos {
                    rx_buf.clear();
                    pos = 0;
                    if closed {
                        return Err("ADB sync RECV stream ended prematurely".into());
                    }
                    closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
                    continue;
                }
                let take = (rx_buf.len() - pos).min(need);
                let chunk = &rx_buf[pos..pos + take];
                hasher.update(chunk);
                writer
                    .write_all(chunk)
                    .map_err(|e| format!("write pulled data: {e}"))?;
                pos += take;
                total += take as u64;
                need -= take;
            }
            if pos >= 65536 {
                rx_buf.drain(..pos);
                pos = 0;
            }
        } else if &tag == b"DONE" {
            break;
        } else if &tag == b"FAIL" {
            while rx_buf.len() - pos < len && !closed {
                closed = sync_read_more(handle, ep_in, ep_out, &mut rx_buf)?;
            }
            let avail = (rx_buf.len() - pos).min(len);
            let msg = String::from_utf8_lossy(&rx_buf[pos..pos + avail]).to_string();
            let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
            return Err(format!("ADB sync RECV failed: {msg}"));
        } else {
            let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
            return Err(format!(
                "Unexpected ADB sync RECV tag: {:?}",
                String::from_utf8_lossy(&tag)
            ));
        }
    }

    let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, remote_id, &[], 1000);
    let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((total, digest))
}

pub fn rescue_sync_pull_to_writer<W: Write>(
    dev: &UsbDeviceInfo,
    remote_path: &str,
    writer: &mut W,
) -> Result<(u64, String), String> {
    #[cfg(not(target_os = "android"))]
    {
        let tmp = TempPushFile::create("rk_rescue_pull")?;
        if let Ok(out) = base_host_adb_cmd(dev)
            .arg("pull")
            .arg(remote_path)
            .arg(tmp.path())
            .output()
        {
            if out.status.success() {
                let mut f = std::fs::File::open(tmp.path())
                    .map_err(|e| format!("open pulled temp file: {e}"))?;
                let mut hasher = Sha256::new();
                let mut total = 0u64;
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = std::io::Read::read(&mut f, &mut buf)
                        .map_err(|e| format!("read pulled temp file: {e}"))?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    writer
                        .write_all(&buf[..n])
                        .map_err(|e| format!("write pulled data: {e}"))?;
                    total += n as u64;
                }
                let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
                return Ok((total, digest));
            }
            let err_s = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let out_s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let combined = if !err_s.is_empty() { err_s } else { out_s };
            if !is_host_adb_unavailable(&combined) {
                return Err(format!("adb pull failed: {combined}"));
            }
        }
    }
    let mut handle = usb::open_device(dev)?;
    rescue_sync_pull_with_handle(dev, &mut *handle, remote_path, writer)
}

pub fn pick_dd_block_size(size_bytes: u64) -> (u64, u64) {
    for bs in [
        1_048_576u64,
        524_288,
        262_144,
        131_072,
        65_536,
        32_768,
        16_384,
        8_192,
        4_096,
        512,
    ] {
        if size_bytes >= bs && size_bytes % bs == 0 {
            return (bs, size_bytes / bs);
        }
    }
    (512, (size_bytes + 511) / 512)
}

pub fn rescue_pull_block_with_handle<W: Write>(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    dev_path: &str,
    size_bytes: u64,
    writer: &mut W,
) -> Result<(u64, String), String> {
    if !dev_path.starts_with("/dev/")
        || !dev_path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-'))
    {
        return Err(format!("Invalid block device path: {dev_path}"));
    }

    let (ep_in, ep_out, _max_payload) = connect_adb_handle(dev, handle, None)?;
    let (bs, count) = pick_dd_block_size(size_bytes);
    let svc = format!(
        "shell:stty raw -echo 2>/dev/null || true; printf '__RKRAW_STREAM__'; dd if='{dev_path}' bs={bs} count={count} status=none 2>/dev/null\0"
    );
    write_adb_pkt(handle, ep_out, ADB_OPEN, 1, 0, svc.as_bytes(), 8000)?;

    const MAGIC: &[u8] = b"__RKRAW_STREAM__";
    let mut prefix = Vec::new();
    let mut magic_found = false;
    let mut received = 0u64;
    let mut hasher = Sha256::new();

    loop {
        let (c, a0, _a1, data) = read_adb_pkt(handle, ep_in, 30_000)?;
        match c {
            ADB_OKAY => continue,
            ADB_WRTE => {
                let _ = write_adb_pkt(handle, ep_out, ADB_OKAY, 1, a0, &[], 3000);
                if !magic_found {
                    prefix.extend_from_slice(&data);
                    if let Some(idx) = prefix.windows(MAGIC.len()).position(|w| w == MAGIC) {
                        magic_found = true;
                        let rest = &prefix[idx + MAGIC.len()..];
                        let take = (rest.len() as u64).min(size_bytes - received) as usize;
                        if take > 0 {
                            hasher.update(&rest[..take]);
                            writer
                                .write_all(&rest[..take])
                                .map_err(|e| format!("write block stream: {e}"))?;
                            received += take as u64;
                        }
                        prefix.clear();
                    } else if prefix.len() > 4096 {
                        return Err("ADB raw block stream missing magic header".into());
                    }
                } else if received < size_bytes {
                    let take = (data.len() as u64).min(size_bytes - received) as usize;
                    if take > 0 {
                        hasher.update(&data[..take]);
                        writer
                            .write_all(&data[..take])
                            .map_err(|e| format!("write block stream: {e}"))?;
                        received += take as u64;
                    }
                }
            }
            ADB_CLSE => {
                let _ = write_adb_pkt(handle, ep_out, ADB_CLSE, 1, a0, &[], 1000);
                break;
            }
            _ => break,
        }
    }

    if !magic_found {
        return Err("ADB raw block stream ended without magic header".into());
    }
    if received != size_bytes {
        return Err(format!(
            "ADB raw block stream truncated: got {received} B, expected {size_bytes} B"
        ));
    }
    let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((received, digest))
}

pub fn rescue_pull_block_to_writer<W: Write>(
    dev: &UsbDeviceInfo,
    dev_path: &str,
    size_bytes: u64,
    writer: &mut W,
) -> Result<(u64, String), String> {
    #[cfg(not(target_os = "android"))]
    {
        if !dev_path.starts_with("/dev/")
            || !dev_path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-'))
        {
            return Err(format!("Invalid block device path: {dev_path}"));
        }
        let (bs, count) = pick_dd_block_size(size_bytes);
        let shell_cmd = format!(
            "stty raw -echo 2>/dev/null || true; printf '__RKRAW_STREAM__'; dd if='{dev_path}' bs={bs} count={count} 2>/dev/null"
        );
        if let Ok(mut child) = base_host_adb_cmd(dev)
            .args(["shell", &shell_cmd])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            const MAGIC: &[u8] = b"__RKRAW_STREAM__";
            let mut stdout = child.stdout.take().unwrap();
            let mut stderr = child.stderr.take().unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let mut prefix = Vec::new();
            let mut magic_found = false;
            let mut received = 0u64;
            let mut hasher = Sha256::new();
            let mut read_err = None;

            loop {
                match std::io::Read::read(&mut stdout, &mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let data = &buf[..n];
                        if !magic_found {
                            prefix.extend_from_slice(data);
                            if let Some(idx) = prefix.windows(MAGIC.len()).position(|w| w == MAGIC) {
                                magic_found = true;
                                let rest = &prefix[idx + MAGIC.len()..];
                                let take = (rest.len() as u64).min(size_bytes - received) as usize;
                                if take > 0 {
                                    hasher.update(&rest[..take]);
                                    writer
                                        .write_all(&rest[..take])
                                        .map_err(|e| format!("write block stream: {e}"))?;
                                    received += take as u64;
                                }
                                prefix.clear();
                            } else if prefix.len() > 4096 {
                                let _ = child.kill();
                                let _ = child.wait();
                                return Err("ADB raw block stream missing magic header".into());
                            }
                        } else if received < size_bytes {
                            let take = (data.len() as u64).min(size_bytes - received) as usize;
                            if take > 0 {
                                hasher.update(&data[..take]);
                                writer
                                    .write_all(&data[..take])
                                    .map_err(|e| format!("write block stream: {e}"))?;
                                received += take as u64;
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        read_err = Some(e.to_string());
                        break;
                    }
                }
            }
            let _ = child.wait();
            let mut err_buf = String::new();
            let _ = std::io::Read::read_to_string(&mut stderr, &mut err_buf);
            if magic_found {
                if let Some(e) = read_err {
                    return Err(format!("read adb block stream: {e}"));
                }
                if received != size_bytes {
                    return Err(format!(
                        "ADB raw block stream truncated: got {received} B, expected {size_bytes} B"
                    ));
                }
                let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
                return Ok((received, digest));
            }
            if !is_host_adb_unavailable(&err_buf) {
                return Err(format!(
                    "ADB raw block stream ended without magic header{}",
                    if err_buf.trim().is_empty() {
                        String::new()
                    } else {
                        format!(": {}", err_buf.trim())
                    }
                ));
            }
        }
    }
    let mut handle = usb::open_device(dev)?;
    rescue_pull_block_with_handle(dev, &mut *handle, dev_path, size_bytes, writer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::{DeviceMode, UsbInterfaceDesc};
    use std::collections::VecDeque;

    struct MockAdbSigner;
    impl AdbSigner for MockAdbSigner {
        fn sign_token(&mut self, token: &[u8]) -> Result<Vec<u8>, String> {
            assert_eq!(token.len(), 20);
            Ok(vec![0xAB; 256])
        }
        fn public_key_adb(&mut self) -> Result<Vec<u8>, String> {
            Ok(b"PUBKEY rkrescue@android\0".to_vec())
        }
    }

    struct MockAdbHandle {
        rx_queue: VecDeque<Vec<u8>>,
        tx_cmds: Vec<(u32, u32, Vec<u8>)>,
        pending_hdr: Option<(u32, u32)>,
    }

    impl MockAdbHandle {
        fn push_pkt(&mut self, cmd: u32, arg0: u32, arg1: u32, data: &[u8]) {
            self.rx_queue.push_back(adb_hdr(cmd, arg0, arg1, data).to_vec());
            if !data.is_empty() {
                self.rx_queue.push_back(data.to_vec());
            }
        }
    }

    impl UsbHandle for MockAdbHandle {
        fn claim_interface(&mut self, _: u8, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn control_out(&mut self, _: u8, _: u8, _: u16, _: u16, _: &[u8], _: u32) -> Result<usize, String> {
            Ok(0)
        }
        fn bulk_write(&mut self, _: u8, data: &[u8], _: u32) -> Result<usize, String> {
            if let Some((cmd, arg0)) = self.pending_hdr.take() {
                self.tx_cmds.push((cmd, arg0, data.to_vec()));
            } else if data.len() == 24 {
                let cmd = u32::from_le_bytes(data[0..4].try_into().unwrap());
                let arg0 = u32::from_le_bytes(data[4..8].try_into().unwrap());
                let len = u32::from_le_bytes(data[12..16].try_into().unwrap());
                if len > 0 {
                    self.pending_hdr = Some((cmd, arg0));
                } else {
                    self.tx_cmds.push((cmd, arg0, vec![]));
                }
            }
            Ok(data.len())
        }
        fn bulk_read(&mut self, _: u8, buf: &mut [u8], _: u32) -> Result<usize, String> {
            let p = self.rx_queue.pop_front().ok_or_else(|| "eof".to_string())?;
            let n = p.len().min(buf.len());
            buf[..n].copy_from_slice(&p[..n]);
            Ok(n)
        }
        fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
            if iface == 1 { Some((0x82, 0x02)) } else { None }
        }
    }

    #[test]
    fn adb_auth_token_signature_pubkey_handshake() {
        let dev = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x0011,
            bcd_usb: 0x0200,
            mode: DeviceMode::StockAdb,
            product: None,
            serial: None,
            bus_num: 0,
            dev_addr: 0,
            sysfs_path: String::new(),
            interfaces: vec![UsbInterfaceDesc {
                iface_num: 1,
                class: 0xFF,
                subclass: 0x42,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x82),
                ep_out: Some(0x02),
            }],
        };
        let mut h = MockAdbHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        h.push_pkt(ADB_AUTH, ADB_AUTH_TOKEN, 0, &[0x11; 20]);
        h.push_pkt(ADB_AUTH, ADB_AUTH_TOKEN, 0, &[0x22; 20]);
        h.push_pkt(ADB_CNXN, ADB_VERSION, ADB_MAXDATA, b"device::\0");
        h.push_pkt(ADB_OKAY, 9, 1, &[]);
        h.push_pkt(ADB_WRTE, 9, 1, b"ok\n");
        h.push_pkt(ADB_CLSE, 9, 1, &[]);

        let mut signer = MockAdbSigner;
        let out = send_adb_service_with_handle(&dev, &mut h, "reboot:loader", Some(&mut signer)).unwrap();
        assert_eq!(out, "ok\n");
        assert_eq!(h.tx_cmds[0].0, ADB_CNXN);
        assert_eq!((h.tx_cmds[1].0, h.tx_cmds[1].1), (ADB_AUTH, ADB_AUTH_SIGNATURE));
        assert_eq!(h.tx_cmds[1].2.len(), 256);
        assert_eq!((h.tx_cmds[2].0, h.tx_cmds[2].1), (ADB_AUTH, ADB_AUTH_RSAPUBLICKEY));
        assert_eq!(h.tx_cmds[2].2, b"PUBKEY rkrescue@android\0");
        assert_eq!(h.tx_cmds[3].0, ADB_OPEN);
        assert_eq!(h.tx_cmds[3].2, b"reboot:loader\0");
    }

    #[test]
    fn adb_sync_push_chunks_respect_4096_maxdata_and_verify_stream() {
        let dev = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x0011,
            bcd_usb: 0x0200,
            mode: DeviceMode::RescueMtpAdb,
            product: None,
            serial: None,
            bus_num: 0,
            dev_addr: 0,
            sysfs_path: String::new(),
            interfaces: vec![UsbInterfaceDesc {
                iface_num: 1,
                class: 0xFF,
                subclass: 0x42,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x82),
                ep_out: Some(0x02),
            }],
        };

        struct SyncMockHandle {
            rx_queue: VecDeque<Vec<u8>>,
            tx_cmds: Vec<(u32, u32, Vec<u8>)>,
            pending_hdr: Option<(u32, u32)>,
        }
        impl SyncMockHandle {
            fn push_pkt(&mut self, cmd: u32, arg0: u32, arg1: u32, data: &[u8]) {
                self.rx_queue.push_back(adb_hdr(cmd, arg0, arg1, data).to_vec());
                if !data.is_empty() {
                    self.rx_queue.push_back(data.to_vec());
                }
            }
        }
        impl UsbHandle for SyncMockHandle {
            fn claim_interface(&mut self, _: u8, _: bool) -> Result<(), String> {
                Ok(())
            }
            fn control_out(&mut self, _: u8, _: u8, _: u16, _: u16, _: &[u8], _: u32) -> Result<usize, String> {
                Ok(0)
            }
            fn bulk_write(&mut self, _: u8, data: &[u8], _: u32) -> Result<usize, String> {
                if let Some((cmd, arg0)) = self.pending_hdr.take() {
                    self.tx_cmds.push((cmd, arg0, data.to_vec()));
                    if cmd == ADB_WRTE {
                        assert!(data.len() <= 4096, "ADB_WRTE exceeded 4096: {}", data.len());
                        self.push_pkt(ADB_OKAY, 7, 1, &[]);
                    }
                } else if data.len() == 24 {
                    let cmd = u32::from_le_bytes(data[0..4].try_into().unwrap());
                    let arg0 = u32::from_le_bytes(data[4..8].try_into().unwrap());
                    let len = u32::from_le_bytes(data[12..16].try_into().unwrap());
                    if len > 0 {
                        self.pending_hdr = Some((cmd, arg0));
                    } else {
                        self.tx_cmds.push((cmd, arg0, vec![]));
                    }
                }
                Ok(data.len())
            }
            fn bulk_read(&mut self, _: u8, buf: &mut [u8], _: u32) -> Result<usize, String> {
                if self.rx_queue.is_empty() {
                    self.push_pkt(ADB_WRTE, 7, 1, b"OKAY\0\0\0\0");
                }
                let p = self.rx_queue.pop_front().ok_or_else(|| "eof".to_string())?;
                let n = p.len().min(buf.len());
                buf[..n].copy_from_slice(&p[..n]);
                Ok(n)
            }
            fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
                if iface == 1 { Some((0x82, 0x02)) } else { None }
            }
        }

        let mut h = SyncMockHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        h.push_pkt(ADB_CNXN, ADB_VERSION, 4096, b"device::\0");
        h.push_pkt(ADB_OKAY, 7, 1, &[]);

        let payload: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
        let mut cursor = std::io::Cursor::new(payload.clone());
        let sent = rescue_push_reader_with_handle(
            &dev,
            &mut h,
            &mut cursor,
            "/mnt/rescue_root/userdisk/.pentoolbox_tmp/upload_1.amr",
            0o644,
        )
        .unwrap();
        assert_eq!(sent, 10_000);

        let mut stream = Vec::new();
        for (cmd, _, data) in &h.tx_cmds {
            if *cmd == ADB_WRTE {
                stream.extend_from_slice(data);
            }
        }
        assert_eq!(&stream[0..4], b"SEND");
        let spec_len = u32::from_le_bytes(stream[4..8].try_into().unwrap()) as usize;
        let spec = std::str::from_utf8(&stream[8..8 + spec_len]).unwrap();
        assert_eq!(
            spec,
            format!(
                "/mnt/rescue_root/userdisk/.pentoolbox_tmp/upload_1.amr,{}",
                0o100644
            )
        );
        let mut pos = 8 + spec_len;
        let mut received = Vec::new();
        let mut saw_done = false;
        while pos + 8 <= stream.len() {
            let tag = &stream[pos..pos + 4];
            let len = u32::from_le_bytes(stream[pos + 4..pos + 8].try_into().unwrap()) as usize;
            pos += 8;
            match tag {
                b"DATA" => {
                    received.extend_from_slice(&stream[pos..pos + len]);
                    pos += len;
                }
                b"DONE" => {
                    assert_eq!(len, 0);
                    saw_done = true;
                    break;
                }
                other => panic!("unexpected sync tag: {:?}", other),
            }
        }
        assert!(saw_done);
        assert_eq!(received, payload);
    }

    #[test]
    fn adb_sync_push_propagates_remote_fail_message() {
        let dev = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x0011,
            bcd_usb: 0x0200,
            mode: DeviceMode::RescueMtpAdb,
            product: None,
            serial: None,
            bus_num: 0,
            dev_addr: 0,
            sysfs_path: String::new(),
            interfaces: vec![UsbInterfaceDesc {
                iface_num: 1,
                class: 0xFF,
                subclass: 0x42,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x82),
                ep_out: Some(0x02),
            }],
        };
        let mut h = MockAdbHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        let reason = b"Read-only file system";
        let mut fail_pkt = Vec::new();
        fail_pkt.extend_from_slice(b"FAIL");
        fail_pkt.extend_from_slice(&(reason.len() as u32).to_le_bytes());
        fail_pkt.extend_from_slice(reason);

        h.push_pkt(ADB_CNXN, ADB_VERSION, 4096, b"device::\0");
        h.push_pkt(ADB_OKAY, 7, 1, &[]);
        h.push_pkt(ADB_OKAY, 7, 1, &[]);
        h.push_pkt(ADB_WRTE, 7, 1, &fail_pkt);

        let mut cursor = std::io::Cursor::new(b"abc".to_vec());
        let err = rescue_push_reader_with_handle(&dev, &mut h, &mut cursor, "/ro/test.amr", 0o644)
            .unwrap_err();
        assert!(
            err.contains("Read-only file system"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn adb_sync_list_and_pull_and_raw_block_stream() {
        let dev = UsbDeviceInfo {
            vid: 0x2207,
            pid: 0x0011,
            bcd_usb: 0x0200,
            mode: DeviceMode::RescueMtpAdb,
            product: None,
            serial: None,
            bus_num: 0,
            dev_addr: 0,
            sysfs_path: String::new(),
            interfaces: vec![UsbInterfaceDesc {
                iface_num: 1,
                class: 0xFF,
                subclass: 0x42,
                protocol: 0x01,
                num_endpoints: 2,
                ep_in: Some(0x82),
                ep_out: Some(0x02),
            }],
        };

        // 1. Test rescue_sync_list_with_handle
        let mut h_list = MockAdbHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        let mut list_stream = Vec::new();
        for (name, mode, size) in [(".", 0o040755u32, 0u32), ("userdata", 0o040755, 4096), ("boot.log", 0o100644, 128)] {
            list_stream.extend_from_slice(b"DENT");
            list_stream.extend_from_slice(&mode.to_le_bytes());
            list_stream.extend_from_slice(&size.to_le_bytes());
            list_stream.extend_from_slice(&1700000000u32.to_le_bytes());
            list_stream.extend_from_slice(&(name.len() as u32).to_le_bytes());
            list_stream.extend_from_slice(name.as_bytes());
        }
        list_stream.extend_from_slice(b"DONE");
        list_stream.extend_from_slice(&[0u8; 16]);

        h_list.push_pkt(ADB_CNXN, ADB_VERSION, 4096, b"device::\0");
        h_list.push_pkt(ADB_OKAY, 5, 1, &[]);
        h_list.push_pkt(ADB_OKAY, 5, 1, &[]);
        h_list.push_pkt(ADB_WRTE, 5, 1, &list_stream);

        let entries = rescue_sync_list_with_handle(&dev, &mut h_list, "/mnt/rescue_root").unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_dir && entries[0].name == "userdata");
        assert!(!entries[1].is_dir && entries[1].name == "boot.log" && entries[1].size == 128);

        // 2. Test rescue_sync_pull_with_handle
        let mut h_pull = MockAdbHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        let mut pull_stream = Vec::new();
        pull_stream.extend_from_slice(b"DATA");
        pull_stream.extend_from_slice(&3u32.to_le_bytes());
        pull_stream.extend_from_slice(b"abc");
        pull_stream.extend_from_slice(b"DONE");
        pull_stream.extend_from_slice(&0u32.to_le_bytes());

        h_pull.push_pkt(ADB_CNXN, ADB_VERSION, 4096, b"device::\0");
        h_pull.push_pkt(ADB_OKAY, 6, 1, &[]);
        h_pull.push_pkt(ADB_OKAY, 6, 1, &[]);
        h_pull.push_pkt(ADB_WRTE, 6, 1, &pull_stream);

        let mut out = Vec::new();
        let (bytes, sha) = rescue_sync_pull_with_handle(&dev, &mut h_pull, "/tmp/a.txt", &mut out).unwrap();
        assert_eq!(bytes, 3);
        assert_eq!(out, b"abc");
        assert_eq!(sha, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

        // 3. Test rescue_pull_block_with_handle
        let mut h_blk = MockAdbHandle {
            rx_queue: VecDeque::new(),
            tx_cmds: Vec::new(),
            pending_hdr: None,
        };
        let raw_blk = vec![0x5Au8; 1024];
        let mut blk_pkt = b"noise\r\n__RKRAW_STREAM__".to_vec();
        blk_pkt.extend_from_slice(&raw_blk[..400]);
        h_blk.push_pkt(ADB_CNXN, ADB_VERSION, 4096, b"device::\0");
        h_blk.push_pkt(ADB_OKAY, 8, 1, &[]);
        h_blk.push_pkt(ADB_WRTE, 8, 1, &blk_pkt);
        h_blk.push_pkt(ADB_WRTE, 8, 1, &raw_blk[400..]);
        h_blk.push_pkt(ADB_CLSE, 8, 1, &[]);

        let mut blk_out = Vec::new();
        let (b_cnt, _) = rescue_pull_block_with_handle(&dev, &mut h_blk, "/dev/mmcblk0p1", 1024, &mut blk_out).unwrap();
        assert_eq!(b_cnt, 1024);
        assert_eq!(blk_out, raw_blk);
    }

    #[test]
    fn write_adb_pkt_never_emits_zlp_on_512_or_4096_payloads() {
        struct RecordingHandle {
            writes: Vec<usize>,
        }
        impl UsbHandle for RecordingHandle {
            fn claim_interface(&mut self, _: u8, _: bool) -> Result<(), String> {
                Ok(())
            }
            fn control_out(&mut self, _: u8, _: u8, _: u16, _: u16, _: &[u8], _: u32) -> Result<usize, String> {
                Ok(0)
            }
            fn bulk_write(&mut self, _: u8, data: &[u8], _: u32) -> Result<usize, String> {
                self.writes.push(data.len());
                Ok(data.len())
            }
            fn bulk_read(&mut self, _: u8, _: &mut [u8], _: u32) -> Result<usize, String> {
                Err("unused".into())
            }
            fn endpoints(&self, iface: u8) -> Option<(u8, u8)> {
                if iface == 1 { Some((0x82, 0x02)) } else { None }
            }
        }
        let mut h = RecordingHandle { writes: Vec::new() };
        write_adb_pkt(&mut h, 0x02, ADB_WRTE, 1, 2, &vec![0x42u8; 512], 1000).unwrap();
        write_adb_pkt(&mut h, 0x02, ADB_WRTE, 1, 2, &vec![0x42u8; 4096], 1000).unwrap();
        assert_eq!(h.writes, vec![24, 512, 24, 4096]);
    }
}
