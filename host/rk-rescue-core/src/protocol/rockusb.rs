use crate::usb::UsbHandle;

const CBW_SIG: &[u8; 4] = b"USBC";
const CSW_SIG: &[u8; 4] = b"USBS";

const RKUSB_GET_CHIP_INFO: u8 = 0x1B;
const RKUSB_RESET: u8 = 0xFF;

/// Exact Rockchip BootROM CRC-16-CCITT (init = 0xFFFF, poly = 0x1021, matching rkdeveloptool CRC_CCITT).
pub fn crc16_ccitt_rk(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        for bit in 0..8 {
            let c_msb = (crc & 0x8000) != 0;
            crc <<= 1;
            if c_msb {
                crc ^= 0x1021;
            }
            if (byte & (0x80 >> bit)) != 0 {
                crc ^= 0x1021;
            }
        }
    }
    crc
}

/// Prepares a Maskrom 0x0471/0x0472 payload with rkdeveloptool's 4096-byte boundary padding + BE CRC16.
pub fn prepare_maskrom_payload(raw: &[u8]) -> Vec<u8> {
    let mut padded_len = raw.len();
    match padded_len & 0x0FFF {
        0x0FFE => padded_len += 2,
        0x0FFF => padded_len += 1,
        _ => {}
    }
    let mut out = Vec::with_capacity(padded_len + 2);
    out.extend_from_slice(raw);
    out.resize(padded_len, 0);
    let crc = crc16_ccitt_rk(&out);
    out.push((crc >> 8) as u8);
    out.push((crc & 0xFF) as u8);
    out
}

pub fn maskrom_download(handle: &mut dyn UsbHandle, code: u16, raw: &[u8]) -> Result<(), String> {
    let _ = handle.claim_interface(0, true);
    let payload = prepare_maskrom_payload(raw);
    for chunk in payload.chunks(4096) {
        let written = handle.control_out(0x40, 0x0C, 0, code, chunk, 5000)?;
        if written != chunk.len() {
            return Err(format!(
                "Maskrom 0x{code:04x} short transfer: {written}/{}",
                chunk.len()
            ));
        }
    }
    Ok(())
}

fn build_cbw(tag: u32, xfer_len: u32, flags: u8, opcode: u8, subcode: u8) -> [u8; 31] {
    let mut cbw = [0u8; 31];
    cbw[0..4].copy_from_slice(CBW_SIG);
    cbw[4..8].copy_from_slice(&tag.to_le_bytes());
    cbw[8..12].copy_from_slice(&xfer_len.to_le_bytes());
    cbw[12] = flags;
    cbw[13] = 0; // LUN
    cbw[14] = 6; // CDB length
    cbw[15] = opcode;
    cbw[16] = subcode;
    cbw
}

pub fn read_chip_info(handle: &mut dyn UsbHandle) -> Result<String, String> {
    handle.claim_interface(0, true)?;
    let (ep_in, ep_out) = handle
        .endpoints(0)
        .ok_or_else(|| "Rockusb Loader has no bulk endpoints".to_string())?;

    let cbw = build_cbw(0x11223344, 16, 0x80, RKUSB_GET_CHIP_INFO, 0x00);
    handle.bulk_write(ep_out, &cbw, 2000)?;

    let mut chip = [0u8; 16];
    let n = handle.bulk_read(ep_in, &mut chip, 2000)?;
    if n < 4 {
        return Err(format!("Short chip info response ({n} bytes)"));
    }

    let mut csw = [0u8; 13];
    let _ = handle.bulk_read(ep_in, &mut csw, 2000)?;
    if &csw[0..4] != CSW_SIG {
        return Err("Invalid Rockusb CSW signature".into());
    }

    let ascii: String = chip[..n]
        .iter()
        .rev()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|&b| b as char)
        .collect();
    if ascii.is_empty() {
        Ok(chip[..n].iter().map(|b| format!("{b:02x}")).collect())
    } else {
        Ok(ascii)
    }
}

pub fn reset_to_maskrom(handle: &mut dyn UsbHandle) -> Result<(), String> {
    handle.claim_interface(0, true)?;
    let (ep_in, ep_out) = handle
        .endpoints(0)
        .ok_or_else(|| "Rockusb Loader has no bulk endpoints".to_string())?;

    // subcode = 0x03 resets Rockusb Loader into BootROM Maskrom
    let cbw = build_cbw(0x55667788, 0, 0x00, RKUSB_RESET, 0x03);
    handle.bulk_write(ep_out, &cbw, 2000)?;

    let mut csw = [0u8; 13];
    let _ = handle.bulk_read(ep_in, &mut csw, 2000);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rk_crc_ccitt_and_4k_padding() {
        let crc = crc16_ccitt_rk(b"123456789");
        // Verify CRC matches un-augmented 0xFFFF/0x1021 (0x29B1)
        assert_eq!(crc, 0x29B1);

        let edge_4094 = vec![0xAAu8; 4094];
        let p = prepare_maskrom_payload(&edge_4094);
        assert_eq!(p.len(), 4094 + 2 + 2);

        let edge_4095 = vec![0xAAu8; 4095];
        let p2 = prepare_maskrom_payload(&edge_4095);
        assert_eq!(p2.len(), 4095 + 1 + 2);
    }
}
