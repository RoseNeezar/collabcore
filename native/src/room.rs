// Room service client: POST /rooms, share links, and the board WebSocket on its own thread.
use crate::board::{ClientMessage, DirectLookup, Member, Op, PROTOCOL_VERSION, PeerSignal, ServerMessage, SharingMode};
use crate::store::SavedRoom;
use futures::channel::mpsc::UnboundedSender;
use std::net::{TcpStream, ToSocketAddrs};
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

pub enum RoomEvent {
    Message(ServerMessage),
    Closed(String),
    UpdateRequired,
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

pub fn create_room(
    service: &str,
    name: &str,
    sharing_mode: SharingMode,
    direct_lookup: Option<DirectLookup>,
) -> Result<SavedRoom, String> {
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
    let mut res = crate::t3::http()
        .post(&format!("{service}/rooms"))
        .send_json(body)
        .map_err(|e| format!("Couldn't create the board ({e})"))?;
    let status = res.status().as_u16();
    if status == 429 {
        return Err("Too many boards created just now. Try again in a minute.".into());
    }
    if !res.status().is_success() {
        return Err(format!("Couldn't create the board ({status})"));
    }
    let v: serde_json::Value = res.body_mut().read_json().map_err(|e| e.to_string())?;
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

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

enum OpenErr {
    LegacyNeedsQuerySecret,
    Failed(String),
}

fn open_once(url: &str, bearer: Option<&str>, timeout: Duration) -> Result<(Socket, TcpStream), OpenErr> {
    let mut req = url.into_client_request().map_err(|e| OpenErr::Failed(e.to_string()))?;
    if let Some(secret) = bearer {
        let val = HeaderValue::from_str(&format!("Bearer {secret}")).map_err(|_| OpenErr::Failed("invalid secret".into()))?;
        req.headers_mut().insert("Authorization", val);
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
fn open(url: &str, secret: &str, timeout: Duration) -> Result<(Socket, TcpStream), String> {
    match open_once(url, Some(secret), timeout) {
        Ok(ok) => Ok(ok),
        Err(OpenErr::LegacyNeedsQuerySecret) => {
            let legacy = format!("{url}?secret={}", encode(secret));
            match open_once(&legacy, None, timeout) {
                Ok(ok) => Ok(ok),
                Err(OpenErr::Failed(e)) => Err(e),
                Err(OpenErr::LegacyNeedsQuerySecret) => Err("HTTP 403".into()),
            }
        }
        Err(OpenErr::Failed(e)) => Err(e),
    }
}

/// Opens and closes a socket, so a bad join link fails on the first screen.
pub fn probe(r: &SavedRoom) -> Result<(), String> {
    match open(&ws_url(r), &r.secret, Duration::from_secs(8)) {
        Ok((mut ws, _)) => {
            let _ = ws.close(None);
            Ok(())
        }
        Err(e) if e.contains("timed out") || e.contains("os error 60") => Err("The board didn't answer. Check the link and try again.".into()),
        Err(_) => Err("That link didn't open a board. Check it and try again.".into()),
    }
}

/// Keeps a socket to the room open with exponential backoff, edge-friendly keepalive pings, and sleep/wake recovery.
pub fn spawn(url: String, secret: String, member: Member, events: UnboundedSender<RoomEvent>) -> RoomLink {
    let (tx, rx) = channel::<String>();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let events_tx = events.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("room".into())
        .spawn(move || run(url, secret, member, rx, events_tx, stopped))
    {
        let _ = events.unbounded_send(RoomEvent::Closed(format!("couldn't start connection: {e}")));
    }
    RoomLink { tx, stop }
}

enum PumpExit {
    Closed { reason: String, got_snapshot: bool },
    UpdateRequired,
    Stopped,
}

fn run(url: String, secret: String, member: Member, rx: Receiver<String>, events: UnboundedSender<RoomEvent>, stop: Arc<AtomicBool>) {
    let mut attempt: usize = 0;
    while !stop.load(Ordering::Relaxed) {
        // Drop any stale pre-connect queued messages from rx before connecting (app.rs owns the offline op queue).
        while rx.try_recv().is_ok() {}
        let exit = match open(&url, &secret, Duration::from_secs(8)) {
            Ok((mut ws, handle)) => {
                let hello = serde_json::to_string(&ClientMessage::Hello {
                    member: member.clone(),
                    protocol_version: PROTOCOL_VERSION,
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
            Err(e) => PumpExit::Closed { reason: e, got_snapshot: false },
        };
        match exit {
            PumpExit::Stopped => return,
            PumpExit::UpdateRequired => {
                let _ = events.unbounded_send(RoomEvent::UpdateRequired);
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
