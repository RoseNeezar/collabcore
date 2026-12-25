// Room service client: POST /rooms, room auth, config, share links, and the board WebSocket on its own thread.
use crate::board::{ClientMessage, DirectLookup, Member, Op, PROTOCOL_VERSION, PeerSignal, ServerMessage, SharingMode};
use crate::store::{AccountInfo, RoomSession, SavedRoom};
use futures::channel::mpsc::UnboundedSender;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const PING_IDLE_INTERVAL: Duration = Duration::from_secs(15);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const SLEEP_JUMP_THRESHOLD: Duration = Duration::from_secs(20);
const SLEEP_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const ACTIVE_POLL_TIMEOUT: Duration = Duration::from_millis(25);
const IDLE_POLL_TIMEOUT: Duration = Duration::from_millis(100);
const ACTIVE_WINDOW: Duration = Duration::from_secs(2);
const BACKOFF_SECS: &[u64] = &[1, 2, 4, 8, 15, 30];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLimits {
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub max_stored_boards: u64,
    #[serde(default)]
    pub max_direct_boards: u64,
    #[serde(default)]
    pub max_account_storage_bytes: u64,
    #[serde(default)]
    pub max_room_storage_bytes: u64,
    #[serde(default)]
    pub idle_warn_seconds: u64,
    #[serde(default)]
    pub idle_expire_seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceConfig {
    #[serde(default)]
    pub service_version: u32,
    #[serde(default)]
    pub auth_required: bool,
    #[serde(default)]
    pub auth_provider: String,
    #[serde(default = "default_true")]
    pub auth_configured: bool,
    #[serde(default)]
    pub limits_enabled: bool,
    /// Rooms older than this field, or with the flag off, do not offer Stored sharing.
    #[serde(default)]
    pub stored_mode_enabled: bool,
    #[serde(default)]
    pub idle_cleanup_enabled: bool,
    #[serde(default)]
    pub limits: ServiceLimits,
    /// True when the server did not expose /config (pre-redeploy hosted room).
    #[serde(default)]
    pub legacy: bool,
}

fn default_true() -> bool {
    true
}

impl ServiceConfig {
    pub fn legacy() -> Self {
        Self {
            service_version: 2,
            auth_required: false,
            auth_provider: "none".into(),
            auth_configured: true,
            limits_enabled: false,
            stored_mode_enabled: false,
            idle_cleanup_enabled: false,
            limits: ServiceLimits::default(),
            legacy: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsage {
    #[serde(default)]
    pub stored_boards: u64,
    #[serde(default)]
    pub direct_boards: u64,
    #[serde(default)]
    pub storage_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    pub account: AccountInfo,
    #[serde(default)]
    pub usage: AccountUsage,
    #[serde(default)]
    pub limits: ServiceLimits,
}

#[derive(Clone, Debug)]
pub struct RoomSignInResult {
    pub session: RoomSession,
    pub usage: AccountUsage,
    pub limits: ServiceLimits,
}

pub struct PendingRoomSignIn {
    pub service: String,
    pub auth_url: String,
    pub redirect_uri: String,
    pub state: String,
    pub listener: TcpListener,
}

#[derive(Clone, Debug)]
pub enum CreateRoomError {
    AuthRequired(String),
    LimitReached {
        code: String,
        message: String,
        used: Option<u64>,
        limit: Option<u64>,
    },
    RateLimited(String),
    Other(String),
}

pub enum RoomEvent {
    Message(ServerMessage),
    Closed(String),
    UpdateRequired,
    Expired,
}

pub struct RoomLink {
    tx: Sender<String>,
    stop: Arc<AtomicBool>,
}

impl RoomLink {
    pub fn send(&self, op: &Op) {
        let msg = ClientMessage::Op { op: op.clone() };
        if let Ok(text) = serde_json::to_string(&msg) {
            let _ = self.tx.send(text);
        }
    }

    pub fn touch(&self) {
        if let Ok(text) = serde_json::to_string(&ClientMessage::Touch) {
            let _ = self.tx.send(text);
        }
    }

    pub fn signal_sender(&self) -> Sender<String> {
        self.tx.clone()
    }
}

pub fn send_signal_raw(tx: &Sender<String>, to: &str, transfer_id: &str, item_id: &str, signal: PeerSignal) {
    let msg = ClientMessage::Signal {
        to: to.to_string(),
        transfer_id: transfer_id.to_string(),
        item_id: item_id.to_string(),
        signal,
    };
    if let Ok(text) = serde_json::to_string(&msg) {
        let _ = tx.send(text);
    }
}

impl Drop for RoomLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// WebSocket endpoint URL without any secret in the query string (auth goes via `Authorization: Bearer`).
pub fn ws_url(r: &SavedRoom) -> String {
    let service = r.service.strip_prefix("http").map(|rest| format!("ws{rest}")).unwrap_or_else(|| r.service.clone());
    format!("{service}/rooms/{}/ws", r.id)
}

pub fn share_link(r: &SavedRoom) -> String {
    match &r.sharing_key {
        Some(key) if !key.is_empty() => format!("{}/rooms/{}#{}&k={}", r.service, r.id, r.secret, key),
        _ => format!("{}/rooms/{}#{}", r.service, r.id, r.secret),
    }
}

/// `<origin>/rooms/<id>#<secret>[&k=<board_key>]` -> room, keeping backward compatibility with old `#<secret>` links.
pub fn parse_link(link: &str) -> Result<SavedRoom, String> {
    let bad = || "That doesn't look like a board link".to_string();
    let link = link.trim();
    let (before, fragment) = link.split_once('#').ok_or_else(bad)?;
    let (scheme, rest) = before.split_once("://").ok_or_else(bad)?;
    let host_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(host_end);
    let path = path.split('?').next().unwrap_or("");
    let id = path.strip_prefix("/rooms/").ok_or_else(bad)?;
    let id_ok = (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let mut parts = fragment.split('&');
    let secret = decode(parts.next().unwrap_or(""));
    let mut sharing_key = None;
    for part in parts {
        if let Some(raw_k) = part.strip_prefix("k=") {
            let k = decode(raw_k);
            if k.len() == 43 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                sharing_key = Some(k);
            }
        }
    }
    if host.is_empty() || !id_ok || secret.is_empty() {
        return Err(bad());
    }
    Ok(SavedRoom {
        id: id.into(),
        secret,
        name: "Board".into(),
        service: format!("{}://{host}", scheme.to_ascii_lowercase()),
        sharing_key,
    })
}

pub fn validate_custom_room_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Enter a room address like https://collabcore-room.your-team.workers.dev".into());
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("Room address should not include a query or fragment.".into());
    }
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "Room address must start with https:// (or http://127.0.0.1 for local testing).".to_string())?;
    let scheme = scheme.to_ascii_lowercase();
    if rest.is_empty() || rest.contains('/') || rest.contains('@') {
        return Err("Enter just the room origin, without a path.".into());
    }
    let host = rest.split(':').next().unwrap_or("").to_ascii_lowercase();
    let is_local = host == "127.0.0.1" || host == "localhost";
    if scheme == "https" {
        if host.is_empty() {
            return Err("Enter a valid room address.".into());
        }
        Ok(format!("https://{rest}"))
    } else if scheme == "http" && is_local {
        Ok(format!("http://{rest}"))
    } else {
        Err("Use https:// for remote rooms, or http://127.0.0.1 for a local room.".into())
    }
}

pub fn fetch_service_config(service: &str) -> Result<ServiceConfig, String> {
    let service = service.trim_end_matches('/');
    let mut res = crate::t3::http()
        .get(&format!("{service}/config"))
        .call()
        .map_err(|e| format!("Could not reach the room service ({e})"))?;
    let status = res.status().as_u16();
    if status == 404 {
        return Ok(ServiceConfig::legacy());
    }
    if !res.status().is_success() {
        return Err(format!("Room service returned error {status}"));
    }
    res.body_mut().read_json::<ServiceConfig>().map_err(|e| e.to_string())
}

pub fn check_room_health(service: &str) -> Result<ServiceConfig, String> {
    let service = service.trim_end_matches('/');
    let res = crate::t3::http()
        .get(&format!("{service}/health"))
        .call()
        .map_err(|_| "Could not reach that room. Check the address and try again.".to_string())?;
    if !res.status().is_success() {
        return Err("That address did not answer like a CollabCore room.".into());
    }
    fetch_service_config(service)
}

pub fn fetch_account(service: &str, token: &str) -> Result<Option<AccountSummary>, String> {
    let service = service.trim_end_matches('/');
    let mut res = crate::t3::http()
        .get(&format!("{service}/account"))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("Could not check account ({e})"))?;
    let status = res.status().as_u16();
    if status == 401 || status == 404 {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(format!("Account check failed ({status})"));
    }
    res.body_mut().read_json::<AccountSummary>().map(Some).map_err(|e| e.to_string())
}

pub fn begin_room_sign_in(service: &str) -> Result<PendingRoomSignIn, String> {
    let service = service.trim_end_matches('/').to_string();
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Could not start local sign in listener ({e})"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let state = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let auth_url = format!(
        "{service}/auth/start?redirect_uri={}&client_state={}",
        encode(&redirect_uri),
        encode(&state)
    );
    Ok(PendingRoomSignIn { service, auth_url, redirect_uri, state, listener })
}

pub fn finish_room_sign_in(pending: PendingRoomSignIn, cancel: &AtomicBool) -> Result<RoomSignInResult, String> {
    let _ = pending.listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut stream = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Sign in cancelled.".into());
        }
        if Instant::now() >= deadline {
            return Err("Sign in timed out. Please try again.".into());
        }
        match pending.listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(format!("Sign in listener error ({e})")),
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]);
    let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = None;
    let mut state = None;
    let mut err = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(decode(v)),
                "state" => state = Some(decode(v)),
                "error" => err = Some(decode(v)),
                _ => {}
            }
        }
    }
    let write_html = |stream: &mut TcpStream, status: &str, body: &str| {
        let html = format!(
            "<!doctype html><html><body style=\"background:#15171c;color:#eceae4;font-family:-apple-system,sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><p>{body}</p></body></html>"
        );
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    };
    if let Some(e) = err {
        write_html(&mut stream, "400 Bad Request", "Sign in was not completed. You can return to CollabCore.");
        return Err(format!("Sign in did not finish ({e})."));
    }
    if state.as_deref() != Some(pending.state.as_str()) {
        write_html(&mut stream, "400 Bad Request", "Sign in state did not match. Please try again.");
        return Err("Sign in state mismatch. Please try again.".into());
    }
    let Some(code) = code.filter(|c| !c.is_empty()) else {
        write_html(&mut stream, "400 Bad Request", "Missing sign in code. Please try again.");
        return Err("Missing sign in code. Please try again.".into());
    };
    write_html(&mut stream, "200 OK", "Signed in. Returning to CollabCore...");

    let mut res = crate::t3::http()
        .post(&format!("{}/auth/exchange", pending.service))
        .send_json(serde_json::json!({ "code": code, "state": pending.state }))
        .map_err(|e| format!("Could not finish sign in ({e})"))?;
    if !res.status().is_success() {
        let status = res.status().as_u16();
        let msg = res
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(String::from))
            .unwrap_or_else(|| format!("Sign in exchange failed ({status})"));
        return Err(msg);
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExchangeResp {
        token: String,
        #[serde(default)]
        expires_at: u64,
        account: AccountInfo,
        #[serde(default)]
        usage: AccountUsage,
        #[serde(default)]
        limits: ServiceLimits,
    }
    let ex: ExchangeResp = res.body_mut().read_json().map_err(|e| format!("Invalid sign in response ({e})"))?;
    Ok(RoomSignInResult {
        session: RoomSession { token: ex.token, expires_at: ex.expires_at, account: ex.account },
        usage: ex.usage,
        limits: ex.limits,
    })
}

pub fn create_room(
    service: &str,
    name: &str,
    sharing_mode: SharingMode,
    direct_lookup: Option<DirectLookup>,
    account_token: Option<&str>,
) -> Result<SavedRoom, CreateRoomError> {
    let service = service.trim_end_matches('/');
    let mut body = serde_json::json!({ "name": name, "sharingMode": sharing_mode.as_str() });
    if sharing_mode == SharingMode::Direct {
        if let Some(lookup) = direct_lookup {
            if lookup != DirectLookup::Default {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("directLookup".into(), serde_json::to_value(lookup).unwrap_or(serde_json::Value::Null));
                }
            }
        }
    }
    let mut req = crate::t3::http().post(&format!("{service}/rooms"));
    if let Some(tok) = account_token {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    let mut res = req
        .send_json(body)
        .map_err(|e| CreateRoomError::Other(format!("Couldn't create the board ({e})")))?;
    let status = res.status().as_u16();
    if status == 429 {
        return Err(CreateRoomError::RateLimited(
            "Too many boards created just now. Try again in a minute.".into(),
        ));
    }
    if !res.status().is_success() {
        let parsed = res
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("error").and_then(|x| x.as_str()))
            .unwrap_or("")
            .to_string();
        let message = parsed
            .as_ref()
            .and_then(|v| v.get("message").and_then(|x| x.as_str()))
            .map(String::from);
        if status == 401 {
            return Err(CreateRoomError::AuthRequired(
                message.unwrap_or_else(|| "Sign in to create a board on this room.".into()),
            ));
        }
        if status == 403 && (code == "stored_board_limit_reached" || code == "direct_board_limit_reached") {
            let used = parsed.as_ref().and_then(|v| v.get("used").and_then(|x| x.as_u64()));
            let limit = parsed.as_ref().and_then(|v| v.get("limit").and_then(|x| x.as_u64()));
            return Err(CreateRoomError::LimitReached {
                code,
                message: message.unwrap_or_else(|| "You reached the free board limit on this room.".into()),
                used,
                limit,
            });
        }
        return Err(CreateRoomError::Other(
            message.unwrap_or_else(|| format!("Couldn't create the board ({status})")),
        ));
    }
    let v: serde_json::Value = res.body_mut().read_json().map_err(|e| CreateRoomError::Other(e.to_string()))?;
    let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let sharing_key = (sharing_mode == SharingMode::Stored).then(crate::sharing::generate_board_key);
    Ok(SavedRoom {
        id: field("id"),
        secret: field("secret"),
        name: field("name"),
        service: service.to_string(),
        sharing_key,
    })
}

pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

enum OpenErr {
    LegacyNeedsQuerySecret,
    Expired,
    Failed(String),
}

fn open_once(url: &str, bearer: Option<&str>, account_token: Option<&str>, timeout: Duration) -> Result<(Socket, TcpStream), OpenErr> {
    let mut req = url.into_client_request().map_err(|e| OpenErr::Failed(e.to_string()))?;
    if let Some(secret) = bearer {
        let val = HeaderValue::from_str(&format!("Bearer {secret}")).map_err(|_| OpenErr::Failed("invalid secret".into()))?;
        req.headers_mut().insert("Authorization", val);
    }
    if let Some(tok) = account_token {
        if let Ok(val) = HeaderValue::from_str(tok) {
            req.headers_mut().insert("X-Account-Token", val);
        }
    }
    let host = req.uri().host().unwrap_or("").trim_matches(['[', ']']).to_string();
    let port = req.uri().port_u16().unwrap_or(if req.uri().scheme_str() == Some("wss") { 443 } else { 80 });
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|e| OpenErr::Failed(e.to_string()))?.collect();
    if addrs.is_empty() {
        return Err(OpenErr::Failed("no address".into()));
    }
    let attempt_timeout = if addrs.len() > 1 { timeout.min(Duration::from_secs(4)) } else { timeout };
    let mut last_err = String::from("no address");
    let mut connected = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, attempt_timeout) {
            Ok(s) => {
                connected = Some(s);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let stream = connected.ok_or(OpenErr::Failed(last_err))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let handle = stream.try_clone().map_err(|e| OpenErr::Failed(e.to_string()))?;
    match tungstenite::client_tls(req, stream) {
        Ok((ws, _)) => Ok((ws, handle)),
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(res))) => {
            let status = res.status().as_u16();
            if status == 410 {
                return Err(OpenErr::Expired);
            }
            if status == 403 && bearer.is_some() && !res.headers().contains_key("x-collabcore-service") {
                return Err(OpenErr::LegacyNeedsQuerySecret);
            }
            Err(OpenErr::Failed(format!("HTTP {status}")))
        }
        Err(e) => Err(OpenErr::Failed(e.to_string())),
    }
}

/// Connects using `Authorization: Bearer <secret>` (no secret in URL).
/// If talking to an older pre-redeploy room service (HTTP 403 without `X-CollabCore-Service`), falls back once to `?secret=`.
fn open(url: &str, secret: &str, account_token: Option<&str>, timeout: Duration) -> Result<(Socket, TcpStream), OpenErr> {
    match open_once(url, Some(secret), account_token, timeout) {
        Ok(ok) => Ok(ok),
        Err(OpenErr::LegacyNeedsQuerySecret) => {
            let legacy = format!("{url}?secret={}", encode(secret));
            open_once(&legacy, None, None, timeout)
        }
        Err(e) => Err(e),
    }
}

/// The room passes on what two members send on the same transfer (relay.rs). An older room has no such address: 404.
pub fn open_relay(service: &str, room_id: &str, secret: &str, transfer_id: &str) -> Result<(Socket, TcpStream), String> {
    let url = format!("{}/rooms/{room_id}/relay/{transfer_id}", service.trim_end_matches('/').replacen("http", "ws", 1));
    open_once(&url, Some(secret), None, Duration::from_secs(8)).map_err(|e| match e {
        OpenErr::Failed(e) => e,
        OpenErr::Expired | OpenErr::LegacyNeedsQuerySecret => "refused".into(),
    })
}

/// Opens and closes a socket, so a bad join link fails on the first screen.
pub fn probe(r: &SavedRoom, account_token: Option<&str>) -> Result<(), String> {
    match open(&ws_url(r), &r.secret, account_token, Duration::from_secs(8)) {
        Ok((mut ws, _)) => {
            let _ = ws.close(None);
            Ok(())
        }
        Err(OpenErr::Expired) => Err("This board expired after being inactive on the hosted room.".into()),
        Err(OpenErr::Failed(e)) if e.contains("timed out") || e.contains("os error 60") => {
            Err("The board didn't answer. Check the link and try again.".into())
        }
        Err(_) => Err("That link didn't open a board. Check it and try again.".into()),
    }
}

/// Keeps a socket to the room open with exponential backoff, edge-friendly keepalive pings, and sleep/wake recovery.
pub fn spawn(
    url: String,
    secret: String,
    member: Member,
    member_secret: String,
    account_token: Option<String>,
    events: UnboundedSender<RoomEvent>,
) -> RoomLink {
    let (tx, rx) = channel::<String>();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let events_tx = events.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("room".into())
        .spawn(move || run(url, secret, member, member_secret, account_token, rx, events_tx, stopped))
    {
        let _ = events.unbounded_send(RoomEvent::Closed(format!("couldn't start connection: {e}")));
    }
    RoomLink { tx, stop }
}

enum PumpExit {
    Closed { reason: String, got_snapshot: bool },
    UpdateRequired,
    Expired,
    MemberRefused,
    Stopped,
}

fn run(
    url: String,
    secret: String,
    member: Member,
    member_secret: String,
    account_token: Option<String>,
    rx: Receiver<String>,
    events: UnboundedSender<RoomEvent>,
    stop: Arc<AtomicBool>,
) {
    let mut attempt: usize = 0;
    while !stop.load(Ordering::Relaxed) {
        // Drop any stale pre-connect queued messages from rx before connecting (app.rs owns the offline op queue).
        while rx.try_recv().is_ok() {}
        let exit = match open(&url, &secret, account_token.as_deref(), Duration::from_secs(8)) {
            Ok((mut ws, handle)) => {
                let hello = serde_json::to_string(&ClientMessage::Hello {
                    member: member.clone(),
                    protocol_version: PROTOCOL_VERSION,
                    secret: Some(member_secret.clone()),
                })
                .unwrap_or_default();
                if let Err(e) = ws.send(Message::text(hello)) {
                    PumpExit::Closed { reason: e.to_string(), got_snapshot: false }
                } else {
                    let res = pump(&mut ws, &handle, &rx, &events, &stop);
                    let _ = ws.close(None);
                    res
                }
            }
            Err(OpenErr::Expired) => PumpExit::Expired,
            Err(OpenErr::Failed(e)) => PumpExit::Closed { reason: e, got_snapshot: false },
            Err(OpenErr::LegacyNeedsQuerySecret) => PumpExit::Closed { reason: "HTTP 403".into(), got_snapshot: false },
        };
        match exit {
            // The room refused this member id (another install holds it). The refused message already reached the app; do not retry.
            PumpExit::Stopped | PumpExit::MemberRefused => return,
            PumpExit::UpdateRequired => {
                let _ = events.unbounded_send(RoomEvent::UpdateRequired);
                return;
            }
            PumpExit::Expired => {
                let _ = events.unbounded_send(RoomEvent::Expired);
                return;
            }
            PumpExit::Closed { reason, got_snapshot } => {
                if stop.load(Ordering::Relaxed) || events.unbounded_send(RoomEvent::Closed(reason)).is_err() {
                    return;
                }
                if got_snapshot {
                    attempt = 0;
                }
                let wait_secs = BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)];
                attempt = attempt.saturating_add(1);
                let steps = wait_secs * 10;
                for _ in 0..steps {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

/// Single-threaded read/write/keepalive loop directly over `WebSocket<MaybeTlsStream<TcpStream>>`.
/// Never calls `TcpStream::peek` around TLS, handles fragmented frames cleanly, and sleeps in the kernel when idle.
fn pump(
    ws: &mut Socket,
    handle: &TcpStream,
    rx: &Receiver<String>,
    events: &UnboundedSender<RoomEvent>,
    stop: &AtomicBool,
) -> PumpExit {
    let idle = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
    let mut got_snapshot = false;
    let mut last_rx = Instant::now();
    let mut last_activity = Instant::now();
    let mut ping_sent_at: Option<Instant> = None;
    let mut pong_deadline: Option<Instant> = None;
    let mut last_wall = SystemTime::now();
    let mut current_timeout = ACTIVE_POLL_TIMEOUT;
    let _ = handle.set_read_timeout(Some(current_timeout));

    loop {
        if stop.load(Ordering::Relaxed) {
            return PumpExit::Stopped;
        }

        // 1. Drain all queued outgoing messages immediately.
        loop {
            match rx.try_recv() {
                Ok(text) => {
                    last_activity = Instant::now();
                    if let Err(e) = ws.send(Message::text(text)) {
                        return PumpExit::Closed { reason: e.to_string(), got_snapshot };
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return PumpExit::Stopped,
            }
        }

        // 2. Detect laptop sleep/wake wall-clock jumps and enforce keepalive pong timeouts.
        let now_wall = SystemTime::now();
        let wall_jumped = now_wall
            .duration_since(last_wall)
            .is_ok_and(|d| d >= SLEEP_JUMP_THRESHOLD);
        last_wall = now_wall;

        let now = Instant::now();
        if wall_jumped {
            if let Err(e) = ws.send(Message::Ping(Vec::new().into())) {
                return PumpExit::Closed { reason: e.to_string(), got_snapshot };
            }
            ping_sent_at = Some(now);
            pong_deadline = Some(now + SLEEP_PROBE_TIMEOUT);
        } else if let Some(deadline) = pong_deadline {
            if now >= deadline {
                return PumpExit::Closed { reason: "connection timed out".into(), got_snapshot };
            }
        } else if now.duration_since(last_rx) >= PING_IDLE_INTERVAL
            && ping_sent_at.is_none_or(|t| now.duration_since(t) >= PING_IDLE_INTERVAL)
        {
            if let Err(e) = ws.send(Message::Ping(Vec::new().into())) {
                return PumpExit::Closed { reason: e.to_string(), got_snapshot };
            }
            ping_sent_at = Some(now);
            pong_deadline = Some(now + PONG_TIMEOUT);
        }

        // 3. Use a shorter timeout while active, longer kernel sleep while idle to minimize CPU.
        let want_timeout = if now.duration_since(last_activity) < ACTIVE_WINDOW {
            ACTIVE_POLL_TIMEOUT
        } else {
            IDLE_POLL_TIMEOUT
        };
        if want_timeout != current_timeout {
            let _ = handle.set_read_timeout(Some(want_timeout));
            current_timeout = want_timeout;
        }

        // 4. Read directly from the WebSocket (including TLS framing/buffering); never peeks raw ciphertext.
        match ws.read() {
            Ok(Message::Text(text)) => {
                last_rx = Instant::now();
                last_activity = last_rx;
                ping_sent_at = None;
                pong_deadline = None;
                match serde_json::from_str::<ServerMessage>(&text) {
                    Ok(ServerMessage::Pong) => {}
                    Ok(msg) => {
                        if matches!(msg, ServerMessage::Snapshot { .. }) {
                            got_snapshot = true;
                        }
                        if events.unbounded_send(RoomEvent::Message(msg)).is_err() {
                            return PumpExit::Stopped;
                        }
                    }
                    Err(e) => eprintln!("room: unreadable message: {e}"),
                }
            }
            Ok(Message::Pong(_)) | Ok(Message::Ping(_)) => {
                last_rx = Instant::now();
                ping_sent_at = None;
                pong_deadline = None;
            }
            Ok(Message::Close(frame)) => {
                if let Some(f) = frame {
                    let code = u16::from(f.code);
                    if code == 4426 || f.reason.as_str() == "update required" {
                        return PumpExit::UpdateRequired;
                    }
                    if code == 4410 || f.reason.as_str() == "board expired" {
                        return PumpExit::Expired;
                    }
                    if code == 4403 {
                        return PumpExit::MemberRefused;
                    }
                    return PumpExit::Closed {
                        reason: format!("closed {code} {}", f.reason),
                        got_snapshot,
                    };
                }
                return PumpExit::Closed { reason: "closed".into(), got_snapshot };
            }
            Ok(_) => {
                last_rx = Instant::now();
            }
            Err(tungstenite::Error::Io(e)) if idle(&e) => {
                // Normal idle timeout; loop back to check outgoing queue and keepalive timers.
            }
            Err(e) => return PumpExit::Closed { reason: e.to_string(), got_snapshot },
        }
    }
}

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
