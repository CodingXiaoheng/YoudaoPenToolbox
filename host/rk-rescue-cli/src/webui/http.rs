use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const MAX_HEADER_BYTES: usize = 64 * 1024;
pub(super) const MAX_BODY_BYTES: usize = 512 * 1024 * 1024;

pub(super) struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub(super) fn generate_session_token() -> String {
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    for _ in 0..4 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        hasher.update(h.finish().to_le_bytes());
    }
    let digest = hasher.finalize();
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub(super) fn parse_query(qs: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k, true), percent_decode(v, true));
    }
    map
}

pub(super) fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(stream);
    let mut hdr_buf = Vec::with_capacity(2048);
    let mut byte = [0u8; 1];
    while hdr_buf.len() < MAX_HEADER_BYTES {
        let n = reader.read(&mut byte).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("eof".into());
        }
        hdr_buf.push(byte[0]);
        if hdr_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !hdr_buf.ends_with(b"\r\n\r\n") {
        return Err("HTTP header too large".into());
    }

    let hdr_str = String::from_utf8_lossy(&hdr_buf);
    let mut lines = hdr_str.split("\r\n");
    let req_line = lines.next().ok_or("Empty request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or("Missing HTTP method")?.to_uppercase();
    let target = parts.next().ok_or("Missing HTTP target")?;

    let (raw_path, raw_qs) = target.split_once('?').unwrap_or((target, ""));
    let path = percent_decode(raw_path, false);
    let query = parse_query(raw_qs);

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        return Err("Payload exceeds maximum allowed size (512 MiB)".into());
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        let _ = reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(300)));
        reader
            .read_exact(&mut body)
            .map_err(|e| format!("read HTTP body: {e}"))?;
    }

    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

pub(super) fn write_response(
    stream: &mut TcpStream,
    status: u16,
    status_text: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(), String> {
    let hdr = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())
}

pub(super) fn write_json(stream: &mut TcpStream, status: u16, val: &Value) -> Result<(), String> {
    let text = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    let st_text = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    write_response(
        stream,
        status,
        st_text,
        "application/json; charset=utf-8",
        &text,
    )
}

pub(super) fn write_err(
    stream: &mut TcpStream,
    status: u16,
    msg: impl Into<String>,
) -> Result<(), String> {
    write_json(stream, status, &json!({ "error": msg.into() }))
}

pub(super) fn validate_host_header(req: &HttpRequest, port: u16) -> bool {
    let Some(host) = req.headers.get("host") else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    h == format!("127.0.0.1:{port}")
        || h == format!("localhost:{port}")
        || h == "127.0.0.1"
        || h == "localhost"
}

pub(super) fn validate_token(req: &HttpRequest, expected: &str) -> bool {
    let provided = req
        .headers
        .get("x-pen-token")
        .or_else(|| req.query.get("token"));
    match provided {
        Some(p) if p.len() == expected.len() => {
            let mut diff = 0u8;
            for (&a, &b) in p.as_bytes().iter().zip(expected.as_bytes()) {
                diff |= a ^ b;
            }
            diff == 0
        }
        _ => false,
    }
}
