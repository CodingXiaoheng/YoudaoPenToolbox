use crate::protocol::*;
use crate::storage::*;
use std::io::{Cursor, Read, Write};

const CHUNK_SIZE: usize = 262_144; // 256 KiB, exact multiple of 512

pub fn send_data_packet<W: Write>(ep_in: &mut W, code: u16, tx_id: u32, payload: &[u8]) -> std::io::Result<()> {
    let hdr = encode_container_header(CONTAINER_DATA, code, tx_id, payload.len() as u64);
    let total = 12 + payload.len();
    let mut chunk = Vec::with_capacity(CHUNK_SIZE);
    let first_take = payload.len().min(CHUNK_SIZE - 12);
    chunk.extend_from_slice(&hdr);
    chunk.extend_from_slice(&payload[..first_take]);
    ep_in.write_all(&chunk)?;

    let mut pos = first_take;
    while pos < payload.len() {
        let take = (payload.len() - pos).min(CHUNK_SIZE);
        ep_in.write_all(&payload[pos..pos + take])?;
        pos += take;
    }

    if total % 512 == 0 {
        let _ = ep_in.write(&[])?;
    }
    Ok(())
}

pub fn stream_object_data<W: Write>(
    ep_in: &mut W,
    storage: &StorageManager,
    code: u16,
    tx_id: u32,
    handle: u32,
    offset: u64,
    total_len: u64,
) -> Result<(), u16> {
    let hdr = encode_container_header(CONTAINER_DATA, code, tx_id, total_len);
    let mut buf = vec![0u8; CHUNK_SIZE];
    buf[..12].copy_from_slice(&hdr);

    let first_want = total_len.min((CHUNK_SIZE - 12) as u64) as usize;
    let mut sent = 0u64;
    if first_want > 0 {
        let n = storage.read_slice(handle, offset, first_want, &mut buf[12..12 + first_want])?;
        sent += n as u64;
        ep_in.write_all(&buf[..12 + n]).map_err(|_| RESP_GENERAL_ERROR)?;
    } else {
        ep_in.write_all(&buf[..12]).map_err(|_| RESP_GENERAL_ERROR)?;
    }

    while sent < total_len {
        let remain = (total_len - sent).min(CHUNK_SIZE as u64) as usize;
        let n = storage.read_slice(handle, offset + sent, remain, &mut buf[..remain])?;
        if n == 0 {
            break;
        }
        ep_in.write_all(&buf[..n]).map_err(|_| RESP_GENERAL_ERROR)?;
        sent += n as u64;
    }

    if (12 + sent) % 512 == 0 {
        let _ = ep_in.write(&[]);
    }
    Ok(())
}

pub struct MtpResponder {
    pub storage: StorageManager,
    pub session_id: Option<u32>,
}

impl MtpResponder {
    pub fn new(storage: StorageManager) -> Self {
        Self {
            storage,
            session_id: None,
        }
    }

    pub fn serve<R: Read, W: Write>(&mut self, ep_out: &mut R, ep_in: &mut W) -> std::io::Result<()> {
        self.serve_limit(ep_out, ep_in, None)
    }

    pub fn serve_limit<R: Read, W: Write>(
        &mut self,
        ep_out: &mut R,
        ep_in: &mut W,
        max_cmds: Option<usize>,
    ) -> std::io::Result<()> {
        let mut rx_buf = vec![0u8; 65536];
        let mut handled = 0usize;
        loop {
            if max_cmds.map(|m| handled >= m).unwrap_or(false) {
                return Ok(());
            }
            let n = match ep_out.read(&mut rx_buf) {
                Ok(0) => {
                    if max_cmds.is_some() {
                        return Ok(());
                    }
                    continue;
                }
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if n < 12 {
                continue;
            }
            let total_len = u32::from_le_bytes(rx_buf[0..4].try_into().unwrap()) as usize;
            let kind = u16::from_le_bytes(rx_buf[4..6].try_into().unwrap());
            let code = u16::from_le_bytes(rx_buf[6..8].try_into().unwrap());
            let tx_id = u32::from_le_bytes(rx_buf[8..12].try_into().unwrap());

            if kind != CONTAINER_COMMAND {
                continue;
            }

            let mut cmd_pkt = rx_buf[..n].to_vec();
            while cmd_pkt.len() < total_len {
                let m = match ep_out.read(&mut rx_buf) {
                    Ok(0) => break,
                    Ok(m) => m,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                cmd_pkt.extend_from_slice(&rx_buf[..m]);
            }

            let mut params = Vec::new();
            for c in cmd_pkt[12..cmd_pkt.len().min(total_len)].chunks_exact(4) {
                params.push(u32::from_le_bytes(c.try_into().unwrap()));
            }
            let p = |i: usize| -> u32 { params.get(i).copied().unwrap_or(0) };

            let (resp_code, resp_params) = match self.handle_command(code, tx_id, &params, &p, ep_out, ep_in) {
                Ok((rc, rp)) => (rc, rp),
                Err(rc) => (rc, vec![]),
            };

            let resp = encode_response(resp_code, tx_id, &resp_params);
            ep_in.write_all(&resp)?;
            handled += 1;
        }
    }

    fn read_data_phase<R: Read>(&self, ep_out: &mut R) -> Result<Vec<u8>, u16> {
        let mut buf = vec![0u8; 65536];
        let n = loop {
            match ep_out.read(&mut buf) {
                Ok(0) => continue,
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(RESP_GENERAL_ERROR),
            }
        };
        if n < 12 {
            return Err(RESP_GENERAL_ERROR);
        }
        let total = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
        let kind = u16::from_le_bytes(buf[4..6].try_into().unwrap());
        if kind != CONTAINER_DATA || total < 12 {
            return Err(RESP_GENERAL_ERROR);
        }
        let mut data = buf[12..n.min(total)].to_vec();
        let expected_payload = total - 12;
        while data.len() < expected_payload {
            let m = match ep_out.read(&mut buf) {
                Ok(0) => break,
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(RESP_GENERAL_ERROR),
            };
            let need = expected_payload - data.len();
            data.extend_from_slice(&buf[..m.min(need)]);
        }
        Ok(data)
    }

    fn stream_send_object_phase<R: Read>(&mut self, ep_out: &mut R) -> Result<(), u16> {
        let mut first_buf = vec![0u8; 65536];
        let n = loop {
            match ep_out.read(&mut first_buf) {
                Ok(0) => continue,
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.storage.pending_upload = None;
                    return Err(RESP_GENERAL_ERROR);
                }
            }
        };
        if n < 12 {
            self.storage.pending_upload = None;
            return Err(RESP_GENERAL_ERROR);
        }
        let total_u32 = u32::from_le_bytes(first_buf[0..4].try_into().unwrap());
        let kind = u16::from_le_bytes(first_buf[4..6].try_into().unwrap());
        if kind != CONTAINER_DATA || total_u32 < 12 {
            self.storage.pending_upload = None;
            return Err(RESP_GENERAL_ERROR);
        }

        if total_u32 < 0xFFFF_FFFF {
            let expected_payload = (total_u32 - 12) as u64;
            let first_payload_len = (n - 12).min(expected_payload as usize);
            let head = Cursor::new(&first_buf[12..12 + first_payload_len]);
            let mut chained = head.chain(ep_out);
            self.storage
                .stream_pending_upload(&mut chained, Some(expected_payload))
        } else {
            let first_payload = &first_buf[12..n];
            // If first packet already ended with a short packet (n > 12 and n % 512 != 0), no further reads needed
            if n > 12 && n % 512 != 0 {
                let mut only = Cursor::new(first_payload);
                self.storage
                    .stream_pending_upload(&mut only, Some(first_payload.len() as u64))
            } else {
                let head = Cursor::new(first_payload);
                let mut chained = head.chain(ep_out);
                self.storage.stream_pending_upload(&mut chained, None)
            }
        }
    }

    fn handle_command<R: Read, W: Write>(
        &mut self,
        code: u16,
        tx_id: u32,
        params: &[u32],
        p: &dyn Fn(usize) -> u32,
        ep_out: &mut R,
        ep_in: &mut W,
    ) -> Result<(u16, Vec<u32>), u16> {
        if code != OP_GET_DEVICE_INFO && code != OP_OPEN_SESSION && self.session_id.is_none() {
            // Auto-recover session if another local tool closed it while desktop daemon remained connected
            self.session_id = Some(1);
        }

        match code {
            OP_GET_DEVICE_INFO => {
                let data = build_device_info(&self.storage.friendly_name, &self.storage.serial);
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_OPEN_SESSION => {
                let sid = p(0);
                if sid == 0 {
                    return Err(RESP_INVALID_PARAMETER);
                }
                self.session_id = Some(sid);
                self.storage.pending_upload = None;
                Ok((RESP_OK, vec![]))
            }
            OP_CLOSE_SESSION => {
                self.session_id = None;
                self.storage.pending_upload = None;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_STORAGE_IDS => {
                let mut w = MtpWriter::new();
                w.u32_array(&self.storage.get_storage_ids());
                send_data_packet(ep_in, code, tx_id, &w.buf).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_STORAGE_INFO => {
                let sid = p(0);
                let data = self.storage.build_storage_info(sid).ok_or(RESP_INVALID_STORAGE_ID)?;
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_NUM_OBJECTS => {
                let handles = self.storage.get_handles(p(0), p(1), p(2));
                Ok((RESP_OK, vec![handles.len() as u32]))
            }
            OP_GET_OBJECT_HANDLES => {
                let handles = self.storage.get_handles(p(0), p(1), p(2));
                let mut w = MtpWriter::new();
                w.u32_array(&handles);
                send_data_packet(ep_in, code, tx_id, &w.buf).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_OBJECT_INFO => {
                let data = self
                    .storage
                    .build_object_info(p(0))
                    .ok_or(RESP_INVALID_OBJECT_HANDLE)?;
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_OBJECT => {
                let handle = p(0);
                let size = self
                    .storage
                    .objects
                    .get(&handle)
                    .ok_or(RESP_INVALID_OBJECT_HANDLE)?
                    .size;
                stream_object_data(ep_in, &self.storage, code, tx_id, handle, 0, size)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_PARTIAL_OBJECT => {
                let handle = p(0);
                let offset = p(1) as u64;
                let max_bytes = p(2) as u64;
                let size = self
                    .storage
                    .objects
                    .get(&handle)
                    .ok_or(RESP_INVALID_OBJECT_HANDLE)?
                    .size;
                let actual = size.saturating_sub(offset).min(max_bytes);
                stream_object_data(ep_in, &self.storage, code, tx_id, handle, offset, actual)?;
                Ok((RESP_OK, vec![actual as u32]))
            }
            OP_GET_PARTIAL_OBJECT_64 => {
                let handle = p(0);
                let offset = (p(1) as u64) | ((p(2) as u64) << 32);
                let max_bytes = p(3) as u64;
                let size = self
                    .storage
                    .objects
                    .get(&handle)
                    .ok_or(RESP_INVALID_OBJECT_HANDLE)?
                    .size;
                let actual = size.saturating_sub(offset).min(max_bytes);
                stream_object_data(ep_in, &self.storage, code, tx_id, handle, offset, actual)?;
                Ok((RESP_OK, vec![actual as u32]))
            }
            OP_BEGIN_EDIT_OBJECT => {
                self.storage.begin_edit_object(p(0))?;
                Ok((RESP_OK, vec![]))
            }
            OP_SEND_PARTIAL_OBJECT => {
                let handle = p(0);
                let offset = (p(1) as u64) | ((p(2) as u64) << 32);
                let data = self.read_data_phase(ep_out)?;
                let written = self.storage.write_partial_object(handle, offset, &data)?;
                Ok((RESP_OK, vec![written]))
            }
            OP_TRUNCATE_OBJECT => {
                let handle = p(0);
                let new_size = (p(1) as u64) | ((p(2) as u64) << 32);
                self.storage.truncate_object(handle, new_size)?;
                Ok((RESP_OK, vec![]))
            }
            OP_END_EDIT_OBJECT => {
                self.storage.end_edit_object(p(0))?;
                Ok((RESP_OK, vec![]))
            }
            OP_DELETE_OBJECT => {
                self.storage.delete_object(p(0))?;
                Ok((RESP_OK, vec![]))
            }
            OP_SEND_OBJECT_INFO => {
                let storage_id = p(0);
                let parent = p(1);
                let data = self.read_data_phase(ep_out)?;
                let (sid, par, handle) = self.storage.prepare_upload(storage_id, parent, &data)?;
                Ok((RESP_OK, vec![sid, par, handle]))
            }
            OP_SEND_OBJECT => {
                self.stream_send_object_phase(ep_out)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_DEVICE_PROP_DESC => {
                let prop = p(0) as u16;
                let mut w = MtpWriter::new();
                match prop {
                    DEV_PROP_FRIENDLY_NAME => {
                        w.u16(prop);
                        w.u16(TYPE_STR);
                        w.u8(1); // Get/Set
                        w.mtp_str(&self.storage.friendly_name);
                        w.mtp_str(&self.storage.friendly_name);
                        w.u8(0);
                    }
                    DEV_PROP_BATTERY_LEVEL => {
                        w.u16(prop);
                        w.u16(0x0002); // UINT8
                        w.u8(0);
                        w.u8(100);
                        w.u8(100);
                        w.u8(0);
                    }
                    _ => return Err(RESP_DEVICE_PROP_NOT_SUPPORTED),
                }
                send_data_packet(ep_in, code, tx_id, &w.buf).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_DEVICE_PROP_VALUE => {
                let prop = p(0) as u16;
                let mut w = MtpWriter::new();
                match prop {
                    DEV_PROP_FRIENDLY_NAME => w.mtp_str(&self.storage.friendly_name),
                    DEV_PROP_BATTERY_LEVEL => w.u8(100),
                    _ => return Err(RESP_DEVICE_PROP_NOT_SUPPORTED),
                }
                send_data_packet(ep_in, code, tx_id, &w.buf).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_SET_DEVICE_PROP_VALUE => {
                let prop = p(0) as u16;
                let data = self.read_data_phase(ep_out)?;
                if prop == DEV_PROP_FRIENDLY_NAME {
                    if let Some((name, _)) = parse_mtp_str(&data) {
                        self.storage.friendly_name = name;
                    }
                    Ok((RESP_OK, vec![]))
                } else {
                    Err(RESP_DEVICE_PROP_NOT_SUPPORTED)
                }
            }
            OP_GET_OBJECT_PROPS_SUPPORTED => {
                let mut w = MtpWriter::new();
                w.u16_array(ALL_OBJECT_PROPS);
                send_data_packet(ep_in, code, tx_id, &w.buf).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_OBJECT_PROP_DESC => {
                let prop = p(0) as u16;
                let data = build_object_prop_desc(prop)?;
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_GET_OBJECT_PROP_VALUE => {
                let data = self.storage.build_object_prop_value(p(0), p(1) as u16)?;
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            OP_SET_OBJECT_PROP_VALUE => {
                let handle = p(0);
                let prop = p(1) as u16;
                let data = self.read_data_phase(ep_out)?;
                match prop {
                    PROP_OBJECT_FILE_NAME | PROP_NAME => {
                        let (new_name, _) = parse_mtp_str(&data).ok_or(RESP_INVALID_OBJECT_PROP_FORMAT)?;
                        self.storage.rename_object(handle, &new_name)?;
                        Ok((RESP_OK, vec![]))
                    }
                    PROP_DATE_MODIFIED => Ok((RESP_OK, vec![])),
                    _ => Err(RESP_OBJECT_PROP_NOT_SUPPORTED),
                }
            }
            OP_GET_OBJECT_PROP_LIST => {
                let _ = params.len();
                let data = self
                    .storage
                    .build_object_prop_list(p(0), p(1), p(2), p(3), p(4))?;
                send_data_packet(ep_in, code, tx_id, &data).map_err(|_| RESP_GENERAL_ERROR)?;
                Ok((RESP_OK, vec![]))
            }
            _ => Err(RESP_OPERATION_NOT_SUPPORTED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct RecordingWriter {
        chunks: Vec<Vec<u8>>,
    }

    impl Write for RecordingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.chunks.push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct MockUsbEpOut {
        packets: VecDeque<Vec<u8>>,
    }

    impl Read for MockUsbEpOut {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(pkt) = self.packets.pop_front() else {
                return Ok(0);
            };
            let take = pkt.len().min(buf.len());
            buf[..take].copy_from_slice(&pkt[..take]);
            Ok(take)
        }
    }

    fn cmd_packet(op: u16, tx_id: u32, params: &[u32]) -> Vec<u8> {
        let len = (12 + params.len() * 4) as u32;
        let mut v = Vec::with_capacity(len as usize);
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&CONTAINER_COMMAND.to_le_bytes());
        v.extend_from_slice(&op.to_le_bytes());
        v.extend_from_slice(&tx_id.to_le_bytes());
        for &p in params {
            v.extend_from_slice(&p.to_le_bytes());
        }
        v
    }

    fn data_packet(op: u16, tx_id: u32, payload: &[u8]) -> Vec<u8> {
        let len = (12 + payload.len()) as u32;
        let mut v = Vec::with_capacity(len as usize);
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&CONTAINER_DATA.to_le_bytes());
        v.extend_from_slice(&op.to_le_bytes());
        v.extend_from_slice(&tx_id.to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn coalesced_512_boundary_and_zlp() {
        let mut w = RecordingWriter { chunks: vec![] };
        // 500 bytes payload + 12 bytes header = 512 bytes exact -> must emit 1 chunk of 512 + 1 ZLP
        let payload = vec![0xABu8; 500];
        send_data_packet(&mut w, OP_GET_DEVICE_INFO, 1, &payload).unwrap();
        assert_eq!(w.chunks.len(), 2);
        assert_eq!(w.chunks[0].len(), 512);
        assert_eq!(w.chunks[1].len(), 0);
    }

    #[test]
    fn full_mtp_session_and_streaming_upload_wire_test() {
        let dir = std::env::temp_dir().join("rk_mtp_session_smoke");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("userdata")).unwrap();
        std::fs::write(dir.join("userdata/test.txt"), b"old_content").unwrap();

        let storage = StorageManager::new(dir.clone(), None);
        let mut resp = MtpResponder::new(storage);

        // 1. OpenSession(1) + GetObjectHandles(STORAGE_FS_ID, 0, 0xFFFFFFFF)
        let mut out = MockUsbEpOut {
            packets: VecDeque::from(vec![
                cmd_packet(OP_OPEN_SESSION, 1, &[1]),
                cmd_packet(OP_GET_OBJECT_HANDLES, 2, &[STORAGE_FS_ID, 0, 0xFFFF_FFFF]),
            ]),
        };
        let mut in_w = RecordingWriter { chunks: vec![] };
        resp.serve_limit(&mut out, &mut in_w, Some(2)).unwrap();

        // Response 1: OK
        assert_eq!(u16::from_le_bytes([in_w.chunks[0][6], in_w.chunks[0][7]]), RESP_OK);
        // Data 2: handle array of length 1 (userdata folder only, NOT userdata/test.txt!)
        let handles_data = &in_w.chunks[1][12..];
        assert_eq!(u32::from_le_bytes(handles_data[0..4].try_into().unwrap()), 1);
        let userdata_h = u32::from_le_bytes(handles_data[4..8].try_into().unwrap());

        // 2. List userdata -> find test.txt -> DeleteObject -> SendObjectInfo -> SendObject (both split-header & coalesced)
        let mut out2 = MockUsbEpOut {
            packets: VecDeque::from(vec![cmd_packet(
                OP_GET_OBJECT_HANDLES,
                3,
                &[STORAGE_FS_ID, 0, userdata_h],
            )]),
        };
        let mut in_w2 = RecordingWriter { chunks: vec![] };
        resp.serve_limit(&mut out2, &mut in_w2, Some(1)).unwrap();
        let file_h = u32::from_le_bytes(in_w2.chunks[0][16..20].try_into().unwrap());

        let mut info = MtpWriter::new();
        info.u32(STORAGE_FS_ID);
        info.u16(FMT_UNDEFINED);
        info.u16(0);
        info.u32(15);
        for _ in 0..40 {
            info.u8(0);
        }
        info.mtp_str("test.txt");

        // Test libmtp split-header style (12-byte header packet followed by payload packet)
        let split_hdr = encode_container_header(CONTAINER_DATA, OP_SEND_OBJECT, 6, 15).to_vec();
        let mut out3 = MockUsbEpOut {
            packets: VecDeque::from(vec![
                cmd_packet(OP_DELETE_OBJECT, 4, &[file_h]),
                cmd_packet(OP_SEND_OBJECT_INFO, 5, &[STORAGE_FS_ID, userdata_h]),
                data_packet(OP_SEND_OBJECT_INFO, 5, &info.buf),
                cmd_packet(OP_SEND_OBJECT, 6, &[]),
                split_hdr,
                b"updated_by_kate".to_vec(),
            ]),
        };
        let mut in_w3 = RecordingWriter { chunks: vec![] };
        resp.serve_limit(&mut out3, &mut in_w3, Some(3)).unwrap();
        for c in &in_w3.chunks {
            assert_eq!(u16::from_le_bytes([c[6], c[7]]), RESP_OK);
        }
        assert_eq!(std::fs::read(dir.join("userdata/test.txt")).unwrap(), b"updated_by_kate");

        let _ = std::fs::remove_dir_all(dir);
    }
}
