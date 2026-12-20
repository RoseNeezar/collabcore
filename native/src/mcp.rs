// Reusable remote MCP client (Streamable HTTP JSON-RPC 2.0) and OAuth 2.1 + PKCE + DCR engine.
// Mirrors the loopback-callback WKWebView OAuth pattern in t3.rs, extended with RFC 9728 / RFC 8414
// discovery and refresh-token rotation for third-party remote MCP servers.
use crate::store::SourceAuthState;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;

const PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Clone)]
pub enum McpError {
    NeedsAuth,
    NoDynamicRegistration,
    RegistrationRejected(u16, #[allow(dead_code)] String),
    Cancelled,
    AccessDenied,
    Protocol(String),
    Http(String),
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsAuth => write!(f, "Sign-in required"),
            Self::NoDynamicRegistration => write!(f, "Server does not support automatic app sign-in"),
            Self::RegistrationRejected(code, _) => write!(f, "Server declined app sign-in (HTTP {code})"),
            Self::Cancelled => write!(f, "Sign-in cancelled"),
            Self::AccessDenied => write!(f, "Access was not granted"),
            Self::Protocol(m) | Self::Http(m) => write!(f, "{m}"),
        }
    }
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(crate::t3::system_tls())
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent()
}

/// Splits `https://host:port/some/path` into `("https://host:port", "/some/path")`.
pub fn split_origin_path(url: &str) -> Option<(String, String)> {
    let scheme_end = url.find("://")?;
    let after_scheme = &url[scheme_end + 3..];
    let (authority, rest) = match after_scheme.find(['/', '?', '#']) {
        Some(i) => (&after_scheme[..i], &after_scheme[i..]),
        None => (after_scheme, ""),
    };
    if authority.is_empty() {
        return None;
    }
    let origin = format!("{}{authority}", &url[..scheme_end + 3]);
    let path = rest.split(['?', '#']).next().unwrap_or("");
    Some((origin, path.to_string()))
}

#[derive(Debug, Clone)]
pub struct OAuthDiscovery {
    pub resource: String,
    pub auth_origin: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    #[allow(dead_code)]
    pub scopes_supported: Vec<String>,
}

/// Extracts `resource_metadata="..."` from a `WWW-Authenticate` header.
fn parse_resource_metadata_header(header: &str) -> Option<String> {
    let key = "resource_metadata=\"";
    let start = header.find(key)? + key.len();
    let end = header[start..].find('"')?;
    let val = &header[start..start + end];
    if val.starts_with("http://") || val.starts_with("https://") {
        Some(val.to_string())
    } else {
        None
    }
}

const MAX_MCP_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

fn read_body_bounded(body: &mut ureq::Body) -> Result<String, McpError> {
    body.with_config()
        .limit(MAX_MCP_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("limit") || msg.contains("too large") || msg.contains("BodyExceedsLimit") {
                McpError::Http("That page is too large to fetch right now".into())
            } else {
                McpError::Http(format!("Couldn't read response: {msg}"))
            }
        })
}

fn get_json(agent: &ureq::Agent, url: &str) -> Option<Value> {
    let mut res = agent.get(url).header("Accept", "application/json").call().ok()?;
    if res.status().as_u16() != 200 {
        return None;
    }
    res.body_mut().with_config().limit(1024 * 1024).read_json::<Value>().ok()
}

/// Discovers OAuth 2.1 endpoints using RFC 9728 (Protected Resource Metadata) and RFC 8414 (AS Metadata).
pub fn discover_oauth(endpoint: &str) -> Result<OAuthDiscovery, McpError> {
    let agent = http();
    let (origin, path) = split_origin_path(endpoint).ok_or_else(|| McpError::Protocol("Invalid server URL".into()))?;

    // 1. Probe MCP endpoint to pick up WWW-Authenticate resource_metadata if present.
    let mut prm_candidates: Vec<String> = Vec::new();
    let probe_body = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "CollabCore", "version": "0.1" }
        }
    });
    if let Ok(res) = agent
        .post(endpoint)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", PROTOCOL_VERSION)
        .send_json(&probe_body)
    {
        if let Some(wa) = res.headers().get("www-authenticate").and_then(|v| v.to_str().ok()) {
            if let Some(rm) = parse_resource_metadata_header(wa) {
                prm_candidates.push(rm);
            }
        }
    }
    if !path.is_empty() && path != "/" {
        prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
    }
    prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    let mut prm: Option<Value> = None;
    for candidate in prm_candidates {
        if let Some(doc) = get_json(&agent, &candidate) {
            prm = Some(doc);
            break;
        }
    }

    let resource = prm
        .as_ref()
        .and_then(|p| p.get("resource"))
        .and_then(Value::as_str)
        .unwrap_or(endpoint)
        .to_string();
    let scopes_supported: Vec<String> = prm
        .as_ref()
        .and_then(|p| p.get("scopes_supported"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let auth_server = prm
        .as_ref()
        .and_then(|p| p.get("authorization_servers"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .unwrap_or(&origin)
        .trim_end_matches('/')
        .to_string();

    // 2. Discover Authorization Server Metadata (RFC 8414, supporting path insertion).
    let mut asm_candidates: Vec<String> = Vec::new();
    if let Some((as_origin, as_path)) = split_origin_path(&auth_server) {
        if !as_path.is_empty() && as_path != "/" {
            asm_candidates.push(format!("{as_origin}/.well-known/oauth-authorization-server{as_path}"));
        }
    }
    asm_candidates.push(format!("{auth_server}/.well-known/oauth-authorization-server"));
    asm_candidates.push(format!("{auth_server}/.well-known/openid-configuration"));

    let mut asm: Option<Value> = None;
    for candidate in asm_candidates {
        if let Some(doc) = get_json(&agent, &candidate) {
            asm = Some(doc);
            break;
        }
    }
    let asm = asm.ok_or_else(|| McpError::Http("Couldn't reach the server's sign-in details".into()))?;

    let authorization_endpoint = asm
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::Protocol("Missing authorization endpoint".into()))?
        .to_string();
    let token_endpoint = asm
        .get("token_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::Protocol("Missing token endpoint".into()))?
        .to_string();
    let registration_endpoint = asm.get("registration_endpoint").and_then(Value::as_str).map(String::from);
    let auth_origin = split_origin_path(&authorization_endpoint).map(|(o, _)| o).unwrap_or(origin);

    Ok(OAuthDiscovery {
        resource,
        auth_origin,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        scopes_supported,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuthRedirect {
    /// Dynamic loopback port: `http://127.0.0.1:<port>/callback`.
    LoopbackAnyPort,
    /// Fixed loopback host and port: `http://<host>:<port>/callback` (e.g. Slack PKCE).
    FixedLoopback { host: &'static str, port: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthOptions {
    /// Pre-registered static OAuth client_id. When None, uses RFC 7591 dynamic client registration.
    pub client_id: Option<String>,
    /// Callback redirect policy.
    pub redirect: OAuthRedirect,
    /// Whether to include RFC 8707 `resource` on /authorize and /token.
    pub send_resource: bool,
    /// If Some(source), exchange and refresh tokens via `<service>/oauth/token` so client secrets stay off-device.
    pub token_proxy_source: Option<&'static str>,
    /// Extra query parameters appended to /authorize (e.g. `("access_type", "offline")`).
    pub extra_auth_params: Vec<(&'static str, &'static str)>,
}

impl Default for OAuthOptions {
    fn default() -> Self {
        Self {
            client_id: None,
            redirect: OAuthRedirect::LoopbackAnyPort,
            send_resource: true,
            token_proxy_source: None,
            extra_auth_params: Vec::new(),
        }
    }
}

pub struct OAuthPending {
    pub listener: TcpListener,
    pub redirect: String,
    pub auth_origin: String,
    state: String,
    verifier: String,
    client_id: String,
    token_endpoint: String,
    resource: Option<String>,
    token_proxy: Option<(String, String)>,
}

fn saved_callback_port(auth: &SourceAuthState) -> Option<u16> {
    let uri = auth.client.as_ref()?.get("redirect_uris")?.as_array()?.first()?.as_str()?;
    let rest = uri
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| uri.strip_prefix("http://localhost:"))?;
    let port = rest.split('/').next()?;
    port.parse().ok()
}

/// Starts OAuth 2.1 + PKCE (pre-registered client or RFC 7591 DCR) for a remote MCP server.
pub fn begin_oauth(
    endpoint: &str,
    requested_scopes: &[String],
    options: &OAuthOptions,
    token_proxy_base_url: Option<&str>,
    saved: &mut SourceAuthState,
) -> Result<(String, OAuthPending), McpError> {
    let disc = discover_oauth(endpoint)?;
    let same_endpoint = saved.endpoint.as_deref() == Some(endpoint);

    let (listener, redirect) = match options.redirect {
        OAuthRedirect::FixedLoopback { host, port } => {
            let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|_| {
                McpError::Http(format!("Local sign-in port {port} is busy; close what is using it and try again"))
            })?;
            (listener, format!("http://{host}:{port}/callback"))
        }
        OAuthRedirect::LoopbackAnyPort => {
            let listener = if same_endpoint && options.client_id.is_none() {
                saved_callback_port(saved)
                    .and_then(|p| TcpListener::bind(("127.0.0.1", p)).ok())
                    .or_else(|| TcpListener::bind(("127.0.0.1", 0)).ok())
            } else {
                TcpListener::bind(("127.0.0.1", 0)).ok()
            }
            .ok_or_else(|| McpError::Http("Couldn't open local sign-in callback port".into()))?;
            let port = listener.local_addr().map_err(|e| McpError::Http(e.to_string()))?.port();
            (listener, format!("http://127.0.0.1:{port}/callback"))
        }
    };

    let resource_opt = if options.send_resource { Some(disc.resource.clone()) } else { None };
    let token_proxy = options.token_proxy_source.and_then(|src| {
        let base = token_proxy_base_url?.trim().trim_end_matches('/');
        if base.is_empty() {
            None
        } else {
            Some((format!("{base}/oauth/token"), src.to_string()))
        }
    });

    let client_id = if let Some(static_cid) = options.client_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let cid = static_cid.to_string();
        saved.endpoint = Some(endpoint.to_string());
        saved.resource = resource_opt.clone();
        saved.token_endpoint = Some(disc.token_endpoint.clone());
        saved.token_proxy_url = token_proxy.as_ref().map(|(u, _)| u.clone());
        saved.token_proxy_source = token_proxy.as_ref().map(|(_, s)| s.clone());
        saved.client = Some(json!({
            "client_id": &cid,
            "redirect_uris": [&redirect],
            "pre_registered": true
        }));
        cid
    } else {
        let reuse = same_endpoint
            && saved
                .client
                .as_ref()
                .and_then(|c| c.get("redirect_uris"))
                .and_then(Value::as_array)
                .is_some_and(|u| u.iter().any(|v| v.as_str() == Some(&redirect)));

        if reuse {
            saved.token_proxy_url = token_proxy.as_ref().map(|(u, _)| u.clone());
            saved.token_proxy_source = token_proxy.as_ref().map(|(_, s)| s.clone());
            saved
                .client
                .as_ref()
                .and_then(|c| c.get("client_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::Protocol("Saved client missing client_id".into()))?
                .to_string()
        } else {
            let reg_url = disc.registration_endpoint.as_deref().ok_or(McpError::NoDynamicRegistration)?;
            let mut reg_body = json!({
                "client_name": "CollabCore",
                "redirect_uris": [&redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none"
            });
            if !requested_scopes.is_empty() {
                reg_body["scope"] = json!(requested_scopes.join(" "));
            }
            let mut res = http()
                .post(reg_url)
                .header("Accept", "application/json")
                .send_json(&reg_body)
                .map_err(|e| McpError::Http(format!("Couldn't register client: {e}")))?;
            let status = res.status().as_u16();
            let text = res.body_mut().read_to_string().unwrap_or_default();
            if status != 200 && status != 201 {
                return Err(McpError::RegistrationRejected(status, text.chars().take(120).collect()));
            }
            let client: Value = serde_json::from_str(&text).map_err(|_| McpError::Protocol("Invalid registration response".into()))?;
            let cid = client
                .get("client_id")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::Protocol("Registration response missing client_id".into()))?
                .to_string();
            saved.endpoint = Some(endpoint.to_string());
            saved.resource = resource_opt.clone();
            saved.token_endpoint = Some(disc.token_endpoint.clone());
            saved.token_proxy_url = token_proxy.as_ref().map(|(u, _)| u.clone());
            saved.token_proxy_source = token_proxy.as_ref().map(|(_, s)| s.clone());
            saved.client = Some(client);
            cid
        }
    };

    let mut rand = [0u8; 32];
    rand[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    rand[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    let verifier = URL_SAFE_NO_PAD.encode(rand);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = URL_SAFE_NO_PAD.encode(Uuid::new_v4().as_bytes());

    let mut params = vec![
        ("response_type", "code".to_string()),
        ("client_id", client_id.clone()),
        ("redirect_uri", redirect.clone()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".to_string()),
        ("state", state.clone()),
    ];
    if let Some(res) = &resource_opt {
        params.push(("resource", res.clone()));
    }
    if !requested_scopes.is_empty() {
        params.push(("scope", requested_scopes.join(" ")));
    }
    for (k, v) in &options.extra_auth_params {
        params.push((*k, (*v).to_string()));
    }
    let query: String = params.iter().map(|(k, v)| format!("{k}={}", urlencode(v))).collect::<Vec<_>>().join("&");
    let sep = if disc.authorization_endpoint.contains('?') { '&' } else { '?' };
    let auth_url = format!("{}{sep}{query}", disc.authorization_endpoint);

    Ok((
        auth_url,
        OAuthPending {
            listener,
            redirect,
            auth_origin: disc.auth_origin,
            state,
            verifier,
            client_id,
            token_endpoint: disc.token_endpoint,
            resource: resource_opt,
            token_proxy,
        },
    ))
}

/// Waits for the loopback OAuth callback and exchanges the authorization code for tokens.
pub fn finish_oauth(pending: OAuthPending, saved: &mut SourceAuthState, endpoint: &str, cancel: &AtomicBool) -> Result<(), McpError> {
    let _ = pending.listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut stream = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(McpError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(McpError::Http("Sign-in timed out".into()));
        }
        match pending.listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(McpError::Http(format!("Callback failed: {e}"))),
        }
    };
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).unwrap_or(0);
    let first_line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
    let path = first_line.split_whitespace().nth(1).unwrap_or("");
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let params = parse_query(query);

    let (status_line, body, result) = if let Some(err) = params.get("error") {
        let e = if err == "access_denied" { McpError::AccessDenied } else { McpError::Http(format!("Sign-in failed: {err}")) };
        ("400 Bad Request", "Sign-in was not completed. You can close this view.", Err(e))
    } else if params.get("state").map(String::as_str) != Some(pending.state.as_str()) {
        ("400 Bad Request", "Sign-in state mismatch. Please try again.", Err(McpError::Protocol("State mismatch".into())))
    } else if let Some(code) = params.get("code") {
        ("200 OK", "Connected. Returning to CollabCore…", Ok(code.clone()))
    } else {
        ("400 Bad Request", "Missing authorization code.", Err(McpError::Protocol("Missing code".into())))
    };

    let html = format!(
        "<!doctype html><html><body style='margin:0;padding:32px;background:#15171c;color:#eceae4;font-family:-apple-system,sans-serif'><p>{body}</p></body></html>"
    );
    let reply = format!("HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();

    let code = result?;
    let mut res = if let Some((proxy_url, proxy_source)) = &pending.token_proxy {
        let payload = json!({
            "source": proxy_source,
            "grant_type": "authorization_code",
            "client_id": pending.client_id,
            "code": code,
            "redirect_uri": pending.redirect,
            "code_verifier": pending.verifier,
        });
        http()
            .post(proxy_url)
            .header("Accept", "application/json")
            .send_json(&payload)
            .map_err(|e| McpError::Http(format!("Token exchange failed: {e}")))?
    } else {
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", pending.redirect.as_str()),
            ("client_id", pending.client_id.as_str()),
            ("code_verifier", pending.verifier.as_str()),
        ];
        if let Some(res_uri) = pending.resource.as_deref() {
            form.push(("resource", res_uri));
        }
        http()
            .post(&pending.token_endpoint)
            .header("Accept", "application/json")
            .send_form(form)
            .map_err(|e| McpError::Http(format!("Token exchange failed: {e}")))?
    };
    let code_status = res.status().as_u16();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    if code_status != 200 {
        let err_code = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from));
        let msg = match err_code {
            Some(c) if !c.is_empty() => format!("Token exchange failed ({c})"),
            _ => format!("Token exchange failed (HTTP {code_status})"),
        };
        return Err(McpError::Http(msg));
    }
    let tokens: Value = serde_json::from_str(&text).map_err(|_| McpError::Protocol("Invalid token response".into()))?;
    if tokens.get("ok").and_then(Value::as_bool) == Some(false) {
        let err_code = tokens.get("error").and_then(Value::as_str).unwrap_or("unknown");
        return Err(McpError::Http(format!("Token exchange failed ({err_code})")));
    }
    if tokens.get("access_token").and_then(Value::as_str).unwrap_or("").is_empty() {
        if let Some(err_code) = tokens.get("error").and_then(Value::as_str) {
            return Err(McpError::Http(format!("Token exchange failed ({err_code})")));
        }
        return Err(McpError::Protocol("Token response missing access_token".into()));
    }
    saved.endpoint = Some(endpoint.to_string());
    saved.resource = pending.resource;
    saved.token_endpoint = Some(pending.token_endpoint);
    saved.token_proxy_url = pending.token_proxy.as_ref().map(|(u, _)| u.clone());
    saved.token_proxy_source = pending.token_proxy.as_ref().map(|(_, s)| s.clone());
    saved.tokens = Some(tokens);
    Ok(())
}

/// Attempts a one-shot OAuth refresh_token exchange if credentials are available.
pub fn refresh_oauth(saved: &mut SourceAuthState) -> Result<bool, McpError> {
    let Some(refresh) = saved.refresh_token().map(String::from) else {
        return Ok(false);
    };
    let Some(client_id) = saved.client.as_ref().and_then(|c| c.get("client_id")).and_then(Value::as_str).map(String::from) else {
        return Ok(false);
    };
    let mut res = if let (Some(proxy_url), Some(proxy_source)) = (saved.token_proxy_url.as_deref(), saved.token_proxy_source.as_deref()) {
        let payload = json!({
            "source": proxy_source,
            "grant_type": "refresh_token",
            "client_id": client_id,
            "refresh_token": refresh,
        });
        http()
            .post(proxy_url)
            .header("Accept", "application/json")
            .send_json(&payload)
            .map_err(|e| McpError::Http(format!("Token refresh failed: {e}")))?
    } else {
        let Some(token_endpoint) = saved.token_endpoint.clone() else {
            return Ok(false);
        };
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("client_id", client_id.as_str()),
        ];
        let resource = saved.resource.clone();
        if let Some(res) = resource.as_deref() {
            form.push(("resource", res));
        }
        http()
            .post(&token_endpoint)
            .header("Accept", "application/json")
            .send_form(form)
            .map_err(|e| McpError::Http(format!("Token refresh failed: {e}")))?
    };
    if res.status().as_u16() != 200 {
        return Ok(false);
    }
    let mut tokens: Value = res.body_mut().read_json().map_err(|_| McpError::Protocol("Invalid refresh response".into()))?;
    if tokens.get("ok").and_then(Value::as_bool) == Some(false) {
        return Ok(false);
    }
    if tokens.get("access_token").and_then(Value::as_str).unwrap_or("").is_empty() {
        return Ok(false);
    }
    if tokens.get("refresh_token").is_none() {
        tokens["refresh_token"] = Value::String(refresh);
    }
    saved.tokens = Some(tokens);
    Ok(true)
}

/// Stateful or stateless Streamable HTTP MCP client session.
pub struct McpSession {
    endpoint: String,
    pub auth: SourceAuthState,
    pub auth_updated: bool,
    session_id: Option<String>,
    initialized: bool,
    tool_names: Vec<String>,
    next_id: u64,
    agent: ureq::Agent,
}

impl McpSession {
    pub fn new(endpoint: impl Into<String>, auth: SourceAuthState) -> Self {
        Self {
            endpoint: endpoint.into(),
            auth,
            auth_updated: false,
            session_id: None,
            initialized: false,
            tool_names: Vec::new(),
            next_id: 1,
            agent: http(),
        }
    }

    #[allow(dead_code)]
    pub fn tool_names(&self) -> &[String] {
        &self.tool_names
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.tool_names.iter().any(|t| t == name)
    }

    fn post(&self, body: &Value) -> Result<(u16, Option<String>, Value), McpError> {
        let token = self.auth.access_token().ok_or(McpError::NeedsAuth)?;
        let mut req = self
            .agent
            .post(&self.endpoint)
            .header("Authorization", &format!("Bearer {token}"))
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL_VERSION);
        if let Some(sid) = &self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        let mut res = req.send_json(body).map_err(|e| McpError::Http(format!("Request failed: {e}")))?;
        let status = res.status().as_u16();
        let sid = res.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
        let ctype = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
        let raw = if status >= 200 && status < 300 {
            read_body_bounded(res.body_mut())?
        } else {
            res.body_mut().with_config().limit(64 * 1024).read_to_string().unwrap_or_default()
        };
        let parsed = if ctype.starts_with("text/event-stream") {
            let want_id = body.get("id");
            raw.lines()
                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
                .filter(|d| !d.is_empty())
                .filter_map(|d| serde_json::from_str::<Value>(d).ok())
                .find(|m| want_id.is_none() || m.get("id") == want_id)
                .unwrap_or(Value::Null)
        } else if raw.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&raw).unwrap_or(Value::Null)
        };
        Ok((status, sid, parsed))
    }

    pub fn connect(&mut self) -> Result<(), McpError> {
        self.session_id = None;
        self.initialized = false;
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "CollabCore", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        let (mut status, mut sid, mut msg) = self.post(&init_body)?;
        if status == 401 && refresh_oauth(&mut self.auth)? {
            self.auth_updated = true;
            let retry = self.post(&init_body)?;
            status = retry.0;
            sid = retry.1;
            msg = retry.2;
        }
        if status == 401 || status == 403 {
            return Err(McpError::NeedsAuth);
        }
        if status != 200 || msg.get("result").is_none() {
            let detail = msg.pointer("/error/message").and_then(Value::as_str).unwrap_or("Handshake failed");
            return Err(McpError::Protocol(format!("{detail} (HTTP {status})")));
        }
        self.session_id = sid;
        let _ = self.post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        self.initialized = true;

        // Best-effort tools/list so adapters can discover exact tool aliases.
        let list_id = self.next_id;
        self.next_id += 1;
        if let Ok((200, _, list_msg)) = self.post(&json!({ "jsonrpc": "2.0", "id": list_id, "method": "tools/list", "params": {} })) {
            if let Some(tools) = list_msg.pointer("/result/tools").and_then(Value::as_array) {
                self.tool_names = tools
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str).map(String::from))
                    .collect();
            }
        }
        Ok(())
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value, McpError> {
        if !self.initialized {
            self.connect()?;
        }
        for attempt in 0..2 {
            let id = self.next_id;
            self.next_id += 1;
            let body = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            });
            let (status, _, msg) = self.post(&body)?;
            if status == 401 {
                if attempt == 0 && refresh_oauth(&mut self.auth)? {
                    self.auth_updated = true;
                    self.connect()?;
                    continue;
                }
                return Err(McpError::NeedsAuth);
            }
            if status == 403 {
                return Err(McpError::NeedsAuth);
            }
            if (status == 400 || status == 404) && attempt == 0 {
                self.connect()?;
                continue;
            }
            if status != 200 {
                return Err(McpError::Http(format!("Tool call failed (HTTP {status})")));
            }
            if let Some(err) = msg.get("error") {
                let text = err.get("message").and_then(Value::as_str).unwrap_or("Tool call error");
                return Err(McpError::Protocol(text.to_string()));
            }
            let result = msg.get("result").cloned().unwrap_or(Value::Null);
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                let text = extract_text(&result);
                return Err(McpError::Protocol(if text.is_empty() { "Tool returned an error".into() } else { text }));
            }
            if let Some(sc) = result.get("structuredContent").filter(|v| !v.is_null()) {
                return Ok(sc.clone());
            }
            // An inline image (such as a screenshot tool's answer) comes back with its text.
            if let Some(img) = result.get("content").and_then(Value::as_array).and_then(|a| a.iter().find(|c| c["type"] == "image")) {
                return Ok(json!({ "image": { "data": img["data"], "mimeType": img["mimeType"] }, "text": extract_text(&result) }));
            }
            let text = extract_text(&result);
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                return Ok(v);
            }
            return Ok(Value::String(text));
        }
        Err(McpError::Protocol("Tool call retry exhausted".into()))
    }
}

fn extract_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(q: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(urldecode(k), urldecode(v));
    }
    map
}
