use crate::usb::{self, UsbDeviceInfo, UsbHandle};
use std::process::Command;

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

/// USB ADB framing requires sending the 24-byte `amessage` header and non-empty payload
/// as two distinct USB bulk transfers.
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
        if data.len() % 512 == 0 {
            let _ = handle.bulk_write(ep_out, &[], timeout_ms);
        }
    }
    Ok(())
}

fn read_adb_pkt(handle: &mut dyn UsbHandle, ep_in: u8) -> Result<(u32, u32, u32, Vec<u8>), String> {
    let mut hdr = [0u8; 24];
    let n = handle.bulk_read(ep_in, &mut hdr, 4000)?;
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
        let m = handle.bulk_read(ep_in, &mut payload[got..], 4000)?;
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

pub fn send_adb_service_with_handle(
    dev: &UsbDeviceInfo,
    handle: &mut dyn UsbHandle,
    service: &str,
    signer: Option<&mut dyn AdbSigner>,
) -> Result<String, String> {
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
    let (mut cmd, mut arg0, _arg1, mut data) = read_adb_pkt(handle, ep_in)?;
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
        let next = read_adb_pkt(handle, ep_in)?;
        cmd = next.0;
        arg0 = next.1;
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
                match read_adb_pkt(handle, ep_in) {
                    Ok((c, _a0, _, _)) => {
                        cmd = c;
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

    let svc = format!("{service}\0");
    write_adb_pkt(handle, ep_out, ADB_OPEN, 1, 0, svc.as_bytes(), 3000)?;

    const MAX_SHELL_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
    let mut output = Vec::new();
    for _ in 0..65_536 {
        let Ok((c, a0, a1, data)) = read_adb_pkt(handle, ep_in) else {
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
    let mut cmd = Command::new("adb");
    configure_adb_cmd(&mut cmd);
    #[cfg(unix)]
    cmd.env("ADB_VENDOR_KEYS", "/dev/null");
    if let Some(serial) = &dev.serial {
        if !serial.is_empty() {
            cmd.args(["-s", serial]);
        }
    }
    if let Ok(out) = cmd.args(["shell", shell_cmd]).output() {
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).to_string());
        }
    }
    send_adb_service(dev, &format!("shell:{shell_cmd}"))
}

pub fn rescue_reboot(dev: &UsbDeviceInfo, mode: &str) -> Result<(), String> {
    let _ = rescue_shell(dev, &format!("rescue-ctl reboot {mode}"));
    Ok(())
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
}
