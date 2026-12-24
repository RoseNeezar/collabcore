// T3 Code over MCP (Streamable HTTP, JSON-RPC), its OAuth sign-in, and the bridge that turns threads into card facts.
use crate::board::{
    Board, ContextSource, ContextVia, Latest, MAX_PRS, MAX_TITLE, PrState, PullRequest, Run, T3Ref, ThreadCard,
    ThreadFacts, default_title_for_url, is_https_url, url_host,
};
use crate::context_adapter::{
    MAX_STORED_TEXT_CHARS, NormalizedContext, adapter_for, cap_text, cap_title, now_iso as context_now_iso,
    sanitize_doc_kind,
};
use crate::store::{self, AuthState};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
#[cfg(feature = "automation")]
use std::{io::{ErrorKind, Write}, net::TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const AUTH_FILE: &str = "auth.json";
#[cfg(feature = "automation")]
pub const SIGN_IN_CANCELLED: &str = "sign-in cancelled";
#[cfg(feature = "automation")]
const SCOPE: &str = "orchestration:read orchestration:operate";
const HEARTBEAT_MS: i64 = 30_000;

/// Certificates are checked by macOS, so a proxy or VPN root in the keychain is trusted.
pub fn system_tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build()
}

pub fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(system_tls())
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

#[derive(Clone, Debug, PartialEq)]
pub enum T3Status {
    Connected,
    NeedsAuth,
    Offline(String),
}

#[derive(Debug)]
pub enum T3Error {
    NeedsAuth,
    Failed(String),
}

impl std::fmt::Display for T3Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            T3Error::NeedsAuth => write!(f, "T3 Code needs you to connect again"),
            T3Error::Failed(e) => write!(f, "{e}"),
        }
    }
}

pub struct T3 {
    /// Changes when the engine has to move to another port.
    origin: Mutex<String>,
    data_dir: PathBuf,
    /// The engine this app starts itself: a missing, ending or refused token is renewed without asking.
    cli: Option<crate::engine::Cli>,
    agent: ureq::Agent,
    session: Mutex<Option<String>>,
}

impl T3 {
    pub fn new(origin: String, data_dir: PathBuf, cli: Option<crate::engine::Cli>) -> T3 {
        T3 { origin: Mutex::new(origin), data_dir, cli, agent: http(), session: Mutex::new(None) }
    }

    pub fn origin(&self) -> String {
        self.origin.lock().unwrap().clone()
    }

    pub fn set_origin(&self, origin: &str) {
        *self.session.lock().unwrap() = None;
        *self.origin.lock().unwrap() = origin.to_string();
    }

    pub fn connected(&self) -> bool {
        self.session.lock().unwrap().is_some()
    }

    /// True once this data dir has started or completed OAuth with T3 Code (so prewarming WebKit won't touch an app
    /// that has never connected).
    #[cfg(feature = "automation")]
    pub fn has_connected_before(&self) -> bool {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.client.is_some() || auth.tokens.is_some()
    }

    #[cfg(feature = "automation")]
    pub fn has_token(&self) -> bool {
        self.token().is_some()
    }

    /// False when T3 Code granted Read only: launching and messaging threads need orchestration:operate.
    pub fn can_launch(&self) -> bool {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.tokens.as_ref().and_then(|t| t.get("scope")?.as_str().map(|s| s.split(' ').any(|s| s == "orchestration:operate"))).unwrap_or(true)
    }

    /// True when something answers at T3 Code's address.
    #[cfg(feature = "automation")]
    pub fn reachable(&self) -> bool {
        self.agent.get(&format!("{}/.well-known/oauth-authorization-server", self.origin())).call().is_ok()
    }

    /// Subscribes to T3 Code's MCP SSE event streams using the existing OAuth Bearer token so thread status changes
    /// (settled, needs input, input resolved) wake the bridge immediately instead of waiting for the 3 s poll.
    pub fn watch_events(self: &Arc<Self>, wake: futures::channel::mpsc::UnboundedSender<()>, stop: Arc<AtomicBool>) {
        for &event in &["thread.run_settled", "thread.needs_input", "thread.input_resolved"] {
            let (t3, wake, stop) = (self.clone(), wake.clone(), stop.clone());
            std::thread::spawn(move || {
                let agent: ureq::Agent = ureq::Agent::config_builder()
                    .tls_config(system_tls())
                    .http_status_as_error(false)
                    .timeout_connect(Some(Duration::from_secs(5)))
                    .timeout_recv_response(Some(Duration::from_secs(10)))
                    .timeout_recv_body(None)
                    .build()
                    .into();
                while !stop.load(Ordering::Relaxed) {
                    let Some(token) = t3.token() else {
                        sleep_stop(&stop, 1000);
                        continue;
                    };
                    let body = json!({
                        "jsonrpc": "2.0", "id": 1, "method": "events/stream",
                        "params": {
                            "name": event,
                            "cursor": Value::Null,
                            "heartbeatMs": 30000,
                            "arguments": { "includeSubagentChildren": false },
                            "_meta": {
                                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                "io.modelcontextprotocol/clientCapabilities": { "extensions": { "io.modelcontextprotocol/events": {} } },
                                "io.modelcontextprotocol/clientInfo": { "name": "collabcore", "version": env!("CARGO_PKG_VERSION") }
                            }
                        }
                    });
                    let res = agent
                        .post(&format!("{}/mcp", t3.origin()))
                        .header("Authorization", &format!("Bearer {token}"))
                        .header("Accept", "application/json, text/event-stream")
                        .header("MCP-Protocol-Version", "2026-07-28")
                        .header("Mcp-Method", "events/stream")
                        .header("Mcp-Name", event)
                        .send_json(&body);
                    if let Ok(mut res) = res
                        && res.status().as_u16() == 200
                    {
                        let mut reader = BufReader::new(res.body_mut().as_reader());
                        let mut line = String::new();
                        while !stop.load(Ordering::Relaxed) {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    if let Some(data) = line.strip_prefix("data:")
                                        && data.contains("notifications/events/event")
                                        && wake.unbounded_send(()).is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    sleep_stop(&stop, 2000);
                }
            });
        }
    }

    fn token(&self) -> Option<String> {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.tokens?.get("access_token")?.as_str().map(String::from)
    }

    /// One JSON-RPC POST to /mcp. Returns the HTTP status, the session header, and the matching JSON-RPC message.
    fn post(&self, token: &str, session: Option<&str>, body: &Value) -> Result<(u16, Option<String>, Option<Value>), String> {
        let mut req = self
            .agent
            .post(&format!("{}/mcp", self.origin()))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-06-18");
        if let Some(s) = session {
            req = req.header("Mcp-Session-Id", s);
        }
        let mut res = req.send_json(body).map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let sid = res.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
        let sse = res.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("text/event-stream"));
        let text = res.body_mut().read_to_string().unwrap_or_default();
        let id = body.get("id");
        let msg = if sse {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
                .find(|m| id.is_some() && m.get("id") == id)
        } else {
            serde_json::from_str(&text).ok()
        };
        Ok((status, sid, msg))
    }

    pub fn connect(&self) -> T3Status {
        let mut session = self.session.lock().unwrap();
        *session = None;
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "collabcore", "version": env!("CARGO_PKG_VERSION")}}});
        let mut token = self.token().filter(|_| self.cli.is_none() || !self.token_ends_soon());
        let mut renewed = false;
        loop {
            let Some(t) = token.take() else {
                let (Some(cli), false) = (&self.cli, renewed) else { return T3Status::NeedsAuth };
                renewed = true;
                match self.sign_in(cli) {
                    Ok(t) => token = Some(t),
                    Err(e) => return T3Status::Offline(e),
                }
                continue;
            };
            return match self.post(&t, None, &init) {
                Ok((401 | 403, _, _)) => continue,
                Ok((200, Some(sid), Some(msg))) if msg.get("result").is_some() => {
                    let _ = self.post(&t, Some(&sid), &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
                    *session = Some(sid);
                    T3Status::Connected
                }
                Ok((status, _, _)) => T3Status::Offline(format!("T3 Code answered {status}")),
                Err(e) => T3Status::Offline(e),
            };
        }
    }

    /// True in the last days of the token's life (the engine gives 30 days and no refresh token).
    fn token_ends_soon(&self) -> bool {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        let ends = auth.tokens.as_ref().and_then(|t| t.get("ends_at")?.as_i64());
        ends.is_none_or(|e| e - chrono::Utc::now().timestamp() < 3 * 24 * 3600)
    }

    /// Signs in to our own engine without a page or a click: its command makes a pairing code, and the code approves
    /// this app's OAuth request. Errors name the step, never a code or token.
    fn sign_in(&self, cli: &crate::engine::Cli) -> Result<String, String> {
        let origin = self.origin();
        let post = |step: &str, path: &str, body: Value| -> Result<Value, String> {
            let mut res = self.agent.post(&format!("{origin}/oauth/mcp/{path}")).send_json(body).map_err(|e| format!("{step}: {e}"))?;
            if !res.status().is_success() {
                return Err(format!("{step}: answered {}", res.status().as_u16()));
            }
            res.body_mut().read_json().map_err(|_| format!("{step}: no answer"))
        };
        let redirect = "http://127.0.0.1/callback";
        let resource = format!("{origin}/mcp");
        let client = post("register", "register", json!({"client_name": "CollabCore", "redirect_uris": [redirect], "token_endpoint_auth_method": "none"}))?;
        let client_id = client["client_id"].as_str().ok_or("register: no client id")?;
        let (verifier, challenge) = pkce();
        let (code, _) = cli.pairing(&origin).ok_or("pairing: the engine gave no code")?;
        let decided = post("approve", "decision", json!({
            "authorization": {"response_type": "code", "client_id": client_id, "redirect_uri": redirect, "code_challenge": challenge,
                              "code_challenge_method": "S256", "state": "collabcore", "resource": resource},
            "decision": {"_tag": "pairing-code", "access": "full-access", "code": code}}))?;
        let code = decided["redirectTo"]
            .as_str()
            .and_then(|u| u.split_once('?')?.1.split('&').find_map(|p| p.strip_prefix("code=")))
            .map(crate::room::decode)
            .ok_or("approve: no code")?;
        let mut res = self
            .agent
            .post(&format!("{origin}/oauth/mcp/token"))
            .send_form([("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", redirect), ("client_id", client_id),
                ("code_verifier", verifier.as_str()), ("resource", resource.as_str())])
            .map_err(|e| format!("token: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("token: answered {}", res.status().as_u16()));
        }
        let mut tokens: Value = res.body_mut().read_json().map_err(|_| "token: no answer")?;
        let token = tokens["access_token"].as_str().ok_or("token: none given")?.to_string();
        tokens["ends_at"] = json!(chrono::Utc::now().timestamp() + tokens["expires_in"].as_i64().unwrap_or(0));
        store::write(&self.data_dir, AUTH_FILE, &AuthState { client: None, tokens: Some(tokens) }).map_err(|e| e.to_string())?;
        Ok(token)
    }

    /// Calls a T3 MCP tool and returns its structured result (or parsed text), like T3.call in t3.ts.
    pub fn call(&self, name: &str, args: Value) -> Result<Value, T3Error> {
        for attempt in 0..2 {
            let sid = self.session.lock().unwrap().clone();
            let sid = match sid {
                Some(s) => s,
                None => match self.connect() {
                    T3Status::Connected => self.session.lock().unwrap().clone().unwrap_or_default(),
                    T3Status::NeedsAuth => return Err(T3Error::NeedsAuth),
                    T3Status::Offline(e) => return Err(T3Error::Failed(e)),
                },
            };
            let token = self.token().ok_or(T3Error::NeedsAuth)?;
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
            let (status, _, msg) = self.post(&token, Some(&sid), &body).map_err(|e| {
                *self.session.lock().unwrap() = None;
                T3Error::Failed(e)
            })?;
            match status {
                // Our own engine: connecting again renews the token.
                401 if attempt == 0 && self.cli.is_some() => {
                    *self.session.lock().unwrap() = None;
                    continue;
                }
                401 | 403 => {
                    *self.session.lock().unwrap() = None;
                    return Err(T3Error::NeedsAuth);
                }
                // Session gone (T3 restarted): reconnect once and repeat the call.
                404 | 400 if attempt == 0 => {
                    *self.session.lock().unwrap() = None;
                    continue;
                }
                _ => {}
            }
            let msg = msg.ok_or_else(|| T3Error::Failed(format!("{name}: T3 Code answered {status}")))?;
            if let Some(err) = msg.get("error") {
                return Err(T3Error::Failed(format!("{name}: {}", err.get("message").and_then(Value::as_str).unwrap_or("error"))));
            }
            let result = msg.get("result").cloned().unwrap_or(Value::Null);
            let text = result
                .get("content")
                .and_then(Value::as_array)
                .map(|c| c.iter().filter(|c| c["type"] == "text").filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"));
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                return Err(T3Error::Failed(format!("{name}: {}", text.unwrap_or("tool error".into()))));
            }
            if let Some(s) = result.get("structuredContent").filter(|s| !s.is_null()) {
                return Ok(s.clone());
            }
            let text = text.unwrap_or_default();
            return Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)));
        }
        Err(T3Error::Failed(format!("{name}: T3 Code session expired")))
    }

    /// Starts OAuth (PKCE, public client, loopback redirect): returns T3 Code's approval page URL.
    #[cfg(feature = "automation")]
    pub fn begin_sign_in(&self) -> Result<(String, SignIn), String> {
        let agent = &self.agent;
        let meta: Value = agent
            .get(&format!("{}/.well-known/oauth-authorization-server", self.origin()))
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        let endpoint = |k: &str| meta.get(k).and_then(Value::as_str).map(String::from).ok_or(format!("T3 Code has no {k}"));
        let mut auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        // Listen on the port the saved client was registered with, so signing in again doesn't register another client.
        let saved_port = auth.client.as_ref().and_then(|c| c["redirect_uris"][0].as_str()).and_then(|u| u.strip_prefix("http://127.0.0.1:")?.strip_suffix("/callback")?.parse::<u16>().ok());
        let listener = match saved_port.and_then(|p| TcpListener::bind(("127.0.0.1", p)).ok()) {
            Some(l) => l,
            None => TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?,
        };
        let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(|e| e.to_string())?.port());
        let registered = auth.client.as_ref().filter(|c| c["redirect_uris"].as_array().is_some_and(|u| u.iter().any(|u| u == &Value::String(redirect.clone()))));
        let client = match registered {
            Some(c) => c.clone(),
            None => {
                let mut res = agent
                    .post(&endpoint("registration_endpoint")?)
                    .send_json(json!({
                        "client_name": "CollabCore", "redirect_uris": [redirect], "grant_types": ["authorization_code", "refresh_token"],
                        "response_types": ["code"], "token_endpoint_auth_method": "none", "scope": SCOPE}))
                    .map_err(|e| e.to_string())?;
                if !res.status().is_success() {
                    return Err(format!("T3 Code refused to register CollabCore ({})", res.status().as_u16()));
                }
                res.body_mut().read_json::<Value>().map_err(|e| e.to_string())?
            }
        };
        let client_id = client["client_id"].as_str().ok_or("T3 Code gave no client id")?.to_string();
        let (verifier, challenge) = pkce();
        let state = uuid::Uuid::new_v4().to_string();
        let resource = format!("{}/mcp", self.origin());
        auth.client = Some(client);
        store::write(&self.data_dir, AUTH_FILE, &auth).map_err(|e| e.to_string())?;
        let q = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| format!("{k}={}", crate::room::encode(v))).collect::<Vec<_>>().join("&");
        let url = format!(
            "{}?{}",
            endpoint("authorization_endpoint")?,
            q(&[("response_type", "code"), ("client_id", &client_id), ("code_challenge", &challenge), ("code_challenge_method", "S256"),
                ("redirect_uri", &redirect), ("state", &state), ("scope", SCOPE), ("resource", &resource)])
        );
        Ok((url, SignIn { listener, redirect, state, verifier, client_id, token_endpoint: endpoint("token_endpoint")?, resource }))
    }

    /// Waits for T3 Code's approval to come back to the loopback redirect (or for `cancel`), then trades the code for a token.
    #[cfg(feature = "automation")]
    pub fn finish_sign_in(&self, s: SignIn, cancel: &AtomicBool) -> Result<(), String> {
        s.listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let code = loop {
            let mut conn = match s.listener.accept() {
                Ok((conn, _)) => conn,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(SIGN_IN_CANCELLED.into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            conn.set_nonblocking(false).map_err(|e| e.to_string())?;
            conn.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).map_err(|e| e.to_string())?;
            let target = line.split_whitespace().nth(1).unwrap_or("");
            let Some(query) = target.strip_prefix("/callback?") else {
                let _ = conn.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            };
            let params: HashMap<String, String> = query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_string(), crate::room::decode(&v.replace('+', " "))))
                .collect();
            let ok = params.get("state") == Some(&s.state) && params.contains_key("code");
            let page = if ok { "CollabCore is connected to T3 Code." } else { "Sign-in didn't match. Start the connection again from CollabCore." };
            let body = format!("<!doctype html><meta charset=utf-8><title>CollabCore</title><body style=\"font:15px -apple-system;padding:40px\">{page}</body>");
            let _ = conn.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            if !ok {
                return Err(params.get("error").cloned().unwrap_or("Sign-in state didn't match; start the connection again".into()));
            }
            break params["code"].clone();
        };
        let mut res = self
            .agent
            .post(&s.token_endpoint)
            .send_form([
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", s.redirect.as_str()),
                ("client_id", s.client_id.as_str()),
                ("code_verifier", s.verifier.as_str()),
                ("resource", s.resource.as_str()),
            ])
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("T3 Code refused the sign-in ({})", res.status().as_u16()));
        }
        let tokens: Value = res.body_mut().read_json().map_err(|e| e.to_string())?;
        let mut auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.tokens = Some(tokens);
        store::write(&self.data_dir, AUTH_FILE, &auth).map_err(|e| e.to_string())
    }
}

/// A PKCE verifier and its S256 challenge.
fn pkce() -> (String, String) {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let random: Vec<u8> = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()].iter().flat_map(|u| u.into_bytes()).collect();
    let verifier = b64.encode(random);
    let challenge = b64.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

#[cfg(feature = "automation")]
pub struct SignIn {
    listener: TcpListener,
    redirect: String,
    state: String,
    verifier: String,
    client_id: String,
    token_endpoint: String,
    resource: String,
}

#[cfg(feature = "automation")]
impl SignIn {
    /// The loopback address T3 Code sends the approval to.
    pub fn redirect(&self) -> &str {
        &self.redirect
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    thread_id: String,
    #[serde(default)]
    project_id: Option<String>,
    title: String,
    link: Option<String>,
    status: String,
    updated_at: String,
    pull_request_count: Option<u64>,
    open_pull_request_count: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct MyThread {
    pub thread_id: String,
    pub environment_id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub updated_at: String,
    /// T3 Code's raw status ("idle", "running", "waiting", ...).
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub struct Model {
    pub instance_id: String,
    pub model: String,
    pub label: String,
    /// The catalog's effort-like option for this model ("effort", "variant", "thought_level", ...), and its values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
}

/// A saved model still matches the catalog's when only its effort list changed.
impl PartialEq for Model {
    fn eq(&self, other: &Self) -> bool {
        self.instance_id == other.instance_id && self.model == other.model && self.label == other.label
    }
}

impl Model {
    /// `modelSelection.options` for one effort level, when this model offers that level.
    pub fn effort_option(&self, level: &str) -> Option<Value> {
        let id = self.effort_id.as_deref()?;
        self.efforts.iter().any(|e| e == level).then(|| json!({ id: level }))
    }

    /// The highest effort the model offers: a small model reads badly at low effort, so its rung runs at its top.
    fn top_effort_option(&self) -> Option<Value> {
        ["max", "xhigh", "high"].iter().find_map(|l| self.effort_option(l))
    }

    /// The model's own name without the provider, e.g. "Haiku 5.5" from "Claude Haiku 5.5 · Claude".
    pub fn short_label(&self) -> String {
        let name = self.label.split(" · ").next().unwrap_or(&self.label);
        name.strip_prefix("Claude ").unwrap_or(name).to_string()
    }
}

/// Runs a T3 Code command's `auth pairing create`: its short-lived code, and the link that signs a web page in. None
/// when it is missing, fails, takes over 30 s or answers in a shape that is not understood. Never logs either.
pub fn create_pairing(mut command: std::process::Command, origin: &str) -> Option<(String, String)> {
    let mut child = command
        .args(["auth", "pairing", "create", "--label", "CollabCore", "--ttl", "5m", "--base-url", origin, "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut out);
        let _ = tx.send(out);
    });
    let Ok(out) = rx.recv_timeout(Duration::from_secs(30)) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !child.wait().ok()?.success() {
        return None;
    }
    let issued: Value = serde_json::from_str(&out[out.find('{')?..]).ok()?;
    Some((issued["credential"].as_str()?.to_string(), issued["pairUrl"].as_str()?.to_string()))
}

/// `https://app.t3.codes/threads/<environmentId>/<threadId>` -> environmentId.
pub fn environment_of(link: Option<&str>) -> Option<String> {
    let after_scheme = link?.split_once("://")?.1;
    let path = after_scheme.split_once('/')?.1;
    let mut parts = path.split(['?', '#']).next()?.split('/');
    match (parts.next(), parts.next()) {
        (Some("threads"), Some(env)) if !env.is_empty() => Some(crate::room::decode(env)),
        _ => None,
    }
}

pub fn run_of(status: &str) -> Run {
    match status {
        "running" | "starting" | "preparing" | "queued" => Run::Running,
        "waiting" => Run::Waiting,
        _ => Run::Idle,
    }
}

/// First line of the agent's last message, without markdown decoration.
fn latest_of(items: &[Value]) -> Option<Latest> {
    let last = items
        .iter()
        .filter(|i| i["type"] == "assistant_message" && i["text"].as_str().is_some_and(|t| !t.trim().is_empty()))
        .last()?;
    let line = last["text"].as_str()?.trim().lines().find(|l| !l.trim().is_empty())?;
    let stripped: String = line.chars().filter(|c| !"*_`#>".contains(*c)).collect();
    let text: String = stripped.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
    Some(Latest { text, at: last["updatedAt"].as_str().unwrap_or_default().to_string() })
}

struct Read {
    key: String,
    latest: Option<Latest>,
    pending: u64,
    prs: Vec<PullRequest>,
    /// PR url -> its base branch, when T3 Code knows it.
    bases: HashMap<String, String>,
    /// From the thread detail: the thread's own branch and worktree, when it has them.
    branch: Option<String>,
    worktree: Option<String>,
}

/// The last local git read for a card: when, in which folder, and the run state and branch it saw.
struct FilesRead {
    at: Instant,
    dir: PathBuf,
    run: String,
    branch: String,
    files: Vec<String>,
}

/// The files of one open PR, and when they were read (and against which thread read).
struct PrFilesRead {
    at: Instant,
    key: String,
    files: Vec<String>,
}

/// Git runs at most this often per card, and only when the run state or branch changed, or `FILES_STALE` passed.
const FILES_MIN: Duration = Duration::from_secs(30);
const FILES_STALE: Duration = Duration::from_secs(120);

/// Reads this member's T3 Code threads and keeps the facts on the cards they own up to date (bridge.ts).
#[derive(Default)]
pub struct Bridge {
    listed: HashMap<String, Listed>,
    reads: HashMap<String, Read>,
    /// Project id -> workspaceRoot, and when it was listed.
    roots: HashMap<String, String>,
    roots_at: Option<Instant>,
    /// Card id -> its last local git read.
    files: HashMap<String, FilesRead>,
    /// PR url -> its last file read.
    pr_files: HashMap<String, PrFilesRead>,
    /// PR url -> what a finished background read found (None: it failed). The next poll takes them.
    pr_done: Arc<Mutex<HashMap<String, Option<Vec<String>>>>>,
    /// PR urls with a background read in flight: at most one per PR.
    pr_reading: std::collections::HashSet<String>,
    /// Thread id -> "archived" or "deleted", for attached threads that left T3 Code's list.
    pub gone: HashMap<String, &'static str>,
    /// How long the last full thread list took, in milliseconds.
    pub list_ms: u128,
}

impl Bridge {
    pub fn list(&mut self, t3: &T3) -> Result<Vec<MyThread>, T3Error> {
        let started = Instant::now();
        let mut all: Vec<Listed> = Vec::new();
        let mut cursor = Value::from(0);
        while !cursor.is_null() {
            let r = t3.call("t3_thread_list", json!({"allProjects": true, "includeSubagents": false, "limit": 100, "cursor": cursor}))?;
            all.extend(serde_json::from_value::<Vec<Listed>>(r["threads"].clone()).map_err(|e| T3Error::Failed(e.to_string()))?);
            cursor = r.get("nextCursor").cloned().unwrap_or(Value::Null);
        }
        let mut threads: Vec<MyThread> = all
            .iter()
            .filter_map(|t| {
                Some(MyThread {
                    thread_id: t.thread_id.clone(),
                    environment_id: environment_of(t.link.as_deref())?,
                    project_id: t.project_id.clone(),
                    title: t.title.clone(),
                    updated_at: t.updated_at.clone(),
                    status: t.status.clone(),
                })
            })
            .collect();
        threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.list_ms = started.elapsed().as_millis();
        self.listed = all.into_iter().map(|t| (t.thread_id.clone(), t)).collect();
        Ok(threads)
    }

    /// Facts for the cards `me` drives whose facts changed (or whose heartbeat is due).
    /// With `env`, only threads that live in that T3 Code: the others can't be read from here.
    pub fn patches(&mut self, t3: &T3, board: &Board, me: &str, env: Option<&str>) -> Result<Vec<(String, ThreadFacts)>, T3Error> {
        let mut out = Vec::new();
        for card in board.cards.values().filter_map(ThreadCard::from_json) {
            let Some(r) = card.t3.as_ref().filter(|r| card.driver() == me && env.is_none_or(|e| e == r.environment_id)) else { continue };
            // Gone from T3 Code: keep the last facts, and read once whether it was archived or deleted.
            let Some(thread) = self.listed.get(&r.thread_id).cloned() else {
                if !self.gone.contains_key(&r.thread_id) {
                    match t3.call("t3_thread_read", json!({"threadId": r.thread_id, "limit": 1})) {
                        Ok(v) if v["thread"]["archived"] == true => {
                            self.gone.insert(r.thread_id.clone(), "archived");
                        }
                        Ok(v) if v["thread"].is_object() => {}
                        Ok(_) => {
                            self.gone.insert(r.thread_id.clone(), "deleted");
                        }
                        Err(T3Error::NeedsAuth) => return Err(T3Error::NeedsAuth),
                        Err(_) if t3.connected() => {
                            self.gone.insert(r.thread_id.clone(), "deleted");
                        }
                        Err(_) => {}
                    }
                }
                continue;
            };
            self.gone.remove(&r.thread_id);
            let mut facts = self.facts_for(t3, &thread)?;
            let dir = self.dir_for(t3, &card.id, &thread);
            facts.files = dir.as_ref().map(|d| self.files_for(&card.id, &thread, d)).unwrap_or_default();
            if let Some(d) = &dir {
                self.fill_pr_files(&thread.thread_id, d, &mut facts.pull_requests);
            }
            let due = match &card.facts {
                None => true,
                Some(prev) => {
                    let same = ThreadFacts { seen_at: String::new(), ..prev.clone() } == ThreadFacts { seen_at: String::new(), ..facts.clone() };
                    let age = chrono::DateTime::parse_from_rfc3339(&prev.seen_at).map(|t| chrono::Utc::now().timestamp_millis() - t.timestamp_millis());
                    !same || age.map_or(true, |a| a >= HEARTBEAT_MS)
                }
            };
            if due {
                out.push((card.id.clone(), facts));
            }
        }
        Ok(out)
    }

    /// Reads the thread (and its PRs, merged ones included) only when the list shows it changed.
    fn facts_for(&mut self, t3: &T3, thread: &Listed) -> Result<ThreadFacts, T3Error> {
        let test = test_prs(&thread.thread_id);
        let key = format!(
            "{}|{}|{}|{}",
            thread.updated_at,
            thread.pull_request_count.unwrap_or(0),
            thread.open_pull_request_count.unwrap_or(0),
            test.as_ref().map(Value::to_string).unwrap_or_default()
        );
        if self.reads.get(&thread.thread_id).map(|r| &r.key) != Some(&key) {
            let r = t3.call("t3_thread_read", json!({"threadId": thread.thread_id}))?;
            let mut prs = Vec::new();
            let mut bases = HashMap::new();
            let listed = match test {
                Some(v) => Some(json!({ "pullRequests": v })),
                None if thread.pull_request_count.unwrap_or(0) > 0 => Some(t3.call("list_thread_pull_requests", json!({"threadId": thread.thread_id}))?),
                None => None,
            };
            if let Some(p) = listed {
                for x in p["pullRequests"].as_array().into_iter().flatten().take(MAX_PRS) {
                    let Some(url) = x["url"].as_str().filter(|u| is_https_url(u)) else { continue };
                    let state = match x["state"].as_str() {
                        Some("merged") => PrState::Merged,
                        Some("closed") => PrState::Closed,
                        _ => PrState::Open,
                    };
                    let number = x["number"].as_u64().unwrap_or(0);
                    if let Some(b) = x["baseBranch"].as_str().filter(|b| !b.trim().is_empty()) {
                        bases.insert(url.to_string(), b.to_string());
                    }
                    prs.push(PullRequest {
                        number,
                        url: url.into(),
                        title: x["title"].as_str().map(|t| t.chars().take(MAX_TITLE).collect()),
                        state,
                        review: None,
                        files: vec![],
                    });
                }
            }
            let items = r["items"].as_array().cloned().unwrap_or_default();
            let text = |k: &str| r["thread"][k].as_str().filter(|s| !s.trim().is_empty()).map(String::from);
            let read = Read { key, latest: latest_of(&items), pending: r["thread"]["pendingRequestCount"].as_u64().unwrap_or(0), prs, bases, branch: text("branch"), worktree: text("worktreePath") };
            self.reads.insert(thread.thread_id.clone(), read);
        }
        let read = &self.reads[&thread.thread_id];
        Ok(ThreadFacts { run: run_of(&thread.status), pending_requests: read.pending, pull_requests: read.prs.clone(), latest: read.latest.clone(), seen_at: now_iso(), files: vec![] })
    }

    /// The folder git reads for a card: the thread's worktree, else the project's root.
    /// The test build may point a card at a folder instead (`COLLABCORE_TEST_WORKTREES`, a JSON file of card id -> path).
    fn dir_for(&mut self, t3: &T3, card_id: &str, thread: &Listed) -> Option<PathBuf> {
        let worktree = self.reads.get(&thread.thread_id)?.worktree.clone();
        match test_worktree(card_id).or_else(|| worktree.map(PathBuf::from)) {
            Some(d) => Some(d),
            None => {
                let project = thread.project_id.clone()?;
                if !self.roots.contains_key(&project) && self.roots_at.is_none_or(|t| t.elapsed() >= FILES_STALE) {
                    self.roots_at = Some(Instant::now());
                    if let Ok(p) = t3.call("t3_project_list", json!({"limit": 100})) {
                        for x in p["projects"].as_array().into_iter().flatten() {
                            if let (Some(id), Some(root)) = (x["id"].as_str(), x["workspaceRoot"].as_str()) {
                                self.roots.insert(id.into(), root.into());
                            }
                        }
                    }
                }
                self.roots.get(&project).map(PathBuf::from)
            }
        }
    }

    /// Files the card's branch changed, read with local git in `dir`.
    fn files_for(&mut self, card_id: &str, thread: &Listed, dir: &Path) -> Vec<String> {
        let Some(read) = self.reads.get(&thread.thread_id) else { return vec![] };
        let dir = dir.to_path_buf();
        let branch = format!("{}|{}", read.branch.clone().unwrap_or_default(), crate::worktree::head_of(&dir).unwrap_or_default());
        if let Some(prev) = self.files.get(card_id) {
            let age = prev.at.elapsed();
            let changed = prev.run != thread.status || prev.branch != branch || prev.dir != dir;
            if age < FILES_MIN || (!changed && age < FILES_STALE) {
                return prev.files.clone();
            }
        }
        let files = crate::worktree::changed_files(&dir).unwrap_or_default();
        self.files.insert(card_id.into(), FilesRead { at: Instant::now(), dir, run: thread.status.clone(), branch, files: files.clone() });
        files
    }

    /// The changed files of each open PR, read from its repo with git (`worktree::pr_files`) in `dir`.
    /// A PR is read again when the thread read changed (after `FILES_MIN`) or `FILES_STALE` passed; a failed read keeps
    /// the last files. Merged and closed PRs keep the files last read and are not read again.
    /// Each read runs on its own thread (ls-remote and fetch may take up to 30 s); its files show from the next poll on.
    fn fill_pr_files(&mut self, thread_id: &str, dir: &Path, prs: &mut [PullRequest]) {
        let done = self.pr_done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
        for (url, files) in done {
            self.pr_reading.remove(&url);
            if let (Some(files), Some(p)) = (files, self.pr_files.get_mut(&url)) {
                p.files = files;
            }
        }
        let Some(read) = self.reads.get(thread_id) else { return };
        for pr in prs.iter_mut() {
            let prev = self.pr_files.get(&pr.url);
            let due = pr.state == PrState::Open
                && !self.pr_reading.contains(&pr.url)
                && prev.is_none_or(|p| p.at.elapsed() >= FILES_STALE || (p.key != read.key && p.at.elapsed() >= FILES_MIN));
            if due {
                let files = prev.map(|p| p.files.clone()).unwrap_or_default();
                self.pr_files.insert(pr.url.clone(), PrFilesRead { at: Instant::now(), key: read.key.clone(), files });
                self.pr_reading.insert(pr.url.clone());
                let (dir, url, base, done) = (dir.to_path_buf(), pr.url.clone(), read.bases.get(&pr.url).cloned(), self.pr_done.clone());
                std::thread::spawn(move || {
                    let files = crate::worktree::pr_files(&dir, &url, base.as_deref());
                    if let Ok(mut d) = done.lock() {
                        d.insert(url, files);
                    }
                });
            }
            pr.files = self.pr_files.get(&pr.url).map(|p| p.files.clone()).unwrap_or_default();
        }
    }
}

/// Test build only: a thread id -> PR list (T3 Code's list_thread_pull_requests entries) that stands in for the
/// thread's linked PRs (`COLLABCORE_TEST_PRS`, a JSON file). The files are still read from the PR's repo with git.
fn test_prs(thread_id: &str) -> Option<Value> {
    #[cfg(feature = "automation")]
    {
        let file = std::env::var("COLLABCORE_TEST_PRS").ok()?;
        let map: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        map.get(thread_id).filter(|v| v.is_array()).cloned()
    }
    #[cfg(not(feature = "automation"))]
    {
        let _ = thread_id;
        None
    }
}

/// Test build only: a card id -> folder map that stands in for a thread's worktree.
fn test_worktree(card_id: &str) -> Option<PathBuf> {
    #[cfg(feature = "automation")]
    {
        let file = std::env::var("COLLABCORE_TEST_WORKTREES").ok()?;
        let map: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        map[card_id].as_str().map(PathBuf::from)
    }
    #[cfg(not(feature = "automation"))]
    {
        let _ = card_id;
        None
    }
}

pub fn load_projects(t3: &T3) -> Result<(Vec<Project>, Vec<Model>), T3Error> {
    let p = t3.call("t3_project_list", json!({"limit": 100}))?;
    let projects = p["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["archivedAt"].is_null())
        .map(|p| Project { id: p["id"].as_str().unwrap_or_default().into(), name: p["title"].as_str().unwrap_or_default().into() })
        .collect();
    let caps = t3.call("orchestrator_capabilities", json!({}))?;
    let models = caps["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["constraints"].as_array().is_none_or(|c| c.is_empty()))
        .flat_map(|p| {
            let instance = p["providerInstanceId"].as_str().unwrap_or_default().to_string();
            let display = p["displayName"].as_str().unwrap_or_default().to_string();
            p["models"].as_array().cloned().unwrap_or_default().into_iter().map(move |m| {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                let label = format!("{} · {display}", m["label"].as_str().unwrap_or(&id));
                // The first option whose values look like effort levels is the one the ladder turns up.
                let effort = m["options"].as_array().into_iter().flatten().find(|o| {
                    o["values"].as_array().is_some_and(|v| v.iter().any(|x| x.as_str() == Some("high")))
                });
                let effort_id = effort.and_then(|o| o["id"].as_str()).map(String::from);
                let efforts = effort.and_then(|o| o["values"].as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
                Model { instance_id: instance.clone(), model: id, label, effort_id, efforts }
            })
        })
        .collect();
    Ok((projects, models))
}

/// Launches the thread in T3 Code and returns the card patch fields (t3 + facts), like POST /api/cards/:id/launch.
pub fn launch(t3: &T3, card_id: &str, project_id: &str, title: &str, message: &str, model: &Model, options: Option<&Value>) -> Result<(T3Ref, ThreadFacts), T3Error> {
    let mut selection = json!({"instanceId": model.instance_id, "model": model.model});
    if let Some(options) = options {
        selection["options"] = options.clone();
    }
    let r = t3.call(
        "t3_thread_launch",
        json!({"projectId": project_id, "title": title, "message": message,
               "modelSelection": selection, "clientRequestId": format!("collabcore:{card_id}")}),
    )?;
    let thread_id = r["threadId"].as_str().ok_or(T3Error::Failed("T3 Code didn't return a thread".into()))?.to_string();
    let environment_id = match environment_of(r["link"].as_str()) {
        Some(e) => e,
        None => Bridge::default()
            .list(t3)?
            .into_iter()
            .find(|t| t.thread_id == thread_id)
            .map(|t| t.environment_id)
            .ok_or(T3Error::Failed("T3 Code started the thread but didn't say where it lives".into()))?,
    };
    let facts = ThreadFacts { run: run_of(r["status"].as_str().unwrap_or("idle")), pending_requests: 0, pull_requests: vec![], latest: None, seen_at: now_iso(), files: vec![] };
    Ok((T3Ref { environment_id, thread_id, spec_version: None }, facts))
}

/// One MCP server configured on T3 Code for agents (read-only via `t3_mcp_servers_read`).
#[derive(Clone, Debug)]
pub struct T3McpServer {
    pub name: String,
    pub url: Option<String>,
}

/// Read-only best-effort query of MCP servers T3 Code already provides to agents.
/// Returns an empty list if unsupported or denied by scope; never modifies T3 settings.
pub fn load_mcp_servers(t3: &T3) -> Result<Vec<T3McpServer>, T3Error> {
    let val = t3.call("t3_mcp_servers_read", json!({}))?;
    let mut out = Vec::new();
    if let Some(map) = val.get("servers").and_then(Value::as_object) {
        for (name, cfg) in map {
            if cfg.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let url = cfg.get("url").and_then(Value::as_str).map(String::from);
            out.push(T3McpServer { name: name.clone(), url });
        }
    }
    Ok(out)
}

/// Sends a message to an existing T3 Code thread using the `t3_thread_send` MCP tool.
pub fn send_message(t3: &T3, thread_id: &str, message: &str, client_request_id: &str) -> Result<(), T3Error> {
    t3.call(
        "t3_thread_send",
        json!({
            "threadId": thread_id,
            "message": message,
            "mode": "auto",
            "clientRequestId": client_request_id,
        }),
    )?;
    Ok(())
}

/// Which T3 Code agent (provider instance + model + optional project) should perform a context fetch.
#[derive(Clone, Debug, Default)]
pub struct AgentTarget {
    pub provider_instance_id: String,
    pub model: String,
    pub project_id: Option<String>,
    pub display_name: String,
    /// The model's short name for "Read with …" lines; empty when unknown (a card's own thread).
    pub label: String,
    /// `modelSelection.options`, e.g. {"effort": "low"}.
    pub options: Option<Value>,
}

/// Words that mark a provider's small, cheap models.
const SMALL_MODEL_WORDS: [&str; 8] = ["haiku", "mini", "flash", "lite", "nano", "luna", "hydrogen", "small"];

/// The numbers in a model id, e.g. [5, 6] from "claude-opus-5-6[1m]"; release dates are left out.
fn version(m: &Model) -> Vec<u32> {
    let id = m.model.split('[').next().unwrap_or_default();
    id.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).filter(|n| *n < 1000).collect()
}

/// The newest of these models, the first one listed when two are equally new.
pub fn newest<'a>(models: impl Iterator<Item = &'a Model>) -> Option<&'a Model> {
    models.fold(None, |best: Option<&Model>, m| if best.is_some_and(|b| version(b) >= version(m)) { best } else { Some(m) })
}

pub fn is_small(m: &Model) -> bool {
    let name = format!("{} {}", m.model, m.label).to_lowercase();
    SMALL_MODEL_WORDS.iter().any(|w| name.contains(w))
}

/// The model ladder for helper jobs, inside the provider the user picked: a small model at its highest effort,
/// then a medium model at medium effort, then the same at high effort. Steps the catalog can't offer drop out.
pub fn ladder(models: &[Model], from: &AgentTarget) -> Vec<AgentTarget> {
    let same: Vec<&Model> = models.iter().filter(|m| m.instance_id == from.provider_instance_id).collect();
    let rung = |m: &Model, options: Option<Value>| AgentTarget {
        provider_instance_id: m.instance_id.clone(),
        model: m.model.clone(),
        project_id: from.project_id.clone(),
        display_name: from.display_name.clone(),
        label: m.short_label(),
        options,
    };
    let small = newest(same.iter().copied().filter(|m| is_small(m)));
    let medium = newest(same.iter().copied().filter(|m| m.model.contains("sonnet")))
        .or_else(|| same.iter().copied().find(|m| m.model == from.model && !is_small(m)))
        .or_else(|| same.iter().copied().find(|m| !is_small(m)));
    let mut out = Vec::new();
    if let Some(m) = small {
        out.push(rung(m, m.top_effort_option()));
    }
    if let Some(m) = medium {
        out.push(rung(m, m.effort_option("medium")));
        out.push(rung(m, m.effort_option("high")));
    }
    out.dedup_by(|a, b| a.model == b.model && a.options == b.options);
    if out.is_empty() {
        out.push(from.clone());
    }
    out.truncate(3);
    out
}

/// A helper job's result failed in a way a bigger model may fix. Setup problems (no connector proof,
/// approval needed, cancelled) never count: a bigger model won't fix them.
pub fn result_failed(out: &AgentJobOutcome) -> bool {
    match out {
        AgentJobOutcome::Failed(_) => true,
        AgentJobOutcome::Output(v) => v["hardToRead"].as_bool() == Some(true),
        _ => false,
    }
}

/// Runs one helper job up the ladder: the next rung only when `failed` says the result itself failed,
/// at most 3 runs. A T3 Code error (sign-in, network) stops at once. Returns the outcome and the rung that made it.
pub fn run_agent_job_laddered(
    t3: &T3,
    rungs: &[AgentTarget],
    job: &AgentJob,
    cancel: &AtomicBool,
    on_thread: &mut dyn FnMut(&str),
    failed: &dyn Fn(&AgentJobOutcome) -> bool,
) -> Result<(AgentJobOutcome, usize), T3Error> {
    let n = rungs.len().clamp(1, 3);
    let mut i = 0;
    loop {
        // Each rung is its own helper thread: T3 Code would answer a reused request key with the first thread.
        let key = if i == 0 { job.request_key.to_string() } else { format!("{}:r{i}", job.request_key) };
        let step = AgentJob { request_key: &key, ..*job };
        let out = run_agent_job(t3, &rungs[i.min(rungs.len() - 1)], &step, cancel, on_thread)?;
        if i + 1 >= n || !failed(&out) {
            return Ok((out, i));
        }
        i += 1;
    }
}

/// Plain human-friendly name for a T3 Code provider instance (no internal IDs in UI copy).
pub fn agent_display_name(instance_id: &str) -> String {
    let lower = instance_id.trim().to_ascii_lowercase();
    if lower.starts_with("claude") {
        "Claude".into()
    } else if lower.starts_with("codex") || lower.starts_with("openai") || lower.starts_with("chatgpt") {
        "ChatGPT".into()
    } else if lower.starts_with("antigravity") || lower.starts_with("gemini") {
        "Gemini".into()
    } else if lower.starts_with("cursor") {
        "Cursor".into()
    } else if lower.is_empty() {
        "Your agent".into()
    } else {
        let mut chars = instance_id.trim().chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
            None => "Your agent".into(),
        }
    }
}

/// Reads an existing T3 Code thread's agent configuration (`providerInstanceId`, `model`, `projectId`)
/// via `t3_thread_read` so CollabCore can fetch context using the card's exact agent.
pub fn thread_agent_target(t3: &T3, thread_id: &str) -> Result<AgentTarget, T3Error> {
    let r = t3.call("t3_thread_read", json!({ "threadId": thread_id, "limit": 1 }))?;
    let thread = &r["thread"];
    let provider_instance_id = thread["providerInstanceId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| T3Error::Failed("Couldn't tell which agent this thread uses".into()))?
        .to_string();
    let model = thread["model"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| T3Error::Failed("Couldn't tell which model this thread uses".into()))?
        .to_string();
    let project_id = thread["projectId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let display_name = agent_display_name(&provider_instance_id);
    Ok(AgentTarget { provider_instance_id, model, project_id, display_name, ..Default::default() })
}

pub fn archive_thread(t3: &T3, thread_id: &str) {
    let _ = t3.call("t3_thread_organize", json!({ "threadId": thread_id, "action": "archive" }));
}

pub fn interrupt_thread(t3: &T3, thread_id: &str) {
    let _ = t3.call("t3_thread_interrupt", json!({ "threadId": thread_id, "stop": true }));
}

#[derive(Clone, Debug)]
pub enum AgentFetchOutcome {
    Fetched {
        doc: NormalizedContext,
        agent_name: String,
        /// Which model read it, e.g. "Sonnet 5.5 (retry)"; empty when unknown.
        read_by: String,
        #[allow(dead_code)]
        connector_name: Option<String>,
    },
    NoConnector {
        connector_name: String,
        agent_name: String,
    },
    AuthRequired {
        connector_name: String,
        agent_name: String,
    },
    ApprovalNeeded {
        agent_name: String,
    },
    Failed {
        agent_name: String,
        reason: String,
    },
    Cancelled,
}

fn default_connector_name(url: &str, source: ContextSource) -> String {
    match source {
        ContextSource::Notion => "Notion".into(),
        ContextSource::GoogleDrive => "Google Drive".into(),
        ContextSource::Figma => "Figma".into(),
        ContextSource::Slack => "Slack".into(),
        ContextSource::Github => "GitHub".into(),
        ContextSource::Linear => "Linear".into(),
        ContextSource::Link => url_host(url)
            .map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "this site".into()),
    }
}

/// Ensures an ephemeral fetcher thread is always interrupted (if needed) and archived on exit.
struct EphemeralThreadGuard<'a> {
    t3: &'a T3,
    thread_id: String,
    stop_first: bool,
}

impl Drop for EphemeralThreadGuard<'_> {
    fn drop(&mut self) {
        if self.stop_first {
            interrupt_thread(self.t3, &self.thread_id);
        }
        archive_thread(self.t3, &self.thread_id);
    }
}

fn is_meta_or_non_connector_tool(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "toolsearch"
            | "tool_search"
            | "mcp__t3-code__tool_search"
            | "mcp__t3_code__tool_search"
            | "t3_submit_output"
            | "mcp__t3-code__t3_submit_output"
            | "mcp__t3_code__t3_submit_output"
            | "bash"
            | "websearch"
            | "web_search"
            | "search_web"
            | "read"
            | "read_file"
            | "glob"
            | "grep"
    )
}

/// Verifies via T3 Code's `t3_thread_read(view: "activity")` timeline that the agent actually invoked
/// at least one real external/MCP tool (not only ToolSearch / t3_submit_output / shell).
fn activity_called_connector_tool(items: &[Value]) -> bool {
    for item in items {
        if item["type"].as_str() != Some("dynamic_tool") {
            continue;
        }
        if item["status"].as_str() != Some("completed") {
            continue;
        }
        let Some(raw) = item["text"].as_str() else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(raw) else { continue };
        let tool_name = parsed["toolName"].as_str().unwrap_or("");
        if !is_meta_or_non_connector_tool(tool_name) {
            return true;
        }
    }
    false
}

fn extract_json_object_from_text(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.is_object()
    {
        return Some(v);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&trimmed[start..=end]).ok().filter(Value::is_object)
}

fn first_error_text(items: &[Value]) -> Option<String> {
    items
        .iter()
        .rev()
        .find(|i| i["type"].as_str() == Some("error"))
        .and_then(|i| i["text"].as_str().or_else(|| i["title"].as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.lines().next().unwrap_or(s).chars().take(160).collect())
}

/// Fetches a pasted link's real content through the card's T3 Code agent using whatever MCP connectors
/// that agent already has enabled. Runs in a short-lived ephemeral thread (with T3 Code's `outputSchema`
/// + `t3_thread_wait`), verifies an actual connector tool ran via `t3_thread_read(view: "activity")`,
/// and always archives the helper thread via `t3_thread_organize` so the card's own chat stays clean.
/// One structured job for the user's own agent, run in a helper thread that is archived on every exit.
pub struct AgentJob<'a> {
    /// Thread title in T3 Code.
    pub title: &'a str,
    pub prompt: &'a str,
    /// JSON schema of the output; T3 Code checks the agent's `t3_submit_output` against it.
    pub schema: &'a Value,
    pub deadline: Duration,
    /// When true, an output with status "ok" counts only if the agent really called a connector tool.
    pub require_connector: bool,
    pub request_key: &'a str,
    /// PNG images (file name, bytes) sent as real attachments with the prompt, at most 8.
    pub images: &'a [(String, Vec<u8>)],
}

/// Uploads one PNG to T3 Code and returns the attachment entry for a launch or a send.
/// The name's extension picks the type: `.pdf` goes as a file, `.jpg`/`.jpeg`/`.gif` as those images, anything else as PNG.
pub fn upload_image(t3: &T3, name: &str, bytes: &[u8]) -> Result<Value, T3Error> {
    let lower = name.to_lowercase();
    let (kind, mime) = if lower.ends_with(".pdf") {
        ("file", "application/pdf")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        ("image", "image/jpeg")
    } else if lower.ends_with(".gif") {
        ("image", "image/gif")
    } else {
        ("image", "image/png")
    };
    let prep = t3.call(
        "t3_attachment_prepare_upload",
        json!({ "upload": { "type": kind, "name": name, "mimeType": mime, "sizeBytes": bytes.len() } }),
    )?;
    let id = prep["attachmentId"].as_str().ok_or_else(|| T3Error::Failed("T3 Code gave no attachment id".into()))?;
    let url = prep["uploadUrl"]
        .as_str()
        .map(String::from)
        .or_else(|| prep["relativeUrl"].as_str().map(|r| format!("{}{}", t3.origin(), r)))
        .ok_or_else(|| T3Error::Failed("T3 Code gave no upload address".into()))?;
    let res = t3.agent.post(&url).header("Content-Type", mime).send(bytes).map_err(|e| T3Error::Failed(format!("Image upload failed: {e}")))?;
    if !res.status().is_success() {
        return Err(T3Error::Failed(format!("Image upload failed (HTTP {})", res.status().as_u16())));
    }
    Ok(json!({ "type": kind, "id": id, "name": name, "mimeType": mime, "sizeBytes": bytes.len() }))
}

/// Sends images with a message into an existing thread, as real attachments.
pub fn send_images(t3: &T3, thread_id: &str, message: &str, images: &[(String, Vec<u8>)]) -> Result<(), T3Error> {
    let attachments = images.iter().take(8).map(|(n, b)| upload_image(t3, n, b)).collect::<Result<Vec<_>, _>>()?;
    t3.call("t3_thread_send_attachments", json!({ "threadId": thread_id, "message": message, "attachments": attachments }))?;
    Ok(())
}

#[derive(Debug)]
pub enum AgentJobOutcome {
    /// The parsed output object.
    Output(Value),
    /// The output said "ok" but no connector tool ran.
    NoConnectorProof,
    ApprovalNeeded,
    Failed(String),
    Cancelled,
}

/// Starts a helper thread on `target`, waits for its structured output, checks the proof and archives the thread.
/// `on_thread` gets the helper thread id as soon as it exists.
pub fn run_agent_job(
    t3: &T3,
    target: &AgentTarget,
    job: &AgentJob,
    cancel: &AtomicBool,
    on_thread: &mut dyn FnMut(&str),
) -> Result<AgentJobOutcome, T3Error> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(AgentJobOutcome::Cancelled);
    }
    let mut launch_args = json!({
        "title": cap_title(job.title),
        "modelSelection": {
            "instanceId": target.provider_instance_id,
            "model": target.model,
        },
        "message": job.prompt,
        "outputSchema": job.schema,
        "clientRequestId": job.request_key,
    });
    if let Some(options) = &target.options {
        launch_args["modelSelection"]["options"] = options.clone();
    }
    if let Some(pid) = target.project_id.as_deref().filter(|s| !s.is_empty()) {
        launch_args["projectId"] = json!(pid);
        launch_args["workspaceStrategy"] = json!({ "type": "root" });
    } else {
        launch_args["scratch"] = json!(true);
    }
    if !job.images.is_empty() {
        let attachments = job.images.iter().take(8).map(|(n, b)| upload_image(t3, n, b)).collect::<Result<Vec<_>, _>>()?;
        launch_args["attachments"] = json!(attachments);
    }

    let launched = t3.call("t3_thread_launch", launch_args)?;
    let thread_id = launched["threadId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| T3Error::Failed("T3 Code didn't start the helper thread".into()))?
        .to_string();
    on_thread(&thread_id);

    let mut guard = EphemeralThreadGuard { t3, thread_id: thread_id.clone(), stop_first: true };

    let deadline = Instant::now() + job.deadline;
    let mut output_val: Option<Value> = None;
    let mut final_status;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(AgentJobOutcome::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(AgentJobOutcome::Failed("Timed out waiting for a reply".into()));
        }
        let step_ms = remaining.as_millis().min(8_000) as u64;
        let waited = t3.call(
            "t3_thread_wait",
            json!({
                "threadId": thread_id,
                "timeoutMs": step_ms.max(1_000),
                "untilOutput": true,
            }),
        )?;
        final_status = waited["status"].as_str().unwrap_or_default().to_string();
        if let Some(out) = waited.get("output").filter(|v| v.is_object()) {
            output_val = Some(out.clone());
            guard.stop_first = false;
            break;
        }
        let timed_out = waited["timedOut"].as_bool().unwrap_or(false);
        let terminal = matches!(
            final_status.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted" | "rolled_back"
        ) || (final_status == "idle" && !timed_out);
        if terminal {
            guard.stop_first = false;
            break;
        }
        if timed_out
            && let Ok(peek) = t3.call("t3_thread_read", json!({ "threadId": thread_id, "limit": 1 }))
            && peek["thread"]["pendingRequestCount"].as_u64().unwrap_or(0) > 0
        {
            return Ok(AgentJobOutcome::ApprovalNeeded);
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Ok(AgentJobOutcome::Cancelled);
    }

    // Always read activity so we can (a) verify a real connector tool ran when status == "ok",
    // (b) extract real provider errors on failed runs, and (c) fall back to JSON in assistant text.
    let activity = t3
        .call(
            "t3_thread_read",
            json!({ "threadId": thread_id, "view": "activity", "limit": 50, "maxCharsPerItem": 20000 }),
        )
        .ok();
    let items: Vec<Value> = activity
        .as_ref()
        .and_then(|r| r["items"].as_array().cloned())
        .unwrap_or_default();

    if output_val.is_none() {
        if final_status == "failed" {
            return Ok(AgentJobOutcome::Failed(first_error_text(&items).unwrap_or_else(|| "Agent run failed".into())));
        }
        output_val = items
            .iter()
            .rev()
            .filter(|i| i["type"].as_str() == Some("assistant_message"))
            .find_map(|i| i["text"].as_str().and_then(extract_json_object_from_text));
    }

    let Some(obj) = output_val else {
        return Ok(AgentJobOutcome::Failed(first_error_text(&items).unwrap_or_else(|| "No structured reply returned".into())));
    };
    let ok = obj["status"].as_str().map(|s| s.trim().eq_ignore_ascii_case("ok")).unwrap_or(false);
    if job.require_connector && ok && !activity_called_connector_tool(&items) {
        // Hard anti-hallucination guard: never accept content when no connector tool ran.
        return Ok(AgentJobOutcome::NoConnectorProof);
    }
    Ok(AgentJobOutcome::Output(obj))
}

pub fn fetch_context_via_agent(
    t3: &T3,
    rungs: &[AgentTarget],
    url: &str,
    fallback_title: Option<&str>,
    request_key: &str,
    cancel: &AtomicBool,
) -> Result<AgentFetchOutcome, T3Error> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(AgentFetchOutcome::Cancelled);
    }
    let source = ContextSource::from_url(url);
    let adapter = adapter_for(source);
    let fallback_connector = default_connector_name(url, source);
    let Some(target) = rungs.first() else { return Err(T3Error::Failed("No model to read with".into())) };
    let agent_name = target.display_name.clone();

    let prompt = format!(
        "You are reading an external link to attach as context on a CollabCore card.\n\
         URL: {url}\n\
         Source: {}\n\n\
         Rules:\n\
         1. Check your available MCP tools and connectors (for example Figma, Google Drive, Notion, Slack, GitHub, Linear, Claude Docs, Context7, T3 Code's issue/PR readers, or any other MCP connector matching this URL or service).\n\
         2. If you have an MCP tool or connector that can read this URL or its documentation, call it now to fetch the real content.\n\
            - Return status \"ok\" ONLY if a connector/MCP tool actually returned real content for this URL.\n\
            - Put the document's real title in `title`, a short kind word (like \"design\", \"doc\", \"folder\", \"page\", \"issue\", \"pr\", \"thread\", \"channel\", \"docs\") in `docKind`, the connector name in `connectorName`, and clean markdown text of the real fetched content in `text` (max 15000 chars).\n\
         3. If you do NOT have a connector or MCP tool enabled for this service, do NOT invent, guess, or fabricate any content, and do NOT use shell/curl or web search as a substitute.\n\
            - Return status \"no_connector\", set `connectorName` to the service name the user should switch on (e.g. \"{fallback_connector}\"), and set `reason` to one short plain sentence.\n\
         4. If the connector exists but needs sign-in or returned an auth/permission error, return status \"auth_required\" with `connectorName` and a short plain `reason`.\n\
         5. If the connector ran but the item was not found or failed, return status \"not_found\" or \"error\" with `connectorName` and a short plain `reason`.\n\
         6. Never fabricate content under any circumstance. Submit the result via `t3_submit_output`.",
        source.label()
    );

    let output_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["status"],
        "properties": {
            "status": {
                "type": "string",
                "enum": ["ok", "no_connector", "auth_required", "not_found", "error"]
            },
            "title": { "type": "string" },
            "docKind": { "type": "string" },
            "text": { "type": "string" },
            "connectorName": { "type": "string" },
            "reason": { "type": "string" }
        }
    });

    let title = format!("Read context: {fallback_connector}");
    let job = AgentJob {
        title: &title,
        prompt: &prompt,
        schema: &output_schema,
        deadline: Duration::from_secs(90),
        require_connector: true,
        request_key,
        images: &[],
    };
    // A reply that read nothing ("ok" with no text, or "error") climbs the ladder; no_connector and auth_required don't.
    let empty = |out: &AgentJobOutcome| {
        result_failed(out)
            || matches!(out, AgentJobOutcome::Output(v) if {
                let st = v["status"].as_str().unwrap_or("error").trim().to_ascii_lowercase();
                st == "error" || (st == "ok" && v["text"].as_str().is_none_or(|t| t.trim().is_empty()))
            })
    };
    let (out, rung) = run_agent_job_laddered(t3, rungs, &job, cancel, &mut |_| {}, &empty)?;
    let read_by = match rungs[rung].label.as_str() {
        "" => String::new(),
        l if rung > 0 => format!("{l} (retry)"),
        l => l.to_string(),
    };
    let obj = match out {
        AgentJobOutcome::Output(v) => v,
        AgentJobOutcome::NoConnectorProof => {
            return Ok(AgentFetchOutcome::NoConnector { connector_name: fallback_connector, agent_name });
        }
        AgentJobOutcome::ApprovalNeeded => return Ok(AgentFetchOutcome::ApprovalNeeded { agent_name }),
        AgentJobOutcome::Failed(reason) => return Ok(AgentFetchOutcome::Failed { agent_name, reason }),
        AgentJobOutcome::Cancelled => return Ok(AgentFetchOutcome::Cancelled),
    };

    let status = obj["status"].as_str().unwrap_or("error").trim().to_ascii_lowercase();
    let connector = obj["connectorName"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| fallback_connector.clone());

    match status.as_str() {
        "ok" => {
            let raw_text = obj["text"].as_str().map(str::trim).unwrap_or("");
            if raw_text.is_empty() {
                return Ok(AgentFetchOutcome::NoConnector { connector_name: connector, agent_name });
            }
            let title = obj["title"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(fallback_title.filter(|t| !t.trim().is_empty()))
                .map(cap_title)
                .unwrap_or_else(|| default_title_for_url(url));
            let default_kind = adapter.infer_doc_kind(url);
            let doc_kind = obj["docKind"]
                .as_str()
                .map(|k| sanitize_doc_kind(k, &default_kind))
                .unwrap_or(default_kind);
            let doc = NormalizedContext {
                source,
                url: url.to_string(),
                title,
                doc_kind,
                text: Some(cap_text(raw_text, MAX_STORED_TEXT_CHARS)),
                fetched_at: Some(context_now_iso()),
                via: ContextVia::Mcp,
            };
            Ok(AgentFetchOutcome::Fetched {
                doc,
                agent_name,
                read_by,
                connector_name: Some(connector),
            })
        }
        "no_connector" => Ok(AgentFetchOutcome::NoConnector { connector_name: connector, agent_name }),
        "auth_required" => Ok(AgentFetchOutcome::AuthRequired { connector_name: connector, agent_name }),
        _ => {
            let reason = obj["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("Couldn't read from {connector}"));
            Ok(AgentFetchOutcome::Failed { agent_name, reason })
        }
    }
}

fn sleep_stop(stop: &AtomicBool, ms: u64) {
    for _ in 0..(ms / 100).max(1) {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
