// Room service client: POST /rooms, share links, and the board WebSocket on its own thread.
use crate::board::{ClientMessage, Member, Op, ServerMessage};
use crate::store::SavedRoom;
use futures::channel::mpsc::UnboundedSender;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

pub enum RoomEvent {
    Open,
    Message(ServerMessage),
    Closed(String),
}

pub struct RoomLink {
    tx: Sender<String>,
    stop: Arc<AtomicBool>,
}

impl RoomLink {
    pub fn send(&self, op: &Op) {
        let msg = ClientMessage::Op { op: op.clone() };
        let _ = self.tx.send(serde_json::to_string(&msg).unwrap_or_default());
    }
}

impl Drop for RoomLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn ws_url(r: &SavedRoom) -> String {
    let service = r.service.strip_prefix("http").map(|rest| format!("ws{rest}")).unwrap_or_else(|| r.service.clone());
    format!("{service}/rooms/{}/ws?secret={}", r.id, encode(&r.secret))
}

pub fn share_link(r: &SavedRoom) -> String {
    format!("{}/rooms/{}#{}", r.service, r.id, r.secret)
}

/// `<origin>/rooms/<id>#<secret>` -> room, mirroring the TS join parser.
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
    let secret = decode(fragment);
    if host.is_empty() || !id_ok || secret.is_empty() {
        return Err(bad());
    }
    Ok(SavedRoom { id: id.into(), secret, name: "Board".into(), service: format!("{}://{host}", scheme.to_ascii_lowercase()) })
}

pub fn create_room(service: &str, name: &str) -> Result<SavedRoom, String> {
    let mut res = crate::t3::http()
        .post(&format!("{service}/rooms"))
        .send_json(serde_json::json!({ "name": name }))
        .map_err(|e| format!("Couldn't create the board ({e})"))?;
    if !res.status().is_success() {
        return Err(format!("Couldn't create the board ({})", res.status().as_u16()));
    }
    let v: serde_json::Value = res.body_mut().read_json().map_err(|e| e.to_string())?;
    let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    Ok(SavedRoom { id: field("id"), secret: field("secret"), name: field("name"), service: service.to_string() })
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn open(url: &str, timeout: Duration) -> Result<(Socket, TcpStream), String> {
    let req = url.into_client_request().map_err(|e| e.to_string())?;
    let host = req.uri().host().unwrap_or("").trim_matches(['[', ']']).to_string();
    let port = req.uri().port_u16().unwrap_or(if req.uri().scheme_str() == Some("wss") { 443 } else { 80 });
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).ok();
    let handle = stream.try_clone().map_err(|e| e.to_string())?;
    match tungstenite::client_tls(req, stream) {
        Ok((ws, _)) => Ok((ws, handle)),
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(res))) => Err(format!("HTTP {}", res.status().as_u16())),
        Err(e) => Err(e.to_string()),
    }
}

/// Opens and closes a socket, so a bad join link fails on the first screen like the TS client.
pub fn probe(r: &SavedRoom) -> Result<(), String> {
    match open(&ws_url(r), Duration::from_secs(8)) {
        Ok((mut ws, _)) => {
            let _ = ws.close(None);
            Ok(())
        }
        Err(e) if e.contains("timed out") || e.contains("os error 60") => Err("The board didn't answer. Check the link and try again.".into()),
        Err(_) => Err("That link didn't open a board. Check it and try again.".into()),
    }
}

/// Keeps a socket to the room open (reconnecting every 2 s like the TS client) and says hello on each open.
pub fn spawn(url: String, member: Member, events: UnboundedSender<RoomEvent>) -> RoomLink {
    let (tx, rx) = channel::<String>();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::Builder::new()
        .name("room".into())
        .spawn(move || run(url, member, rx, events, stopped))
        .expect("spawn room thread");
    RoomLink { tx, stop }
}

fn run(url: String, member: Member, rx: Receiver<String>, events: UnboundedSender<RoomEvent>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        let reason = match open(&url, Duration::from_secs(8)) {
            Ok((mut ws, handle)) => {
                handle.set_read_timeout(Some(Duration::from_millis(30))).ok();
                // Ops made while offline are dropped, as in the web client.
                while rx.try_recv().is_ok() {}
                let hello = serde_json::to_string(&ClientMessage::Hello { member: member.clone() }).unwrap_or_default();
                if ws.send(Message::text(hello)).is_err() || events.unbounded_send(RoomEvent::Open).is_err() {
                    return;
                }
                let reason = pump(&mut ws, &rx, &events, &stop);
                let _ = ws.close(None);
                reason
            }
            Err(e) => e,
        };
        if stop.load(Ordering::Relaxed) || events.unbounded_send(RoomEvent::Closed(reason)).is_err() {
            return;
        }
        for _ in 0..20 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn pump(ws: &mut Socket, rx: &Receiver<String>, events: &UnboundedSender<RoomEvent>, stop: &AtomicBool) -> String {
    loop {
        if stop.load(Ordering::Relaxed) {
            return "stopped".into();
        }
        loop {
            match rx.try_recv() {
                Ok(text) => {
                    if let Err(e) = ws.send(Message::text(text)) {
                        return e.to_string();
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return "stopped".into(),
            }
        }
        match ws.read() {
            Ok(Message::Text(text)) => match serde_json::from_str::<ServerMessage>(&text) {
                Ok(msg) => {
                    if events.unbounded_send(RoomEvent::Message(msg)).is_err() {
                        return "stopped".into();
                    }
                }
                Err(e) => eprintln!("room: unreadable message: {e}"),
            },
            Ok(Message::Close(frame)) => return frame.map(|f| format!("closed {} {}", u16::from(f.code), f.reason)).unwrap_or("closed".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return e.to_string(),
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
