use crate::usb::UsbHandle;

fn read_status(handle: &mut dyn UsbHandle, ep_in: u8, timeout_ms: u32) -> Result<String, String> {
    let mut buf = [0u8; 256];
    loop {
        let n = handle.bulk_read(ep_in, &mut buf, timeout_ms)?;
        let msg = String::from_utf8_lossy(&buf[..n]).to_string();
        if let Some(rest) = msg.strip_prefix("OKAY") {
            return Ok(rest.to_string());
        } else if let Some(rest) = msg.strip_prefix("DATA") {
            return Ok(format!("DATA{rest}"));
        } else if let Some(rest) = msg.strip_prefix("FAIL") {
            return Err(format!("Fastboot FAIL: {rest}"));
        } else if msg.starts_with("INFO") || msg.starts_with("TEXT") {
            continue;
        } else {
            return Err(format!("Unexpected fastboot reply: {msg:?}"));
        }
    }
}

pub fn getvar(handle: &mut dyn UsbHandle, name: &str) -> Result<String, String> {
    handle.claim_interface(0, true)?;
    let (ep_in, ep_out) = handle
        .endpoints(0)
        .ok_or_else(|| "Fastboot device missing bulk endpoints".to_string())?;
    let cmd = format!("getvar:{name}");
    handle.bulk_write(ep_out, cmd.as_bytes(), 3000)?;
    Ok(read_status(handle, ep_in, 3000)?.trim().to_string())
}

pub fn boot_image(
    handle: &mut dyn UsbHandle,
    fit_image: &[u8],
    mut on_chunk: impl FnMut(usize, usize),
) -> Result<(), String> {
    handle.claim_interface(0, true)?;
    let (ep_in, ep_out) = handle
        .endpoints(0)
        .ok_or_else(|| "Fastboot device missing bulk endpoints".to_string())?;

    // Probe fastboot responsiveness
    handle.bulk_write(ep_out, b"getvar:max-download-size", 3000)?;
    let max_dl = read_status(handle, ep_in, 3000)?;
    if let Some(hex) = max_dl.trim().strip_prefix("0x") {
        if let Ok(limit) = usize::from_str_radix(hex, 16) {
            if fit_image.len() > limit {
                return Err(format!(
                    "rescue.itb ({} B) exceeds fastboot max-download-size ({} B)",
                    fit_image.len(),
                    limit
                ));
            }
        }
    }

    let dl_cmd = format!("download:{:08x}", fit_image.len());
    handle.bulk_write(ep_out, dl_cmd.as_bytes(), 3000)?;
    let ack = read_status(handle, ep_in, 3000)?;
    if !ack.starts_with("DATA") {
        return Err(format!("Fastboot download handshake failed: {ack}"));
    }

    let mut sent = 0usize;
    for chunk in fit_image.chunks(65536) {
        let n = handle.bulk_write(ep_out, chunk, 10000)?;
        sent += n;
        on_chunk(sent, fit_image.len());
    }
    let _ = read_status(handle, ep_in, 10000)?;

    handle.bulk_write(ep_out, b"boot", 5000)?;
    let _ = read_status(handle, ep_in, 10000)?;
    Ok(())
}
