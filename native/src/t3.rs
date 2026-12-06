// T3 Code over MCP (Streamable HTTP, JSON-RPC), its OAuth sign-in, and the bridge that turns threads into card facts.
use crate::board::{Board, Latest, MAX_PRS, MAX_TITLE, PrState, PullRequest, Run, T3Ref, ThreadCard, ThreadFacts, is_https_url};
use crate::store::{self, AuthState};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const AUTH_FILE: &str = "auth.json";
pub const SIGN_IN_CANCELLED: &str = "sign-in cancelled";
const SCOPE: &str = "orchestration:read orchestration:operate";
const HEARTBEAT_MS: i64 = 30_000;

pub fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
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
    pub origin: String,
    data_dir: PathBuf,
    agent: ureq::Agent,
    session: Mutex<Option<String>>,
}

impl T3 {
    pub fn new(origin: String, data_dir: PathBuf) -> T3 {
        T3 { origin, data_dir, agent: http(), session: Mutex::new(None) }
    }

    pub fn connected(&self) -> bool {
        self.session.lock().unwrap().is_some()
    }

    /// True once this data dir has started or completed OAuth with T3 Code (so prewarming WebKit won't touch an app
    /// that has never connected).
    pub fn has_connected_before(&self) -> bool {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.client.is_some() || auth.tokens.is_some()
    }

    pub fn has_token(&self) -> bool {
        self.token().is_some()
    }

    /// False when T3 Code granted Read only: launching and messaging threads need orchestration:operate.
    pub fn can_launch(&self) -> bool {
        let auth: AuthState = store::read(&self.data_dir, AUTH_FILE);
        auth.tokens.as_ref().and_then(|t| t.get("scope")?.as_str().map(|s| s.split(' ').any(|s| s == "orchestration:operate"))).unwrap_or(true)
    }

    /// True when something answers at T3 Code's address.
    pub fn reachable(&self) -> bool {
        self.agent.get(&format!("{}/.well-known/oauth-authorization-server", self.origin)).call().is_ok()
    }

    /// Subscribes to T3 Code's MCP SSE event streams using the existing OAuth Bearer token so thread status changes
    /// (settled, needs input, input resolved) wake the bridge immediately instead of waiting for the 3 s poll.
    pub fn watch_events(self: &Arc<Self>, wake: futures::channel::mpsc::UnboundedSender<()>, stop: Arc<AtomicBool>) {
        for &event in &["thread.run_settled", "thread.needs_input", "thread.input_resolved"] {
            let (t3, wake, stop) = (self.clone(), wake.clone(), stop.clone());
            std::thread::spawn(move || {
                let agent: ureq::Agent = ureq::Agent::config_builder()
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
                        .post(&format!("{}/mcp", t3.origin))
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
            .post(&format!("{}/mcp", self.origin))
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
        let Some(token) = self.token() else { return T3Status::NeedsAuth };
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "collabcore", "version": env!("CARGO_PKG_VERSION")}}});
        match self.post(&token, None, &init) {
            Ok((401 | 403, _, _)) => T3Status::NeedsAuth,
            Ok((200, Some(sid), Some(msg))) if msg.get("result").is_some() => {
                let _ = self.post(&token, Some(&sid), &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
                *session = Some(sid);
                T3Status::Connected
            }
            Ok((status, _, _)) => T3Status::Offline(format!("T3 Code answered {status}")),
            Err(e) => T3Status::Offline(e),
        }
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
    pub fn begin_sign_in(&self) -> Result<(String, SignIn), String> {
        let agent = &self.agent;
        let meta: Value = agent
            .get(&format!("{}/.well-known/oauth-authorization-server", self.origin))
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
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let random: Vec<u8> = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()].iter().flat_map(|u| u.into_bytes()).collect();
        let verifier = b64.encode(random);
        let challenge = b64.encode(Sha256::digest(verifier.as_bytes()));
        let state = uuid::Uuid::new_v4().to_string();
        let resource = format!("{}/mcp", self.origin);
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

pub struct SignIn {
    listener: TcpListener,
    redirect: String,
    state: String,
    verifier: String,
    client_id: String,
    token_endpoint: String,
    resource: String,
}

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
    pub title: String,
    pub updated_at: String,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub instance_id: String,
    pub model: String,
    pub label: String,
}

/// Asks T3 Code's own command (`~/.t3/bin/t3`) for a short-lived pairing link; None when it is missing, fails, takes
/// over 10 s or answers in a shape that is not understood. Never logs the link.
pub fn create_pairing_link(origin: &str) -> Option<String> {
    let cli = std::env::var_os("COLLABCORE_T3_CLI").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".t3/bin/t3"));
    let mut child = std::process::Command::new(cli)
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
    let Ok(out) = rx.recv_timeout(Duration::from_secs(10)) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !child.wait().ok()?.success() {
        return None;
    }
    let issued: Value = serde_json::from_str(&out[out.find('{')?..]).ok()?;
    issued.get("pairUrl")?.as_str().map(String::from)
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
}

/// Reads this member's T3 Code threads and keeps the facts on the cards they own up to date (bridge.ts).
#[derive(Default)]
pub struct Bridge {
    listed: HashMap<String, Listed>,
    reads: HashMap<String, Read>,
}

impl Bridge {
    pub fn list(&mut self, t3: &T3) -> Result<Vec<MyThread>, T3Error> {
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
                    title: t.title.clone(),
                    updated_at: t.updated_at.clone(),
                })
            })
            .collect();
        threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.listed = all.into_iter().map(|t| (t.thread_id.clone(), t)).collect();
        Ok(threads)
    }

    /// Facts for the cards `me` owns whose facts changed (or whose heartbeat is due).
    pub fn patches(&mut self, t3: &T3, board: &Board, me: &str) -> Result<Vec<(String, ThreadFacts)>, T3Error> {
        let mut out = Vec::new();
        for card in board.cards.values().filter_map(ThreadCard::from_json) {
            let Some(r) = card.t3.as_ref().filter(|_| card.owner_id == me) else { continue };
            // Gone from T3 Code: keep the last facts.
            let Some(thread) = self.listed.get(&r.thread_id).cloned() else { continue };
            let facts = self.facts_for(t3, &thread)?;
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
        let key = format!("{}|{}|{}", thread.updated_at, thread.pull_request_count.unwrap_or(0), thread.open_pull_request_count.unwrap_or(0));
        if self.reads.get(&thread.thread_id).map(|r| &r.key) != Some(&key) {
            let r = t3.call("t3_thread_read", json!({"threadId": thread.thread_id}))?;
            let mut prs = Vec::new();
            if thread.pull_request_count.unwrap_or(0) > 0 {
                let p = t3.call("list_thread_pull_requests", json!({"threadId": thread.thread_id}))?;
                for x in p["pullRequests"].as_array().into_iter().flatten().take(MAX_PRS) {
                    let Some(url) = x["url"].as_str().filter(|u| is_https_url(u)) else { continue };
                    let state = match x["state"].as_str() {
                        Some("merged") => PrState::Merged,
                        Some("closed") => PrState::Closed,
                        _ => PrState::Open,
                    };
                    prs.push(PullRequest {
                        number: x["number"].as_u64().unwrap_or(0),
                        url: url.into(),
                        title: x["title"].as_str().map(|t| t.chars().take(MAX_TITLE).collect()),
                        state,
                        review: None,
                    });
                }
            }
            let items = r["items"].as_array().cloned().unwrap_or_default();
            let read = Read { key, latest: latest_of(&items), pending: r["thread"]["pendingRequestCount"].as_u64().unwrap_or(0), prs };
            self.reads.insert(thread.thread_id.clone(), read);
        }
        let read = &self.reads[&thread.thread_id];
        Ok(ThreadFacts { run: run_of(&thread.status), pending_requests: read.pending, pull_requests: read.prs.clone(), latest: read.latest.clone(), seen_at: now_iso() })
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
                Model { instance_id: instance.clone(), model: id, label }
            })
        })
        .collect();
    Ok((projects, models))
}

/// Launches the thread in T3 Code and returns the card patch fields (t3 + facts), like POST /api/cards/:id/launch.
pub fn launch(t3: &T3, card_id: &str, project_id: &str, title: &str, message: &str, model: &Model) -> Result<(T3Ref, ThreadFacts), T3Error> {
    let r = t3.call(
        "t3_thread_launch",
        json!({"projectId": project_id, "title": title, "message": message,
               "modelSelection": {"instanceId": model.instance_id, "model": model.model}, "clientRequestId": format!("collabcore:{card_id}")}),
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
    let facts = ThreadFacts { run: run_of(r["status"].as_str().unwrap_or("idle")), pending_requests: 0, pull_requests: vec![], latest: None, seen_at: now_iso() };
    Ok((T3Ref { environment_id, thread_id }, facts))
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
