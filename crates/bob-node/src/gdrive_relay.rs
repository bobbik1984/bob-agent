use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::Value;
use sha2::{Digest, Sha256};

const MAX_THUMB_CACHE_BYTES: u64 = 500 * 1024 * 1024;
const META_TTL: Duration = Duration::from_secs(300);

#[derive(Clone)]
struct CachedToken {
    access_token: String,
    expires_at: Instant,
}

#[derive(Clone)]
struct DriveMeta {
    id: String,
    name: String,
    mime_type: String,
    size: u64,
    thumbnail_link: String,
    fetched_at: Instant,
}

fn token_cache() -> &'static Mutex<HashMap<String, CachedToken>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedToken>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn meta_cache() -> &'static Mutex<HashMap<String, DriveMeta>> {
    static CACHE: OnceLock<Mutex<HashMap<String, DriveMeta>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn is_valid_file_id(id: &str) -> bool {
    let len = id.len();
    (10..=128).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn base64url(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i] as u32;
        let b1 = if i + 1 < data.len() { data[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if i + 1 < data.len() {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if i + 2 < data.len() {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        }
        i += 3;
    }
    out
}

fn base64_decode_standard(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err("GDRIVE_SA_PEM_INVALID"),
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn pem_to_der(pem: &str) -> Result<Vec<u8>, &'static str> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("-----"))
        .collect();
    if body.is_empty() {
        return Err("GDRIVE_SA_PEM_EMPTY");
    }
    base64_decode_standard(&body)
}

fn percent_encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len() * 2);
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn write_json_err(stream: &mut TcpStream, status: u16, code: &str) {
    let reason = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Bad Gateway",
    };
    let body = format!(r#"{{"error":"{}"}}"#, code);
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn discover_sa_file(data_dir: &Path) -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("BOB_GDRIVE_SA_FILE") {
        let p = PathBuf::from(env_path.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let local = data_dir.join("gdrive-sa-readonly.json");
    if local.is_file() {
        return Some(local);
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()?;
    let conf = PathBuf::from(&home).join(".config").join("rclone").join("rclone.conf");
    let raw = fs::read_to_string(conf).ok()?;
    let mut in_sec = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_sec = t == "[gdrive_bobstudio_read]";
            continue;
        }
        if in_sec {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == "service_account_file" {
                    let val = v.trim();
                    let p = if let Some(rest) = val.strip_prefix("~/") {
                        PathBuf::from(&home).join(rest)
                    } else {
                        PathBuf::from(val)
                    };
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn mint_access_token(data_dir: &Path) -> Result<String, &'static str> {
    let sa_path = discover_sa_file(data_dir).ok_or("GDRIVE_CREDENTIALS_MISSING")?;
    let key = sa_path.to_string_lossy().to_string();
    if let Ok(guard) = token_cache().lock() {
        if let Some(cached) = guard.get(&key) {
            if cached.expires_at > Instant::now() + Duration::from_secs(120) {
                return Ok(cached.access_token.clone());
            }
        }
    }

    let raw = fs::read_to_string(&sa_path).map_err(|_| "GDRIVE_SA_READ_FAILED")?;
    let sa: Value = serde_json::from_str(&raw).map_err(|_| "GDRIVE_SA_JSON_INVALID")?;
    let email = sa.get("client_email").and_then(Value::as_str).ok_or("GDRIVE_SA_INVALID")?;
    let pem = sa.get("private_key").and_then(Value::as_str).ok_or("GDRIVE_SA_INVALID")?;
    let token_uri = sa
        .get("token_uri")
        .and_then(Value::as_str)
        .unwrap_or("https://oauth2.googleapis.com/token");

    let der = pem_to_der(pem)?;
    let key_pair = RsaKeyPair::from_pkcs8(&der).map_err(|_| "GDRIVE_SA_KEY_INVALID")?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let header = base64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claim_json = serde_json::json!({
        "iss": email,
        "scope": "https://www.googleapis.com/auth/drive.readonly",
        "aud": token_uri,
        "iat": now,
        "exp": now + 3600,
    })
    .to_string();
    let claim = base64url(claim_json.as_bytes());
    let signing_input = format!("{header}.{claim}");

    let mut sig = vec![0u8; key_pair.public().modulus_len()];
    let rng = SystemRandom::new();
    key_pair
        .sign(&RSA_PKCS1_SHA256, &rng, signing_input.as_bytes(), &mut sig)
        .map_err(|_| "GDRIVE_JWT_SIGN_FAILED")?;
    let assertion = format!("{signing_input}.{}", base64url(&sig));

    let form_body = format!(
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
    );
    let out = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "15",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-raw",
            &form_body,
            token_uri,
        ])
        .output()
        .map_err(|_| "GDRIVE_TOKEN_CURL_FAILED")?;
    if !out.status.success() {
        return Err("GDRIVE_TOKEN_EXCHANGE_FAILED");
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).map_err(|_| "GDRIVE_TOKEN_BAD_JSON")?;
    let access_token = parsed
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("GDRIVE_TOKEN_UNAVAILABLE")?
        .to_owned();
    let expires_in = parsed.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);

    if let Ok(mut guard) = token_cache().lock() {
        guard.insert(
            key,
            CachedToken {
                access_token: access_token.clone(),
                expires_at: Instant::now() + Duration::from_secs(expires_in),
            },
        );
    }
    Ok(access_token)
}

fn fetch_drive_meta(file_id: &str, token: &str) -> Result<DriveMeta, &'static str> {
    if let Ok(guard) = meta_cache().lock() {
        if let Some(m) = guard.get(file_id) {
            if m.fetched_at.elapsed() < META_TTL {
                return Ok(m.clone());
            }
        }
    }
    let url = format!(
        "https://www.googleapis.com/drive/v3/files/{file_id}?fields=id,name,mimeType,size,thumbnailLink&supportsAllDrives=true"
    );
    let out = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "15",
            "-w",
            "\n%{http_code}",
            "-H",
            &format!("Authorization: Bearer {token}"),
            &url,
        ])
        .output()
        .map_err(|_| "GDRIVE_META_CURL_FAILED")?;
    if !out.status.success() {
        return Err("GDRIVE_META_FAILED");
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, code_part) = text.rsplit_once('\n').unwrap_or((&text, "000"));
    let http_code: u16 = code_part.trim().parse().unwrap_or(0);
    if http_code == 404 {
        return Err("GDRIVE_NOT_FOUND");
    }
    if http_code != 200 {
        return Err("GDRIVE_META_HTTP_ERROR");
    }
    let v: Value = serde_json::from_str(body_part).map_err(|_| "GDRIVE_META_BAD_JSON")?;
    let meta = DriveMeta {
        id: v.get("id").and_then(Value::as_str).unwrap_or(file_id).to_owned(),
        name: v.get("name").and_then(Value::as_str).unwrap_or(file_id).to_owned(),
        mime_type: v
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("application/octet-stream")
            .to_owned(),
        size: v
            .get("size")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0),
        thumbnail_link: v
            .get("thumbnailLink")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        fetched_at: Instant::now(),
    };
    if let Ok(mut guard) = meta_cache().lock() {
        guard.insert(file_id.to_owned(), meta.clone());
    }
    Ok(meta)
}

fn thumb_hash(file_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"id:");
    h.update(file_id.as_bytes());
    format!("{:x}", h.finalize())
}

fn prune_thumb_cache(cache_dir: &Path) {
    let Ok(rd) = fs::read_dir(cache_dir) else { return };
    let mut items: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in rd.flatten() {
        let p = entry.path();
        let Some(ext) = p.extension().and_then(|s| s.to_str()) else { continue };
        if !matches!(ext.to_ascii_lowercase().as_str(), "webp" | "jpg" | "jpeg" | "png") {
            continue;
        }
        if let Ok(md) = entry.metadata() {
            if md.is_file() {
                total = total.saturating_add(md.len());
                items.push((p, md.len(), md.modified().unwrap_or(UNIX_EPOCH)));
            }
        }
    }
    if total <= MAX_THUMB_CACHE_BYTES {
        return;
    }
    items.sort_by_key(|(_, _, mt)| *mt);
    for (p, sz, _) in items {
        if total <= MAX_THUMB_CACHE_BYTES {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(sz);
        }
    }
}

fn find_cached_thumb(cache_dir: &Path, hash: &str) -> Option<(PathBuf, &'static str)> {
    for (ext, mime) in [
        ("webp", "image/webp"),
        ("jpg", "image/jpeg"),
        ("png", "image/png"),
    ] {
        let p = cache_dir.join(format!("{hash}.{ext}"));
        if p.is_file() {
            return Some((p, mime));
        }
    }
    None
}

fn send_thumb_bytes(stream: &mut TcpStream, mime: &str, bytes: &[u8]) {
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: private, max-age=604800\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
}

pub fn handle_thumb(mut stream: TcpStream, data_dir: &Path, query: &str) {
    let Some(file_id) = crate::browser_ws::extract_query_param(query, "id") else {
        write_json_err(&mut stream, 400, "MISSING_GDRIVE_ID");
        return;
    };
    if !is_valid_file_id(&file_id) {
        write_json_err(&mut stream, 400, "BAD_GDRIVE_ID");
        return;
    }
    let cache_dir = data_dir.join("thumb-cache");
    let _ = fs::create_dir_all(&cache_dir);
    let hash = thumb_hash(&file_id);

    if let Some((fp, mime)) = find_cached_thumb(&cache_dir, &hash) {
        if let Ok(bytes) = fs::read(&fp) {
            send_thumb_bytes(&mut stream, mime, &bytes);
            return;
        }
    }

    let token = match mint_access_token(data_dir) {
        Ok(t) => t,
        Err(e) => {
            write_json_err(&mut stream, 502, e);
            return;
        }
    };
    let meta = match fetch_drive_meta(&file_id, &token) {
        Ok(m) => m,
        Err(e) => {
            write_json_err(&mut stream, if e == "GDRIVE_NOT_FOUND" { 404 } else { 502 }, e);
            return;
        }
    };

    if !meta.thumbnail_link.is_empty() {
        let sized = if let Some(idx) = meta.thumbnail_link.rfind("=s") {
            if meta.thumbnail_link[idx + 2..].chars().all(|c| c.is_ascii_digit()) {
                format!("{}=s640", &meta.thumbnail_link[..idx])
            } else {
                meta.thumbnail_link.clone()
            }
        } else {
            meta.thumbnail_link.clone()
        };
        if let Ok(out) = Command::new("curl")
            .args([
                "-sS",
                "-L",
                "--max-time",
                "15",
                "-H",
                &format!("Authorization: Bearer {token}"),
                &sized,
            ])
            .output()
        {
            if out.status.success() && out.stdout.len() > 64 {
                let (ext, mime) = if out.stdout.starts_with(b"\x89PNG") {
                    ("png", "image/png")
                } else if out.stdout.len() >= 12 && &out.stdout[0..4] == b"RIFF" && &out.stdout[8..12] == b"WEBP" {
                    ("webp", "image/webp")
                } else {
                    ("jpg", "image/jpeg")
                };
                let dst = cache_dir.join(format!("{hash}.{ext}"));
                let tmp = cache_dir.join(format!(".{hash}.{}.tmp", std::process::id()));
                if fs::write(&tmp, &out.stdout).is_ok() {
                    let _ = fs::rename(&tmp, &dst);
                    prune_thumb_cache(&cache_dir);
                }
                send_thumb_bytes(&mut stream, mime, &out.stdout);
                return;
            }
        }
    }

    if meta.mime_type.starts_with("image/") && (meta.size == 0 || meta.size <= 25 * 1024 * 1024) {
        let media_url = format!(
            "https://www.googleapis.com/drive/v3/files/{file_id}?alt=media&supportsAllDrives=true"
        );
        let tmp_in = cache_dir.join(format!(".in-{hash}-{}", std::process::id()));
        let tmp_out = cache_dir.join(format!(".out-{hash}-{}.webp", std::process::id()));
        let dl_ok = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "25",
                "-H",
                &format!("Authorization: Bearer {token}"),
                "-o",
                &tmp_in.to_string_lossy(),
                &media_url,
            ])
            .status()
            .is_ok_and(|s| s.success());
        let ff_ok = dl_ok
            && Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-i",
                    &tmp_in.to_string_lossy(),
                    "-vf",
                    "scale='min(640,iw)':-2",
                    "-vframes",
                    "1",
                    "-q:v",
                    "78",
                    &tmp_out.to_string_lossy(),
                ])
                .status()
                .is_ok_and(|s| s.success());
        let _ = fs::remove_file(&tmp_in);
        if ff_ok {
            if let Ok(bytes) = fs::read(&tmp_out) {
                let dst = cache_dir.join(format!("{hash}.webp"));
                let _ = fs::rename(&tmp_out, &dst);
                prune_thumb_cache(&cache_dir);
                send_thumb_bytes(&mut stream, "image/webp", &bytes);
                return;
            }
        }
        let _ = fs::remove_file(&tmp_out);
    }

    write_json_err(&mut stream, 404, "NO_THUMBNAIL");
}

pub fn handle_stream(mut stream: TcpStream, data_dir: &Path, query: &str, range_header: Option<&str>) {
    let Some(file_id) = crate::browser_ws::extract_query_param(query, "id") else {
        write_json_err(&mut stream, 400, "MISSING_GDRIVE_ID");
        return;
    };
    if !is_valid_file_id(&file_id) {
        write_json_err(&mut stream, 400, "BAD_GDRIVE_ID");
        return;
    }
    let download = crate::browser_ws::extract_query_param(query, "download").as_deref() == Some("1");

    let token = match mint_access_token(data_dir) {
        Ok(t) => t,
        Err(e) => {
            write_json_err(&mut stream, 502, e);
            return;
        }
    };
    let meta = match fetch_drive_meta(&file_id, &token) {
        Ok(m) => m,
        Err(e) => {
            write_json_err(&mut stream, if e == "GDRIVE_NOT_FOUND" { 404 } else { 502 }, e);
            return;
        }
    };

    let media_url = format!(
        "https://www.googleapis.com/drive/v3/files/{file_id}?alt=media&supportsAllDrives=true"
    );
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-N",
        "--http1.1",
        "-D",
        "-",
        "-H",
        &format!("Authorization: Bearer {token}"),
    ]);
    if let Some(rng) = range_header {
        if !rng.is_empty() && !rng.contains('\r') && !rng.contains('\n') {
            cmd.args(["-H", &format!("Range: {rng}")]);
        }
    }
    cmd.arg(&media_url)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let Ok(mut child) = cmd.spawn() else {
        write_json_err(&mut stream, 502, "GDRIVE_STREAM_SPAWN_FAILED");
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        write_json_err(&mut stream, 502, "GDRIVE_STREAM_PIPE_FAILED");
        return;
    };

    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut status_code: u16 = 0;
    let mut content_length: Option<String> = None;
    let mut content_range: Option<String> = None;
    let mut upstream_ct: Option<String> = None;
    let mut line = String::new();
    let mut first = true;
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    if status_code == 100 {
                        status_code = 0;
                        first = true;
                        continue;
                    }
                    break;
                }
                if first {
                    first = false;
                    status_code = trimmed
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse::<u16>().ok())
                        .unwrap_or(502);
                } else if let Some((k, v)) = trimmed.split_once(':') {
                    let kl = k.trim().to_ascii_lowercase();
                    let vv = v.trim();
                    if kl == "content-length" {
                        content_length = Some(vv.to_owned());
                    } else if kl == "content-range" {
                        content_range = Some(vv.to_owned());
                    } else if kl == "content-type" {
                        upstream_ct = Some(vv.to_owned());
                    }
                }
            }
            Err(_) => break,
        }
    }

    if status_code != 200 && status_code != 206 {
        let _ = child.kill();
        let _ = child.wait();
        write_json_err(
            &mut stream,
            if status_code == 404 { 404 } else { 502 },
            "GDRIVE_STREAM_UPSTREAM_ERROR",
        );
        return;
    }

    let mime = if !meta.mime_type.is_empty() && meta.mime_type != "application/octet-stream" {
        meta.mime_type.as_str()
    } else {
        upstream_ct.as_deref().unwrap_or("application/octet-stream")
    };
    let (effective_mime, disp, sandbox_csp) = resolve_stream_headers(mime, &meta.name, download);
    let enc_name = percent_encode_filename(&meta.name);
    let reason = if status_code == 206 { "Partial Content" } else { "OK" };

    let mut hdr = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: {effective_mime}\r\nContent-Disposition: {disp}; filename*=UTF-8''{enc_name}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: private, no-store\r\nConnection: close\r\n"
    );
    if let Some(csp) = sandbox_csp {
        hdr.push_str(&format!("Content-Security-Policy: {csp}\r\n"));
    }
    if let Some(cl) = content_length {
        hdr.push_str(&format!("Content-Length: {cl}\r\n"));
    }
    if let Some(cr) = content_range {
        hdr.push_str(&format!("Content-Range: {cr}\r\n"));
    }
    hdr.push_str("\r\n");

    if stream.write_all(hdr.as_bytes()).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return;
    }

    let mut buf = [0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if stream.write_all(&buf[..n]).is_err() {
                    let _ = child.kill();
                    break;
                }
            }
            Err(_) => {
                let _ = child.kill();
                break;
            }
        }
    }
    let _ = child.wait();
}

fn resolve_stream_headers<'a>(
    mime: &'a str,
    filename: &str,
    download: bool,
) -> (&'a str, &'static str, Option<&'static str>) {
    let lower_mime = mime.to_ascii_lowercase();
    let lower_name = filename.to_ascii_lowercase();
    let is_html = lower_mime.starts_with("text/html")
        || lower_mime.starts_with("application/xhtml")
        || lower_name.ends_with(".html")
        || lower_name.ends_with(".htm");
    let is_plain_doc = lower_name.ends_with(".csv")
        || lower_name.ends_with(".md")
        || lower_name.ends_with(".json");

    if download {
        return (mime, "attachment", None);
    }
    if is_html {
        return (
            "text/html; charset=utf-8",
            "inline",
            Some("sandbox allow-scripts allow-forms allow-popups"),
        );
    }
    if is_plain_doc {
        return ("text/plain; charset=utf-8", "inline", None);
    }
    let inline_ok = !lower_mime.contains("svg")
        && (lower_mime.starts_with("image/")
            || lower_mime.starts_with("video/")
            || lower_mime.starts_with("audio/")
            || lower_mime == "application/pdf"
            || lower_mime.starts_with("text/plain"));
    (mime, if inline_ok { "inline" } else { "attachment" }, None)
}

#[cfg(test)]
mod tests {
    use super::resolve_stream_headers;

    #[test]
    fn html_preview_is_inline_with_origin_isolating_sandbox_csp() {
        let (ct, disp, csp) = resolve_stream_headers("text/html", "compare.html", false);
        assert_eq!(ct, "text/html; charset=utf-8");
        assert_eq!(disp, "inline");
        let csp = csp.expect("html inline preview must carry sandbox CSP");
        assert!(csp.contains("sandbox"));
        assert!(!csp.contains("allow-same-origin"));

        let (_, dl_disp, dl_csp) = resolve_stream_headers("text/html", "compare.html", true);
        assert_eq!(dl_disp, "attachment");
        assert!(dl_csp.is_none());
    }
}
