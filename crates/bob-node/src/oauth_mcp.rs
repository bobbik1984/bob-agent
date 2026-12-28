//! Self-hosted OAuth 2.1 Authorization Server for Remote MCP Clients
//! (Gemini Web/Mobile App Connected Apps, Claude Web/Mobile, ChatGPT, etc.).
//!
//! Implements:
//! - RFC 9728 Protected Resource Metadata (`/.well-known/oauth-protected-resource`)
//! - RFC 8414 Authorization Server Metadata (`/.well-known/oauth-authorization-server`)
//! - RFC 7591 Dynamic Client Registration (`/oauth/register`)
//! - OAuth 2.1 Authorization Code + Mandatory PKCE (`S256`) + RFC 9207 `iss` (`/oauth/authorize`, `/oauth/token`)
//! - Refresh Token rotation (`/oauth/token` with `grant_type=refresh_token`)
//!
//! Access tokens are minted directly as scoped `bob_bot_*` grants stored in `bot-grants.json`,
//! inheriting Bob's deny-by-default bot isolation, audit logging, and human-gated `bob_order_submit`.

use crate::{bot_access, hash_token, node_access};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

const AUTH_CODE_TTL_MS: i64 = 5 * 60 * 1000;
const CSRF_TTL_MS: i64 = 15 * 60 * 1000;
const ACCESS_TOKEN_TTL_SECS: i64 = 7 * 24 * 3600;
const REFRESH_TOKEN_TTL_MS: i64 = 180 * 24 * 3600 * 1000;
const DEFAULT_SCOPE: &str = "bob:mcp bob:todos bob:inbox bob:tickets bob:briefing bob:orders";

pub struct OAuthHttpResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub extra_headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl OAuthHttpResponse {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            extra_headers: Vec::new(),
            body: value.to_string().into_bytes(),
        }
    }

    fn html(status: u16, html: String) -> Self {
        Self {
            status,
            content_type: "text/html; charset=utf-8",
            extra_headers: vec![
                ("X-Frame-Options".to_owned(), "DENY".to_owned()),
                (
                    "Content-Security-Policy".to_owned(),
                    "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'".to_owned(),
                ),
            ],
            body: html.into_bytes(),
        }
    }

    fn redirect(location: String) -> Self {
        Self {
            status: 302,
            content_type: "text/plain; charset=utf-8",
            extra_headers: vec![("Location".to_owned(), location)],
            body: b"Redirecting...".to_vec(),
        }
    }
}

pub fn public_origin(host_header: Option<&str>, forwarded_proto: Option<&str>) -> String {
    let raw_host = host_header
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.contains('/') && !h.contains('\r') && !h.contains('\n'))
        .unwrap_or("bob-online.bobbik.org");
    let is_local = raw_host.starts_with("127.0.0.1")
        || raw_host.starts_with("localhost")
        || raw_host.starts_with("[::1]");
    let proto = if is_local {
        match forwarded_proto.map(str::trim) {
            Some(p) if p.eq_ignore_ascii_case("https") => "https",
            _ => "http",
        }
    } else {
        "https"
    };
    format!("{proto}://{raw_host}")
}

pub fn www_authenticate_header(origin: &str) -> String {
    format!(
        "Bearer realm=\"bob-mcp\", resource_metadata=\"{origin}/.well-known/oauth-protected-resource\""
    )
}

pub fn protected_resource_metadata(origin: &str) -> OAuthHttpResponse {
    OAuthHttpResponse::json(
        200,
        json!({
            "resource": format!("{origin}/api/bot/v1/mcp"),
            "authorization_servers": [origin],
            "bearer_methods_supported": ["header"],
            "scopes_supported": [
                "bob:mcp",
                "bob:todos",
                "bob:inbox",
                "bob:tickets",
                "bob:briefing",
                "bob:orders"
            ],
            "resource_name": "Bob Agent MCP"
        }),
    )
}

pub fn authorization_server_metadata(origin: &str) -> OAuthHttpResponse {
    OAuthHttpResponse::json(
        200,
        json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/oauth/authorize"),
            "token_endpoint": format!("{origin}/oauth/token"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
            "scopes_supported": [
                "bob:mcp",
                "bob:todos",
                "bob:inbox",
                "bob:tickets",
                "bob:briefing",
                "bob:orders"
            ],
            "authorization_response_iss_parameter_supported": true
        }),
    )
}

fn open_db(dir: &Path) -> Result<Connection, &'static str> {
    std::fs::create_dir_all(dir).map_err(|_| "OAUTH_STORE_UNAVAILABLE")?;
    let path = dir.join("oauth_mcp.sqlite");
    let conn = Connection::open(&path).map_err(|_| "OAUTH_STORE_UNAVAILABLE")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "OAUTH_STORE_UNAVAILABLE")?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS oauth_clients(
             client_id TEXT PRIMARY KEY,
             client_name TEXT NOT NULL,
             redirect_uris_json TEXT NOT NULL,
             created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS oauth_auth_codes(
             code_hash TEXT PRIMARY KEY,
             client_id TEXT NOT NULL,
             client_name TEXT NOT NULL,
             redirect_uri TEXT NOT NULL,
             code_challenge TEXT NOT NULL,
             resource TEXT NOT NULL,
             scope TEXT NOT NULL,
             expires_at INTEGER NOT NULL,
             used INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS oauth_csrf(
             nonce TEXT PRIMARY KEY,
             expires_at INTEGER NOT NULL,
             used INTEGER NOT NULL DEFAULT 0,
             approved_code_hash TEXT,
             approved_redirect TEXT
         );
         CREATE TABLE IF NOT EXISTS oauth_refresh_tokens(
             token_hash TEXT PRIMARY KEY,
             client_id TEXT NOT NULL,
             client_name TEXT NOT NULL,
             scope TEXT NOT NULL,
             access_token_hash TEXT NOT NULL,
             expires_at INTEGER NOT NULL,
             revoked INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|_| "OAUTH_STORE_UNAVAILABLE")?;
    let _ = conn.execute("ALTER TABLE oauth_csrf ADD COLUMN approved_code_hash TEXT", []);
    let _ = conn.execute("ALTER TABLE oauth_csrf ADD COLUMN approved_redirect TEXT", []);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

fn is_valid_redirect_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.contains('#') || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if trimmed.starts_with("https://") {
        let rest = &trimmed["https://".len()..];
        let host = rest.split('/').next().unwrap_or("");
        return !host.is_empty() && host.contains('.');
    }
    if trimmed.starts_with("http://localhost:")
        || trimmed.starts_with("http://localhost/")
        || trimmed.starts_with("http://127.0.0.1:")
        || trimmed.starts_with("http://127.0.0.1/")
    {
        return true;
    }
    false
}

fn is_trusted_hosted_callback(uri: &str) -> bool {
    let u = uri.trim();
    u == "https://vertexaisearch.cloud.google.com/oauth-redirect"
        || u.starts_with("https://oauth-redirect.googleusercontent.com/")
        || u.starts_with("https://gemini.google.com/")
        || u == "https://claude.ai/api/mcp/auth_callback"
        || u == "https://claude.com/api/mcp/auth_callback"
        || u == "https://chatgpt.com/connector_platform_oauth_redirect"
        || u == "https://platform.openai.com/apps-manage/oauth"
}

fn extract_host_display(uri: &str) -> String {
    uri.split("://")
        .nth(1)
        .unwrap_or(uri)
        .split('/')
        .next()
        .unwrap_or(uri)
        .to_owned()
}

/// RFC 7591 Dynamic Client Registration (`POST /oauth/register`).
pub fn handle_register(dir: &Path, body_str: &str, now: i64) -> OAuthHttpResponse {
    let body: Value = match serde_json::from_str::<Value>(body_str) {
        Ok(v) if v.is_object() => v,
        _ => {
            return OAuthHttpResponse::json(
                400,
                json!({"error": "invalid_client_metadata", "error_description": "Expected JSON object"}),
            )
        }
    };
    let redirect_uris: Vec<String> = match body.get("redirect_uris").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() && arr.len() <= 10 => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str().map(str::trim) else {
                    return OAuthHttpResponse::json(
                        400,
                        json!({"error": "invalid_redirect_uri", "error_description": "redirect_uris entries must be strings"}),
                    );
                };
                if !is_valid_redirect_uri(s) {
                    return OAuthHttpResponse::json(
                        400,
                        json!({"error": "invalid_redirect_uri", "error_description": "redirect_uri must be valid HTTPS or localhost"}),
                    );
                }
                out.push(s.to_owned());
            }
            out
        }
        _ => {
            return OAuthHttpResponse::json(
                400,
                json!({"error": "invalid_redirect_uri", "error_description": "redirect_uris must be a non-empty array"}),
            )
        }
    };
    let client_name = body
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(80).collect::<String>())
        .unwrap_or_else(|| format!("MCP Client ({})", extract_host_display(&redirect_uris[0])));

    let client_id = match node_access::random_base62(20) {
        Ok(r) => format!("bob_mcp_{r}"),
        Err(_) => {
            return OAuthHttpResponse::json(500, json!({"error": "server_error"}));
        }
    };
    let uris_json = match serde_json::to_string(&redirect_uris) {
        Ok(s) => s,
        Err(_) => return OAuthHttpResponse::json(500, json!({"error": "server_error"})),
    };
    let conn = match open_db(dir) {
        Ok(c) => c,
        Err(_) => return OAuthHttpResponse::json(500, json!({"error": "server_error"})),
    };
    if conn
        .execute(
            "INSERT INTO oauth_clients(client_id, client_name, redirect_uris_json, created_at) VALUES(?1, ?2, ?3, ?4)",
            params![client_id, client_name, uris_json, now],
        )
        .is_err()
    {
        return OAuthHttpResponse::json(500, json!({"error": "server_error"}));
    }

    OAuthHttpResponse::json(
        201,
        json!({
            "client_id": client_id,
            "client_name": client_name,
            "redirect_uris": redirect_uris,
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "client_id_issued_at": now / 1000
        }),
    )
}

fn resolve_client_for_authorize(
    conn: &Connection,
    client_id: &str,
    redirect_uri: &str,
) -> Result<String, &'static str> {
    if client_id.is_empty() || client_id.len() > 256 || !is_valid_redirect_uri(redirect_uri) {
        return Err("Invalid client_id or redirect_uri");
    }
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT client_name, redirect_uris_json FROM oauth_clients WHERE client_id = ?1",
            [client_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "OAuth client lookup failed")?;

    if let Some((name, uris_json)) = row {
        let uris: Vec<String> = serde_json::from_str(&uris_json).unwrap_or_default();
        if uris.iter().any(|u| u == redirect_uri) {
            return Ok(name);
        }
        return Err("redirect_uri does not match registered client");
    }

    // Support hosted AI apps using static client_ids or Client ID Metadata Documents (CIMD)
    // strictly restricted to known official callback domains.
    if is_trusted_hosted_callback(redirect_uri) {
        return Ok(format!("Remote AI App ({})", extract_host_display(redirect_uri)));
    }
    Err("Unknown client_id; register via /oauth/register first")
}

/// Browser consent page (`GET /oauth/authorize`).
pub fn handle_authorize_get(
    dir: &Path,
    query: &str,
    origin: &str,
    now: i64,
) -> OAuthHttpResponse {
    let params = parse_urlencoded(query);
    let response_type = params.get("response_type").map(String::as_str).unwrap_or("");
    let client_id = params.get("client_id").map(String::as_str).unwrap_or("").trim();
    let redirect_uri = params.get("redirect_uri").map(String::as_str).unwrap_or("").trim();
    let state = params.get("state").map(String::as_str).unwrap_or("");
    let code_challenge = params.get("code_challenge").map(String::as_str).unwrap_or("").trim();
    let code_challenge_method = params
        .get("code_challenge_method")
        .map(String::as_str)
        .unwrap_or("");
    let scope = params
        .get("scope")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SCOPE);
    let resource = params
        .get("resource")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{origin}/api/bot/v1/mcp"));

    if response_type != "code" {
        return render_error_page("不支持的授权模式（仅支持 response_type=code）");
    }
    if code_challenge.len() < 32 || code_challenge.len() > 256 || !code_challenge_method.eq_ignore_ascii_case("S256") {
        return render_error_page("缺少必需的 OAuth 2.1 PKCE (S256) 参数");
    }
    let conn = match open_db(dir) {
        Ok(c) => c,
        Err(_) => return render_error_page("无法打开节点授权存储"),
    };
    let client_name = match resolve_client_for_authorize(&conn, client_id, redirect_uri) {
        Ok(n) => n,
        Err(msg) => return render_error_page(msg),
    };

    let csrf_nonce = match node_access::random_base62(28) {
        Ok(n) => n,
        Err(_) => return render_error_page("无法生成安全随机数"),
    };
    let _ = conn.execute("DELETE FROM oauth_csrf WHERE expires_at <= ?1", [now]);
    if conn
        .execute(
            "INSERT INTO oauth_csrf(nonce, expires_at, used) VALUES(?1, ?2, 0)",
            params![csrf_nonce, now + CSRF_TTL_MS],
        )
        .is_err()
    {
        return render_error_page("无法写入授权会话");
    }
    let nonce_prefix: String = csrf_nonce.chars().take(6).collect();
    eprintln!(
        "[oauth_mcp] GET /oauth/authorize ok client_id={} redirect_host={} nonce={}",
        client_id,
        extract_host_display(redirect_uri),
        nonce_prefix
    );

    let needs_password = node_access::enabled(dir);
    let callback_host = extract_host_display(redirect_uri);
    let html = render_consent_page(
        &client_name,
        &callback_host,
        client_id,
        redirect_uri,
        state,
        code_challenge,
        scope,
        &resource,
        &csrf_nonce,
        needs_password,
        None,
    );
    OAuthHttpResponse::html(200, html)
}

/// Consent form submission (`POST /oauth/authorize`).
pub fn handle_authorize_post(
    dir: &Path,
    body_str: &str,
    origin: &str,
    now: i64,
) -> OAuthHttpResponse {
    let params = parse_urlencoded(body_str);
    let client_id = params.get("client_id").map(String::as_str).unwrap_or("").trim();
    let redirect_uri = params.get("redirect_uri").map(String::as_str).unwrap_or("").trim();
    let state = params.get("state").map(String::as_str).unwrap_or("");
    let code_challenge = params.get("code_challenge").map(String::as_str).unwrap_or("").trim();
    let scope = params
        .get("scope")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SCOPE);
    let resource = params
        .get("resource")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{origin}/api/bot/v1/mcp"));
    let csrf_nonce = params.get("csrf_nonce").map(String::as_str).unwrap_or("").trim();
    let decision = params.get("decision").map(String::as_str).unwrap_or("deny");

    let conn = match open_db(dir) {
        Ok(c) => c,
        Err(_) => return render_error_page("无法打开节点授权存储"),
    };
    let client_name = match resolve_client_for_authorize(&conn, client_id, redirect_uri) {
        Ok(n) => n,
        Err(msg) => return render_error_page(msg),
    };
    if code_challenge.len() < 32 || code_challenge.len() > 256 {
        return render_error_page("缺少必需的 PKCE 校验参数");
    }

    let nonce_prefix: String = csrf_nonce.chars().take(6).collect();
    let csrf_ok = conn
        .execute(
            "UPDATE oauth_csrf SET used = 1 WHERE nonce = ?1 AND used = 0 AND expires_at > ?2",
            params![csrf_nonce, now],
        )
        .unwrap_or(0)
        == 1;
    if !csrf_ok {
        if decision == "approve" && !csrf_nonce.is_empty() {
            let replay_row: Option<(Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT approved_code_hash, approved_redirect FROM oauth_csrf WHERE nonce = ?1 AND used = 1 AND expires_at > ?2",
                    params![csrf_nonce, now],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap_or(None);
            if let Some((Some(code_hash), Some(approved_redirect))) = replay_row {
                let code_row: Option<(String, String, String, i64, i64)> = conn
                    .query_row(
                        "SELECT client_id, redirect_uri, code_challenge, expires_at, used FROM oauth_auth_codes WHERE code_hash = ?1",
                        [&code_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()
                    .unwrap_or(None);
                if let Some((stored_cid, stored_redir, stored_challenge, code_exp, code_used)) = code_row {
                    if stored_cid == client_id
                        && stored_redir == redirect_uri
                        && stored_challenge == code_challenge
                    {
                        if code_used == 0 && code_exp > now {
                            eprintln!(
                                "[oauth_mcp] POST /oauth/authorize idempotent_replay -> 302 client_id={} redirect_host={} nonce={}",
                                client_id,
                                extract_host_display(redirect_uri),
                                nonce_prefix
                            );
                            return OAuthHttpResponse::redirect(approved_redirect);
                        }
                        if code_used != 0 {
                            eprintln!(
                                "[oauth_mcp] POST /oauth/authorize already_completed client_id={} nonce={}",
                                client_id, nonce_prefix
                            );
                            return render_error_page("该授权已完成，请返回 Gemini 查看连接状态");
                        }
                    }
                }
            }
        }
        eprintln!(
            "[oauth_mcp] POST /oauth/authorize csrf_miss client_id={} decision={} nonce={}",
            client_id, decision, nonce_prefix
        );
        return render_error_page("授权页面已过期，请从 Gemini App 重新发起连接");
    }

    let sep = if redirect_uri.contains('?') { "&" } else { "?" };
    if decision != "approve" {
        let mut loc = format!(
            "{redirect_uri}{sep}error=access_denied&iss={}",
            url_encode(origin)
        );
        if !state.is_empty() {
            loc.push_str("&state=");
            loc.push_str(&url_encode(state));
        }
        return OAuthHttpResponse::redirect(loc);
    }

    if node_access::enabled(dir) {
        let password = params.get("owner_password").map(String::as_str).unwrap_or("");
        if node_access::verify_owner_password(dir, password, now).is_err() {
            let new_nonce = node_access::random_base62(28).unwrap_or_default();
            let _ = conn.execute(
                "INSERT INTO oauth_csrf(nonce, expires_at, used) VALUES(?1, ?2, 0)",
                params![new_nonce, now + CSRF_TTL_MS],
            );
            let callback_host = extract_host_display(redirect_uri);
            return OAuthHttpResponse::html(
                401,
                render_consent_page(
                    &client_name,
                    &callback_host,
                    client_id,
                    redirect_uri,
                    state,
                    code_challenge,
                    scope,
                    &resource,
                    &new_nonce,
                    true,
                    Some("节点主口令校验失败或触发限流，请重试"),
                ),
            );
        }
    }

    let code = match node_access::random_base62(36) {
        Ok(c) => c,
        Err(_) => return render_error_page("无法生成授权码"),
    };
    let code_hash = hash_token(&code);
    let _ = conn.execute("DELETE FROM oauth_auth_codes WHERE expires_at <= ?1 OR used = 1", [now]);
    if conn
        .execute(
            "INSERT INTO oauth_auth_codes(code_hash, client_id, client_name, redirect_uri, code_challenge, resource, scope, expires_at, used) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            params![
                code_hash,
                client_id,
                client_name,
                redirect_uri,
                code_challenge,
                resource,
                scope,
                now + AUTH_CODE_TTL_MS
            ],
        )
        .is_err()
    {
        return render_error_page("保存授权码失败");
    }

    let mut loc = format!(
        "{redirect_uri}{sep}code={}&iss={}",
        url_encode(&code),
        url_encode(origin)
    );
    if !state.is_empty() {
        loc.push_str("&state=");
        loc.push_str(&url_encode(state));
    }
    let _ = conn.execute(
        "UPDATE oauth_csrf SET approved_code_hash = ?1, approved_redirect = ?2 WHERE nonce = ?3",
        params![code_hash, loc, csrf_nonce],
    );
    eprintln!(
        "[oauth_mcp] POST /oauth/authorize approved -> 302 client_id={} redirect_host={} nonce={}",
        client_id,
        extract_host_display(redirect_uri),
        nonce_prefix
    );
    OAuthHttpResponse::redirect(loc)
}

/// Token Exchange & Refresh (`POST /oauth/token`).
pub fn handle_token(
    dir: &Path,
    auth_header: Option<&str>,
    content_type: Option<&str>,
    body_str: &str,
    now: i64,
) -> OAuthHttpResponse {
    let params = if content_type
        .map(|ct| ct.to_ascii_lowercase().contains("application/json"))
        .unwrap_or(false)
        || body_str.trim_start().starts_with('{')
    {
        parse_json_params(body_str)
    } else {
        parse_urlencoded(body_str)
    };

    let basic_client_id = extract_basic_username(auth_header);
    let grant_type = params.get("grant_type").map(String::as_str).unwrap_or("");
    let client_id = params
        .get("client_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(basic_client_id.as_deref())
        .unwrap_or("");

    let conn = match open_db(dir) {
        Ok(c) => c,
        Err(_) => return OAuthHttpResponse::json(500, json!({"error": "server_error"})),
    };

    let resp = match grant_type {
        "authorization_code" => {
            let code = params.get("code").map(String::as_str).unwrap_or("").trim();
            let redirect_uri = params.get("redirect_uri").map(String::as_str).unwrap_or("").trim();
            let code_verifier = params.get("code_verifier").map(String::as_str).unwrap_or("").trim();
            if code.is_empty() || code_verifier.len() < 43 || code_verifier.len() > 128 {
                return OAuthHttpResponse::json(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Missing code or valid PKCE code_verifier"}),
                );
            }
            let code_hash = hash_token(code);
            let row: Option<(String, String, String, String, String, i64, i64)> = conn
                .query_row(
                    "SELECT client_id, client_name, redirect_uri, code_challenge, scope, expires_at, used FROM oauth_auth_codes WHERE code_hash = ?1",
                    [&code_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )
                .optional()
                .unwrap_or(None);

            let Some((stored_cid, client_name, stored_redir, stored_challenge, scope, expires_at, used)) = row else {
                return OAuthHttpResponse::json(400, json!({"error": "invalid_grant"}));
            };
            // Mark single-use immediately before issuing tokens.
            let consumed = conn
                .execute(
                    "UPDATE oauth_auth_codes SET used = 1 WHERE code_hash = ?1 AND used = 0",
                    [&code_hash],
                )
                .unwrap_or(0);
            if used != 0 || consumed != 1 || expires_at <= now {
                return OAuthHttpResponse::json(400, json!({"error": "invalid_grant"}));
            }
            if (!client_id.is_empty() && client_id != stored_cid)
                || (!redirect_uri.is_empty() && redirect_uri != stored_redir)
            {
                return OAuthHttpResponse::json(
                    400,
                    json!({"error": "invalid_grant", "error_description": "client_id or redirect_uri mismatch"}),
                );
            }
            let computed_challenge = pkce_s256(code_verifier);
            if computed_challenge != stored_challenge {
                return OAuthHttpResponse::json(
                    400,
                    json!({"error": "invalid_grant", "error_description": "PKCE verification failed"}),
                );
            }

            mint_token_pair(dir, &conn, &stored_cid, &client_name, &scope, None, now)
        }
        "refresh_token" => {
            let rt = params.get("refresh_token").map(String::as_str).unwrap_or("").trim();
            if rt.is_empty() {
                return OAuthHttpResponse::json(400, json!({"error": "invalid_grant"}));
            }
            let rt_hash = hash_token(rt);
            let row: Option<(String, String, String, String, i64, i64)> = conn
                .query_row(
                    "SELECT client_id, client_name, scope, access_token_hash, expires_at, revoked FROM oauth_refresh_tokens WHERE token_hash = ?1",
                    [&rt_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()
                .unwrap_or(None);

            let Some((stored_cid, client_name, scope, old_at_hash, expires_at, revoked)) = row else {
                return OAuthHttpResponse::json(400, json!({"error": "invalid_grant"}));
            };
            if revoked != 0 || expires_at <= now || (!client_id.is_empty() && client_id != stored_cid) {
                return OAuthHttpResponse::json(400, json!({"error": "invalid_grant"}));
            }
            let _ = conn.execute(
                "UPDATE oauth_refresh_tokens SET revoked = 1 WHERE token_hash = ?1",
                [&rt_hash],
            );
            mint_token_pair(
                dir,
                &conn,
                &stored_cid,
                &client_name,
                &scope,
                Some(&old_at_hash),
                now,
            )
        }
        _ => OAuthHttpResponse::json(
            400,
            json!({"error": "unsupported_grant_type"}),
        ),
    };
    eprintln!(
        "[oauth_mcp] POST /oauth/token grant_type={} client_id={} status={}",
        grant_type, client_id, resp.status
    );
    resp
}

fn mint_token_pair(
    dir: &Path,
    conn: &Connection,
    client_id: &str,
    client_name: &str,
    scope: &str,
    revoke_old_access_hash: Option<&str>,
    now: i64,
) -> OAuthHttpResponse {
    let access_token = match node_access::random_base62(40) {
        Ok(r) => format!("bob_bot_{r}"),
        Err(_) => return OAuthHttpResponse::json(500, json!({"error": "server_error"})),
    };
    let refresh_token = match node_access::random_base62(44) {
        Ok(r) => format!("bob_rt_{r}"),
        Err(_) => return OAuthHttpResponse::json(500, json!({"error": "server_error"})),
    };
    let access_hash = hash_token(&access_token);
    let refresh_hash = hash_token(&refresh_token);
    let expires_at = now + ACCESS_TOKEN_TTL_SECS * 1000;

    let actor_slug: String = client_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .take(36)
        .collect();
    let actor = format!("oauth:{}", actor_slug.trim_matches('_'));
    let grant = bot_access::Grant {
        username: if actor == "oauth:" { "oauth:remote_mcp".to_owned() } else { actor },
        token_hash: access_hash.clone(),
        expires_at,
        no_expiry: false,
        revoked: false,
        projects: Vec::new(),
        all_projects: true,
        sessions: Vec::new(),
        organize: false,
        todos_read: true,
        todos_create: true,
        todos_unassigned: true,
        todos_update: true,
        briefing_read: true,
        orders_submit: true,
        orders_read: true,
        inbox_write: true,
        tickets_write: true,
        delegate_ask: false,
        delegate_harnesses: Vec::new(),
    };

    if bot_access::upsert_oauth_grant(dir, grant, revoke_old_access_hash).is_err() {
        return OAuthHttpResponse::json(500, json!({"error": "server_error"}));
    }
    if conn
        .execute(
            "INSERT INTO oauth_refresh_tokens(token_hash, client_id, client_name, scope, access_token_hash, expires_at, revoked) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![refresh_hash, client_id, client_name, scope, access_hash, now + REFRESH_TOKEN_TTL_MS],
        )
        .is_err()
    {
        return OAuthHttpResponse::json(500, json!({"error": "server_error"}));
    }

    OAuthHttpResponse::json(
        200,
        json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_TTL_SECS,
            "refresh_token": refresh_token,
            "scope": scope
        }),
    )
}

fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url_encode(&digest)
}

fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        let b1 = if i + 1 < bytes.len() { bytes[i + 1] } else { 0 };
        let b2 = if i + 2 < bytes.len() { bytes[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if i + 2 < bytes.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

fn extract_basic_username(auth_header: Option<&str>) -> Option<String> {
    let b64 = auth_header?.strip_prefix("Basic ")?.trim();
    let decoded = base64_decode_standard(b64)?;
    let text = String::from_utf8(decoded).ok()?;
    let (user, _) = text.split_once(':')?;
    let trimmed = user.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) }
}

fn base64_decode_standard(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn parse_urlencoded(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in input.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(url_decode(k), url_decode(v));
    }
    map
}

fn parse_json_params(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(input) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k, s.to_owned());
            }
        }
    }
    map
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn render_error_page(msg: &str) -> OAuthHttpResponse {
    let html = format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Bob MCP 授权错误</title><style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#0e0f12;color:#eceef2;font:14px/1.6 system-ui,-apple-system,sans-serif;padding:20px}}.card{{max-width:420px;width:100%;background:#16181c;border:1px solid rgba(255,255,255,.1);border-radius:16px;padding:24px}}h1{{margin:0 0 8px;font-size:17px}}p{{margin:0;color:#98a0ae}}</style></head><body><div class="card"><h1>无法完成授权</h1><p>{}</p></div></body></html>"#,
        html_escape(msg)
    );
    OAuthHttpResponse::html(400, html)
}

#[allow(clippy::too_many_arguments)]
fn render_consent_page(
    client_name: &str,
    callback_host: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    scope: &str,
    resource: &str,
    csrf_nonce: &str,
    needs_password: bool,
    error_banner: Option<&str>,
) -> String {
    let err_html = error_banner
        .map(|e| format!(r#"<div class="err">{}</div>"#, html_escape(e)))
        .unwrap_or_default();
    let pw_html = if needs_password {
        r#"<label class="field"><span>节点主口令</span><input type="password" name="owner_password" required autocomplete="current-password" placeholder="输入 Bob 节点主口令" /></label>"#
    } else {
        r#"<div class="verified-note">当前浏览器会话已通过节点访问校验，确认客户端信息后点击下方按钮即可接入。</div>"#
    };
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>授权接入 Bob Agent MCP</title>
<style>
:root {{ color-scheme: dark light; }}
* {{ box-sizing: border-box; }}
body {{
  margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 20px;
  background: #0e0f12; color: #eceef2;
  font: 14px/1.55 -apple-system, BlinkMacSystemFont, "PingFang SC", "Segoe UI", sans-serif;
}}
.card {{
  width: 100%; max-width: 440px; background: #16181c;
  border: 1px solid rgba(255,255,255,.1); border-radius: 18px;
  padding: 24px; box-shadow: 0 24px 60px rgba(0,0,0,.55);
}}
.badge {{
  display: inline-block; font-size: 11px; font-weight: 600; padding: 3px 9px;
  border-radius: 999px; background: rgba(78,141,245,.16); color: #8ab4f8; margin-bottom: 10px;
}}
h1 {{ margin: 0; font-size: 18px; font-weight: 700; letter-spacing: -.01em; }}
.sub {{ margin: 6px 0 16px; color: #98a0ae; font-size: 13px; }}
.client-box {{
  background: #111317; border: 1px solid rgba(255,255,255,.08); border-radius: 12px;
  padding: 12px 14px; margin-bottom: 16px; font-size: 12.5px;
}}
.client-box strong {{ display: block; font-size: 13.5px; color: #eceef2; }}
.client-box span {{ color: #7e8796; word-break: break-all; }}
.perms {{ margin: 0 0 16px; padding-left: 18px; color: #c7cdd8; font-size: 13px; }}
.perms li {{ margin: 6px 0; }}
.guard {{
  background: rgba(52,199,123,.1); border: 1px solid rgba(52,199,123,.25);
  color: #79e2aa; border-radius: 10px; padding: 10px 12px; font-size: 12px; margin-bottom: 16px;
}}
.verified-note {{
  color: #98a0ae; font-size: 12px; margin-bottom: 16px;
}}
.err {{
  background: rgba(226,92,92,.14); border: 1px solid rgba(226,92,92,.35);
  color: #f39a9a; border-radius: 10px; padding: 10px 12px; font-size: 12.5px; margin-bottom: 14px;
}}
.field {{ display: flex; flex-direction: column; gap: 6px; margin-bottom: 16px; font-size: 12.5px; color: #98a0ae; }}
.field input {{
  padding: 10px 12px; border-radius: 10px; border: 1px solid rgba(255,255,255,.14);
  background: #111317; color: #eceef2; font: inherit;
}}
.actions {{ display: flex; gap: 10px; }}
.btn {{
  flex: 1; padding: 10px 14px; border-radius: 10px; font: 600 13.5px/1.2 inherit;
  cursor: pointer; border: 1px solid transparent;
}}
.btn-primary {{ background: #3b82f6; color: #ffffff; }}
.btn-primary:hover {{ background: #2563eb; }}
.btn-ghost {{ background: #1c1f25; color: #c7cdd8; border-color: rgba(255,255,255,.1); }}
.btn-ghost:hover {{ background: #242830; }}
</style>
</head>
<body>
<div class="card">
  <span class="badge">Bob Agent · OAuth 2.1 MCP</span>
  <h1>授权外部 AI 应用接入 Bob</h1>
  <p class="sub">该应用请求通过 MCP 连接你的个人 Bob 节点。</p>
  <div class="client-box">
    <strong>{client_name}</strong>
    <span>回调域名：{callback_host}</span>
  </div>
  <ul class="perms">
    <li>读取、创建与更新日常及外部工作平台待办</li>
    <li>往 Bob 收集箱写入灵感与链接、保存机票/车票/电影票到票夹与日历</li>
    <li>查看脱敏全局项目简报并提交派单请求</li>
  </ul>
  <div class="guard">安全门禁：所有节点执行类派单均停留在待审批状态，须由你在 Bob 中手动批准后才可执行；不暴露 API 密钥与本地 Shell 权限。</div>
  {err_html}
  <form method="POST" action="/oauth/authorize">
    <input type="hidden" name="client_id" value="{client_id}" />
    <input type="hidden" name="redirect_uri" value="{redirect_uri}" />
    <input type="hidden" name="state" value="{state}" />
    <input type="hidden" name="code_challenge" value="{code_challenge}" />
    <input type="hidden" name="scope" value="{scope}" />
    <input type="hidden" name="resource" value="{resource}" />
    <input type="hidden" name="csrf_nonce" value="{csrf_nonce}" />
    {pw_html}
    <div class="actions">
      <button type="submit" name="decision" value="deny" class="btn btn-ghost">拒绝</button>
      <button type="submit" name="decision" value="approve" class="btn btn-primary">批准接入 Bob</button>
    </div>
  </form>
</div>
</body>
</html>"#,
        client_name = html_escape(client_name),
        callback_host = html_escape(callback_host),
        client_id = html_escape(client_id),
        redirect_uri = html_escape(redirect_uri),
        state = html_escape(state),
        code_challenge = html_escape(code_challenge),
        scope = html_escape(scope),
        resource = html_escape(resource),
        csrf_nonce = html_escape(csrf_nonce),
        err_html = err_html,
        pw_html = pw_html,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BobNodeConfig, NodeContext};

    #[test]
    fn oauth_2_1_pkce_dcr_flow_mints_scoped_mcp_token_and_rotates_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = BobNodeConfig {
            bind_addr: "127.0.0.1:0".into(),
            data_dir: dir.path().into(),
            static_dir: None,
            legacy_db_path: None,
        };
        let mut ctx = NodeContext::open(&cfg).unwrap();
        let origin = "https://bob-online.bobbik.org";
        let now = 1_798_500_000_000i64;

        // 1. Metadata discovery
        let prm = protected_resource_metadata(origin);
        assert_eq!(prm.status, 200);
        let prm_json: Value = serde_json::from_slice(&prm.body).unwrap();
        assert_eq!(prm_json["resource"], "https://bob-online.bobbik.org/api/bot/v1/mcp");
        assert_eq!(prm_json["authorization_servers"][0], origin);

        let asm = authorization_server_metadata(origin);
        assert_eq!(asm.status, 200);
        let asm_json: Value = serde_json::from_slice(&asm.body).unwrap();
        assert_eq!(asm_json["code_challenge_methods_supported"][0], "S256");

        // 2. Dynamic Client Registration (Gemini callback)
        let reg = handle_register(
            dir.path(),
            &json!({
                "client_name": "Gemini App",
                "redirect_uris": ["https://vertexaisearch.cloud.google.com/oauth-redirect"]
            })
            .to_string(),
            now,
        );
        assert_eq!(reg.status, 201);
        let reg_json: Value = serde_json::from_slice(&reg.body).unwrap();
        let client_id = reg_json["client_id"].as_str().unwrap();

        // 3. Authorize GET -> renders consent with CSRF nonce
        let verifier = "gemini_pkce_verifier_0123456789abcdefghijklmnopqrstuvwxyz_ABCDEF";
        let challenge = pkce_s256(verifier);
        let query = format!(
            "response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=xyz123",
            url_encode(client_id),
            url_encode("https://vertexaisearch.cloud.google.com/oauth-redirect"),
            url_encode(&challenge)
        );
        let get_resp = handle_authorize_get(dir.path(), &query, origin, now);
        assert_eq!(get_resp.status, 200);
        let csp = get_resp
            .extra_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Content-Security-Policy"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        assert!(
            !csp.contains("form-action"),
            "OAuth consent CSP must not block cross-origin 302 form redirects: {csp}"
        );
        let html = String::from_utf8(get_resp.body).unwrap();
        let marker = r#"name="csrf_nonce" value=""#;
        let idx = html.find(marker).unwrap() + marker.len();
        let end = html[idx..].find('"').unwrap();
        let nonce = &html[idx..idx + end];

        // 4. Authorize POST approve -> 302 with code + state + iss
        let form_body = format!(
            "client_id={}&redirect_uri={}&state=xyz123&code_challenge={}&scope=bob%3Amcp&csrf_nonce={}&decision=approve",
            url_encode(client_id),
            url_encode("https://vertexaisearch.cloud.google.com/oauth-redirect"),
            url_encode(&challenge),
            url_encode(nonce)
        );
        let post_resp = handle_authorize_post(dir.path(), &form_body, origin, now + 1000);
        assert_eq!(post_resp.status, 302);
        let location = post_resp
            .extra_headers
            .iter()
            .find(|(k, _)| k == "Location")
            .unwrap()
            .1
            .clone();
        // Duplicate POST with the same csrf_nonce while auth code is still unused replays the same 302 redirect
        let replay_resp = handle_authorize_post(dir.path(), &form_body, origin, now + 1500);
        assert_eq!(replay_resp.status, 302);
        let replay_location = replay_resp
            .extra_headers
            .iter()
            .find(|(k, _)| k == "Location")
            .unwrap()
            .1
            .clone();
        assert_eq!(replay_location, location);
        assert!(location.contains("state=xyz123"));
        assert!(location.contains("iss=https%3A%2F%2Fbob-online.bobbik.org"));
        let code_qs = location.split('?').nth(1).unwrap();
        let code_map = parse_urlencoded(code_qs);
        let auth_code = code_map.get("code").unwrap().clone();

        // 5. Wrong PKCE verifier is rejected (and consumes code)
        let bad_tok = handle_token(
            dir.path(),
            None,
            Some("application/x-www-form-urlencoded"),
            &format!(
                "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier=wrong_verifier_0123456789abcdefghijklmnopqrstuvwxyz_0000",
                url_encode(&auth_code),
                url_encode(client_id),
                url_encode("https://vertexaisearch.cloud.google.com/oauth-redirect")
            ),
            now + 2000,
        );
        assert_eq!(bad_tok.status, 400);

        // Re-issue a fresh code and exchange with the real PKCE verifier
        let get_resp2 = handle_authorize_get(dir.path(), &query, origin, now + 3000);
        let html2 = String::from_utf8(get_resp2.body).unwrap();
        let idx2 = html2.find(marker).unwrap() + marker.len();
        let nonce2 = &html2[idx2..idx2 + html2[idx2..].find('"').unwrap()];
        let post_resp2 = handle_authorize_post(
            dir.path(),
            &format!(
                "client_id={}&redirect_uri={}&state=xyz123&code_challenge={}&scope=bob%3Amcp&csrf_nonce={}&decision=approve",
                url_encode(client_id),
                url_encode("https://vertexaisearch.cloud.google.com/oauth-redirect"),
                url_encode(&challenge),
                url_encode(nonce2)
            ),
            origin,
            now + 4000,
        );
        let loc2 = post_resp2.extra_headers.iter().find(|(k, _)| k == "Location").unwrap().1.clone();
        let code2 = parse_urlencoded(loc2.split('?').nth(1).unwrap()).remove("code").unwrap();

        let tok_resp = handle_token(
            dir.path(),
            None,
            Some("application/x-www-form-urlencoded"),
            &format!(
                "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier={}",
                url_encode(&code2),
                url_encode(client_id),
                url_encode("https://vertexaisearch.cloud.google.com/oauth-redirect"),
                url_encode(verifier)
            ),
            now + 5000,
        );
        assert_eq!(tok_resp.status, 200);
        let tok_json: Value = serde_json::from_slice(&tok_resp.body).unwrap();
        let access_token = tok_json["access_token"].as_str().unwrap();
        let refresh_token = tok_json["refresh_token"].as_str().unwrap();
        assert!(access_token.starts_with("bob_bot_"));
        assert!(refresh_token.starts_with("bob_rt_"));

        // 6. Access token works on MCP tools/list & bob_inbox_capture
        let (st_list, list_val) = bot_access::handle(
            &mut ctx,
            Some(&format!("Bearer {access_token}")),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            now + 6000,
        );
        assert_eq!(st_list, 200);
        let tools_str = list_val.to_string();
        assert!(tools_str.contains("bob_todos"));
        assert!(tools_str.contains("bob_inbox_capture"));
        assert!(tools_str.contains("bob_ticket_save"));
        assert!(tools_str.contains("bob_order_submit"));

        let (st_cap, cap_val) = bot_access::handle(
            &mut ctx,
            Some(&format!("Bearer {access_token}")),
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bob_inbox_capture","arguments":{"content":"Idea from Gemini App"}}}),
            now + 7000,
        );
        assert_eq!(st_cap, 200);
        assert_eq!(cap_val["result"]["isError"], false);

        // 7. Refresh token rotates access token and revokes old access token
        let ref_resp = handle_token(
            dir.path(),
            None,
            Some("application/x-www-form-urlencoded"),
            &format!(
                "grant_type=refresh_token&refresh_token={}&client_id={}",
                url_encode(refresh_token),
                url_encode(client_id)
            ),
            now + 8000,
        );
        assert_eq!(ref_resp.status, 200);
        let ref_json: Value = serde_json::from_slice(&ref_resp.body).unwrap();
        let new_access = ref_json["access_token"].as_str().unwrap();
        assert_ne!(new_access, access_token);

        let (old_st, _) = bot_access::handle(
            &mut ctx,
            Some(&format!("Bearer {access_token}")),
            &json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
            now + 9000,
        );
        assert_eq!(old_st, 401);
        let (new_st, _) = bot_access::handle(
            &mut ctx,
            Some(&format!("Bearer {new_access}")),
            &json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
            now + 9000,
        );
        assert_eq!(new_st, 200);
    }
}
