// Single content-sharing transport seam with two implementations:
//   - DirectTransport: end-to-end encrypted peer-to-peer via str0m (ICE + DTLS + SCTP DataChannel)
//     over UDP; the room is used only for tiny SDP/ICE signalling. When a network blocks that path, the same
//     encrypted packets go through the room (relay.rs), which can't read them and stores nothing.
//   - StoredTransport: client-side XChaCha20-Poly1305 encryption with a per-board key from the
//     invite fragment, stored as opaque ciphertext in the room Worker's R2 bucket.
use crate::board::{DirectLookup, MAX_FILE_BYTES, PeerSignal, SharingMode};
use crate::relay::{RELAY_AFTER, Relay, RelayRoom, is_relay};
use crate::room::send_signal_raw;
use crate::store::{SavedRoom, sha256_hex};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{AeadInOut, Generate, KeyInit};
use chacha20poly1305::{Key, Tag, XChaCha20Poly1305, XNonce};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpOffer};
use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive, Transmit};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, RtcConfig};

const ENVELOPE_VERSION: u8 = 1;
const ENVELOPE_AAD: &[u8] = b"collabcore-content-v1";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const ENVELOPE_OVERHEAD: usize = 1 + NONCE_LEN + TAG_LEN;

const DIRECT_MSG_OK: u8 = 1;
const DIRECT_MSG_ERR: u8 = 0;
const DIRECT_MSG_ACK: u8 = 6;
const DIRECT_CHUNK_BYTES: usize = 32 * 1024;
/// How much the owner's machine keeps on its way at once. The receiver's window has the same size.
const DIRECT_IN_FLIGHT_BYTES: usize = 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
/// A transfer may take long on a slow network, but not stand still.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// What a teammate sees for a shared context item — computed through the transport seam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchAvailability {
    Ready,
    Fetching,
    Available,
    Unavailable(String),
}

#[derive(Clone, Debug)]
pub struct FetchRequest {
    pub item_id: String,
    pub owner_id: String,
    pub owner_name: String,
    pub expected_size: u64,
    pub expected_hash: String,
    pub max_bytes: u64,
}

const DEFAULT_LOOKUP_SERVER: &str = "stun.l.google.com:19302";

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectTransferInfo {
    pub use_stun: bool,
    pub lookup_server: Option<String>,
    pub stun_succeeded: bool,
    pub local_candidates: Vec<String>,
    pub remote_candidates: Vec<String>,
    pub connected: bool,
    pub connected_via: Option<String>,
}

/// The single transport seam shared by app.rs and ui.rs.
pub trait ContentTransport: Send + Sync {
    fn publish(&self, item_id: &str, plaintext: &[u8]) -> Result<(), String>;
    fn unpublish(&self, item_id: &str) -> Result<(), String>;
    fn fetch_raw(&self, req: &FetchRequest) -> Result<Vec<u8>, String>;
    fn unavailable_reason(&self, owner_name: &str, owner_online: bool) -> Option<String>;
    fn handle_signal(
        &self,
        _from: &str,
        _transfer_id: &str,
        _item_id: &str,
        _signal: PeerSignal,
        _resolve_item: Box<dyn FnOnce() -> Option<Vec<u8>> + Send>,
    ) {
    }
    #[cfg_attr(not(feature = "automation"), allow(dead_code))]
    fn last_direct_transfer(&self) -> Option<DirectTransferInfo> {
        None
    }
}

/// Fetches content through `transport` and strictly verifies size + SHA-256 before returning.
pub fn fetch_verified(transport: &dyn ContentTransport, req: &FetchRequest) -> Result<Vec<u8>, String> {
    let bytes = transport.fetch_raw(req)?;
    verify_content(&bytes, req.expected_size, &req.expected_hash)?;
    Ok(bytes)
}

pub fn verify_content(bytes: &[u8], expected_size: u64, expected_hash: &str) -> Result<(), String> {
    if bytes.len() as u64 != expected_size {
        return Err("The shared item wasn't the expected size, so it was discarded.".into());
    }
    let actual = sha256_hex(bytes);
    if actual != expected_hash {
        return Err("The shared item didn't match what was sent, so it was discarded.".into());
    }
    Ok(())
}

/// Generates a random 256-bit board encryption key encoded as 43 base64url chars (no padding).
pub fn generate_board_key() -> String {
    let key = Key::generate();
    URL_SAFE_NO_PAD.encode(key.as_slice())
}

pub fn encrypt_payload(key_b64: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let key_bytes = URL_SAFE_NO_PAD
        .decode(key_b64)
        .map_err(|_| "This board's invite link is invalid. Ask for a fresh invite link.".to_string())?;
    if key_bytes.len() != 32 {
        return Err("This board's invite link is invalid. Ask for a fresh invite link.".into());
    }
    let cipher = XChaCha20Poly1305::new_from_slice(&key_bytes)
        .map_err(|_| "This board's invite link is invalid. Ask for a fresh invite link.".to_string())?;
    let nonce = XNonce::generate();
    let mut out = Vec::with_capacity(ENVELOPE_OVERHEAD + plaintext.len());
    out.push(ENVELOPE_VERSION);
    out.extend_from_slice(nonce.as_slice());
    out.extend_from_slice(plaintext);
    let tag = cipher
        .encrypt_inout_detached(&nonce, ENVELOPE_AAD, (&mut out[1 + NONCE_LEN..]).into())
        .map_err(|_| "Couldn't prepare the shared item.".to_string())?;
    out.extend_from_slice(tag.as_slice());
    Ok(out)
}

pub fn decrypt_payload(key_b64: &str, blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < ENVELOPE_OVERHEAD || blob[0] != ENVELOPE_VERSION {
        return Err("Couldn't open the shared item.".into());
    }
    let key_bytes = URL_SAFE_NO_PAD
        .decode(key_b64)
        .map_err(|_| "This board's invite link is invalid. Ask for a fresh invite link.".to_string())?;
    if key_bytes.len() != 32 {
        return Err("This board's invite link is invalid. Ask for a fresh invite link.".into());
    }
    let cipher = XChaCha20Poly1305::new_from_slice(&key_bytes)
        .map_err(|_| "This board's invite link is invalid. Ask for a fresh invite link.".to_string())?;
    let nonce = XNonce::try_from(&blob[1..1 + NONCE_LEN]).map_err(|_| "Couldn't open the shared item.".to_string())?;
    let tag_start = blob.len() - TAG_LEN;
    let tag = Tag::try_from(&blob[tag_start..]).map_err(|_| "Couldn't open the shared item.".to_string())?;
    let mut plain = blob[1 + NONCE_LEN..tag_start].to_vec();
    cipher
        .decrypt_inout_detached(&nonce, ENVELOPE_AAD, (&mut plain[..]).into(), &tag)
        .map_err(|_| "Couldn't unlock the shared item. Ask for a fresh invite link.".to_string())?;
    Ok(plain)
}

/// Builds the single `ContentTransport` implementation for the active board's sharing mode.
pub fn transport_for_mode(
    mode: SharingMode,
    direct_lookup: Option<&DirectLookup>,
    room: &SavedRoom,
    member_id: &str,
    signal_tx: Option<Sender<String>>,
) -> Option<Arc<dyn ContentTransport>> {
    match mode {
        SharingMode::None => None,
        SharingMode::Stored => Some(Arc::new(StoredTransport {
            service: room.service.trim_end_matches('/').to_string(),
            room_id: room.id.clone(),
            secret: room.secret.clone(),
            member_id: member_id.to_string(),
            sharing_key: room.sharing_key.clone(),
        })),
        SharingMode::Direct => {
            let tx = signal_tx?;
            let is_loopback = is_loopback_service(&room.service);
            let lookup_server = match direct_lookup.unwrap_or(&DirectLookup::Default) {
                DirectLookup::None => None,
                DirectLookup::Custom { server } => Some(server.clone()),
                DirectLookup::Default => {
                    if !is_loopback && std::env::var_os("COLLABCORE_DISABLE_STUN").is_none() {
                        Some(DEFAULT_LOOKUP_SERVER.to_string())
                    } else {
                        None
                    }
                }
            };
            // "Same network only" means no server at all.
            let relay = (direct_lookup != Some(&DirectLookup::None)).then(|| RelayRoom {
                service: room.service.clone(),
                room_id: room.id.clone(),
                secret: room.secret.clone(),
            });
            Some(Arc::new(DirectTransport {
                signal_tx: tx,
                sessions: Arc::new(Mutex::new(HashMap::new())),
                lookup_server,
                relay,
                last_transfer: Arc::new(Mutex::new(None)),
            }))
        }
    }
}

fn is_loopback_service(service: &str) -> bool {
    let rest = service.split_once("://").map(|(_, r)| r).unwrap_or(service);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    host == "127.0.0.1" || host == "localhost" || host == "::1"
}

// ---------------------------------------------------------------------------
// Stored mode transport (XChaCha20-Poly1305 client-side encryption + Worker R2)
// ---------------------------------------------------------------------------

struct StoredTransport {
    service: String,
    room_id: String,
    secret: String,
    member_id: String,
    sharing_key: Option<String>,
}

impl StoredTransport {
    fn http(&self) -> ureq::Agent {
        ureq::Agent::config_builder()
            .tls_config(crate::t3::system_tls())
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into()
    }

    fn content_url(&self, item_id: &str) -> String {
        format!("{}/rooms/{}/content/{}", self.service, self.room_id, item_id)
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.secret)
    }
}

impl ContentTransport for StoredTransport {
    fn publish(&self, item_id: &str, plaintext: &[u8]) -> Result<(), String> {
        let Some(key) = self.sharing_key.as_deref() else {
            return Err("Ask for a new invite link to share items on this board.".into());
        };
        let blob = encrypt_payload(key, plaintext)?;
        let mut res = self
            .http()
            .put(&self.content_url(item_id))
            .header("Authorization", &self.auth_header())
            .header("X-Member-Id", &self.member_id)
            .header("Content-Type", "application/octet-stream")
            .send(&blob[..])
            .map_err(|e| format!("Couldn't upload shared item ({e})"))?;
        let status = res.status().as_u16();
        if !res.status().is_success() {
            if let Ok(text) = res.body_mut().read_to_string() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(msg) = v.get("message").and_then(|x| x.as_str()) {
                        if !msg.trim().is_empty() {
                            return Err(msg.to_string());
                        }
                    }
                }
            }
            if status == 413 {
                return Err("Storage limit reached. Unshare older files to make room.".into());
            }
            return Err(format!("Couldn't save the shared item (error {status})"));
        }
        Ok(())
    }

    fn unpublish(&self, item_id: &str) -> Result<(), String> {
        let res = self
            .http()
            .delete(&self.content_url(item_id))
            .header("Authorization", &self.auth_header())
            .header("X-Member-Id", &self.member_id)
            .call()
            .map_err(|e| format!("Couldn't remove stored copy ({e})"))?;
        if !res.status().is_success() && res.status().as_u16() != 404 {
            return Err(format!("Couldn't remove the stored copy (error {})", res.status().as_u16()));
        }
        Ok(())
    }

    fn fetch_raw(&self, req: &FetchRequest) -> Result<Vec<u8>, String> {
        let Some(key) = self.sharing_key.as_deref() else {
            return Err("Ask for a new invite link to get shared items.".into());
        };
        let mut res = self
            .http()
            .get(&self.content_url(&req.item_id))
            .header("Authorization", &self.auth_header())
            .header("X-Member-Id", &self.member_id)
            .call()
            .map_err(|e| format!("Couldn't download shared item ({e})"))?;
        if res.status().as_u16() == 404 {
            return Err("This item is no longer available.".into());
        }
        if !res.status().is_success() {
            return Err(format!("Couldn't get the shared item (error {})", res.status().as_u16()));
        }
        let max_blob = (req.max_bytes.min(MAX_FILE_BYTES) as usize).saturating_add(ENVELOPE_OVERHEAD);
        let blob = res
            .body_mut()
            .with_config()
            .limit(max_blob as u64)
            .read_to_vec()
            .map_err(|e| format!("Couldn't read downloaded item ({e})"))?;
        decrypt_payload(key, &blob)
    }

    fn unavailable_reason(&self, _owner_name: &str, _owner_online: bool) -> Option<String> {
        if self.sharing_key.is_none() {
            Some("Ask for a new invite link to get shared items.".into())
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Direct mode transport (str0m 0.26.0 ICE + DTLS + SCTP DataChannel, through the room when a network blocks UDP)
// ---------------------------------------------------------------------------

struct DirectTransport {
    signal_tx: Sender<String>,
    sessions: Arc<Mutex<HashMap<String, Sender<PeerSignal>>>>,
    lookup_server: Option<String>,
    relay: Option<RelayRoom>,
    last_transfer: Arc<Mutex<Option<DirectTransferInfo>>>,
}

struct SessionCleanup {
    sessions: Arc<Mutex<HashMap<String, Sender<PeerSignal>>>>,
    transfer_id: String,
}

impl Drop for SessionCleanup {
    fn drop(&mut self) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.transfer_id);
    }
}

impl ContentTransport for DirectTransport {
    fn publish(&self, _item_id: &str, _plaintext: &[u8]) -> Result<(), String> {
        // Direct mode never uploads or stores content on any server.
        Ok(())
    }

    fn unpublish(&self, _item_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn fetch_raw(&self, req: &FetchRequest) -> Result<Vec<u8>, String> {
        let transfer_id = uuid::Uuid::new_v4().simple().to_string();
        let (tx, rx) = channel::<PeerSignal>();
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(transfer_id.clone(), tx);
        let _guard = SessionCleanup {
            sessions: self.sessions.clone(),
            transfer_id: transfer_id.clone(),
        };
        let (res, info) = direct_fetch_str0m(req, &transfer_id, &self.signal_tx, rx, self.lookup_server.as_deref(), self.relay.as_ref());
        *self.last_transfer.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
        res
    }

    fn last_direct_transfer(&self) -> Option<DirectTransferInfo> {
        self.last_transfer.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn unavailable_reason(&self, owner_name: &str, owner_online: bool) -> Option<String> {
        if !owner_online {
            Some(format!("{owner_name} is offline. You can get this when they are back."))
        } else {
            None
        }
    }

    fn handle_signal(
        &self,
        from: &str,
        transfer_id: &str,
        item_id: &str,
        signal: PeerSignal,
        resolve_item: Box<dyn FnOnce() -> Option<Vec<u8>> + Send>,
    ) {
        if let Some(tx) = self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(transfer_id).cloned() {
            let _ = tx.send(signal);
            return;
        }
        let PeerSignal::Offer { sdp } = signal else {
            return;
        };
        let (tx, rx) = channel::<PeerSignal>();
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(transfer_id.to_string(), tx);
        let sessions = self.sessions.clone();
        let signal_tx = self.signal_tx.clone();
        let from = from.to_string();
        let transfer_id = transfer_id.to_string();
        let item_id = item_id.to_string();
        let lookup_server = self.lookup_server.clone();
        let relay = self.relay.clone();
        let _ = std::thread::Builder::new().name("direct-send".into()).spawn(move || {
            let _guard = SessionCleanup {
                sessions,
                transfer_id: transfer_id.clone(),
            };
            // Resolve local file/text bytes off the main UI thread.
            let Some(payload) = resolve_item() else {
                send_signal_raw(
                    &signal_tx,
                    &from,
                    &transfer_id,
                    &item_id,
                    PeerSignal::Reject {
                        reason: "This item is no longer shared.".into(),
                    },
                );
                return;
            };
            if let Err(err) = direct_respond_str0m(
                &from,
                &transfer_id,
                &item_id,
                &sdp,
                payload,
                &signal_tx,
                rx,
                lookup_server.as_deref(),
                relay.as_ref(),
            ) {
                eprintln!("direct send failed ({transfer_id}): {err}");
            }
        });
    }
}

struct IceSocket {
    sock: UdpSocket,
    loopback: SocketAddr,
    lan: Option<SocketAddr>,
    srflx: Option<SocketAddr>,
    relay: Option<Relay>,
}

/// Tests play a network that drops every direct packet.
fn direct_blocked() -> bool {
    cfg!(feature = "automation") && std::env::var_os("COLLABCORE_BLOCK_DIRECT").is_some()
}

impl IceSocket {
    fn bind(lookup_server: Option<&str>) -> Result<Self, String> {
        let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)))
            .map_err(|e| format!("Couldn't open a direct connection ({e})"))?;
        let port = sock.local_addr().map_err(|e| e.to_string())?.port();
        let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        let lan = discover_lan_ipv4().map(|ip| SocketAddr::new(IpAddr::V4(ip), port));
        let srflx = lookup_server.and_then(|server| stun_mapped_addr(&sock, server));
        Ok(Self { sock, loopback, lan, srflx, relay: None })
    }

    /// Opens the path through the room and tells the teammate about it.
    fn add_relay(&mut self, rtc: &mut str0m::Rtc, relay: Relay, tell: impl FnOnce(PeerSignal)) {
        if let Ok(c) = Candidate::relayed(relay.own, self.loopback, Protocol::Udp) {
            tell(PeerSignal::Candidate { candidate: c.to_sdp_string() });
            rtc.add_local_candidate(c);
            self.relay = Some(relay);
        }
    }

    fn send(&self, tx: &Transmit) {
        if is_relay(tx.source) || is_relay(tx.destination) {
            if let Some(relay) = self.relay.as_ref().filter(|r| tx.source == r.own && tx.destination == r.peer) {
                relay.send(&tx.contents);
            }
        } else if !direct_blocked() {
            let _ = self.sock.send_to(&tx.contents, tx.destination);
        }
    }

    /// The next packet (length, from, to), or nothing within `wait`.
    fn recv(&self, buf: &mut [u8], wait: Duration) -> std::io::Result<Option<(usize, SocketAddr, SocketAddr)>> {
        let mut wait = wait.clamp(Duration::from_millis(1), Duration::from_millis(15));
        if let Some(relay) = &self.relay {
            if let Some(p) = relay.recv().filter(|p| p.len() <= buf.len()) {
                buf[..p.len()].copy_from_slice(&p);
                return Ok(Some((p.len(), relay.peer, relay.own)));
            }
            wait = wait.min(Duration::from_millis(2));
        }
        let _ = self.sock.set_read_timeout(Some(wait));
        match self.sock.recv_from(buf) {
            Ok(_) if direct_blocked() => Ok(None),
            Ok((n, source)) => Ok(Some((n, source, self.destination_for(source)))),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn add_local_candidates(&self, rtc: &mut str0m::Rtc) -> Result<(), String> {
        if let Ok(c) = Candidate::host(self.loopback, Protocol::Udp) {
            rtc.add_local_candidate(c);
        }
        if let Some(lan) = self.lan {
            if let Ok(c) = Candidate::host(lan, Protocol::Udp) {
                rtc.add_local_candidate(c);
            }
        }
        if let Some(srflx) = self.srflx {
            let base = self.lan.unwrap_or(self.loopback);
            if let Ok(c) = Candidate::server_reflexive(srflx, base, Protocol::Udp) {
                rtc.add_local_candidate(c);
            }
        }
        Ok(())
    }

    fn destination_for(&self, source: SocketAddr) -> SocketAddr {
        if source.ip().is_loopback() {
            self.loopback
        } else {
            self.lan.unwrap_or(self.loopback)
        }
    }
}

fn discover_lan_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect("192.0.2.1:80").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Minimal RFC 5389 STUN Binding Request on `sock` (anonymous 20-byte header, zero user info).
fn stun_mapped_addr(sock: &UdpSocket, server: &str) -> Option<SocketAddr> {
    let dest = server.to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
    let mut req = [0u8; 20];
    req[0] = 0x00;
    req[1] = 0x01; // Binding Request
    req[4..8].copy_from_slice(&0x2112_A442u32.to_be_bytes()); // magic cookie
    let tx = uuid::Uuid::new_v4();
    req[8..20].copy_from_slice(&tx.as_bytes()[..12]);

    let _ = sock.set_read_timeout(Some(Duration::from_millis(450)));
    sock.send_to(&req, dest).ok()?;
    let mut buf = [0u8; 256];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    if n < 20 || buf[0] != 0x01 || buf[1] != 0x01 || buf[8..20] != req[8..20] {
        return None;
    }
    let mut i = 20;
    while i + 4 <= n {
        let attr_type = u16::from_be_bytes([buf[i], buf[i + 1]]);
        let attr_len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        i += 4;
        if i + attr_len > n {
            break;
        }
        // XOR-MAPPED-ADDRESS (0x0020) IPv4 (family 0x01)
        if attr_type == 0x0020 && attr_len >= 8 && buf[i + 1] == 0x01 {
            let port = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) ^ 0x2112;
            let ip = Ipv4Addr::new(
                buf[i + 4] ^ 0x21,
                buf[i + 5] ^ 0x12,
                buf[i + 6] ^ 0xA4,
                buf[i + 7] ^ 0x42,
            );
            return Some(SocketAddr::new(IpAddr::V4(ip), port));
        }
        // MAPPED-ADDRESS (0x0001) IPv4 fallback
        if attr_type == 0x0001 && attr_len >= 8 && buf[i + 1] == 0x01 {
            let port = u16::from_be_bytes([buf[i + 2], buf[i + 3]]);
            let ip = Ipv4Addr::new(buf[i + 4], buf[i + 5], buf[i + 6], buf[i + 7]);
            return Some(SocketAddr::new(IpAddr::V4(ip), port));
        }
        i += (attr_len + 3) & !3;
    }
    None
}

fn parse_sdp_candidates(sdp: &str) -> Vec<(SocketAddr, String)> {
    let mut out = Vec::new();
    for line in sdp.lines() {
        let trimmed = line.trim();
        let body = trimmed
            .strip_prefix("a=candidate:")
            .or_else(|| trimmed.strip_prefix("candidate:"));
        let Some(body) = body else { continue };
        let parts: Vec<&str> = body.split_whitespace().collect();
        if parts.len() < 8 {
            continue;
        }
        let Ok(ip) = parts[4].parse::<IpAddr>() else { continue };
        let Ok(port) = parts[5].parse::<u16>() else { continue };
        let Some(typ_pos) = parts.iter().position(|&p| p == "typ") else { continue };
        let Some(&typ) = parts.get(typ_pos + 1) else { continue };
        let label = if typ == "host" {
            if ip.is_loopback() {
                "host (loopback)".to_string()
            } else {
                "host (lan)".to_string()
            }
        } else {
            typ.to_string()
        };
        out.push((SocketAddr::new(ip, port), label));
    }
    out
}

fn direct_fetch_str0m(
    req: &FetchRequest,
    transfer_id: &str,
    signal_tx: &Sender<String>,
    signal_rx: Receiver<PeerSignal>,
    lookup_server: Option<&str>,
    mut relay: Option<&RelayRoom>,
) -> (Result<Vec<u8>, String>, DirectTransferInfo) {
    let mut info = DirectTransferInfo {
        use_stun: lookup_server.is_some(),
        lookup_server: lookup_server.map(String::from),
        stun_succeeded: false,
        local_candidates: Vec::new(),
        remote_candidates: Vec::new(),
        connected: false,
        connected_via: None,
    };
    let mut ice = match IceSocket::bind(lookup_server) {
        Ok(i) => i,
        Err(e) => return (Err(e), info),
    };
    info.stun_succeeded = ice.srflx.is_some();
    info.local_candidates.push("host (loopback)".into());
    if ice.lan.is_some() {
        info.local_candidates.push("host (lan)".into());
    }
    if ice.srflx.is_some() {
        info.local_candidates.push("srflx".into());
    }
    let mut rtc = RtcConfig::new().build(Instant::now());
    if let Err(e) = ice.add_local_candidates(&mut rtc) {
        return (Err(e), info);
    }

    let mut sdp = rtc.sdp_api();
    let cid = sdp.add_channel("content".into());
    let Some((offer, pending)) = sdp.apply() else {
        return (Err("Couldn't start direct connection".into()), info);
    };
    let mut pending = Some(pending);

    send_signal_raw(
        signal_tx,
        &req.owner_id,
        transfer_id,
        &req.item_id,
        PeerSignal::Offer {
            sdp: offer.to_sdp_string(),
        },
    );

    let relay_at = Instant::now() + RELAY_AFTER;
    let connect_deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut transfer_deadline = Instant::now() + STALL_TIMEOUT;
    let mut connected = false;
    let mut expected_len: Option<usize> = None;
    let mut received: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 4096];
    let mut remote_cand_map: HashMap<SocketAddr, String> = HashMap::new();
    let mut last_recv_source: Option<SocketAddr> = None;
    let mut active_peer: Option<SocketAddr> = None;

    let finalize = |res: Result<Vec<u8>, String>,
                    mut info: DirectTransferInfo,
                    connected: bool,
                    active_peer: Option<SocketAddr>,
                    remote_cand_map: &HashMap<SocketAddr, String>| {
        info.connected = connected;
        info.connected_via = active_peer.map(|addr| {
            remote_cand_map.get(&addr).cloned().unwrap_or_else(|| {
                if addr.ip().is_loopback() {
                    "prflx (loopback)".into()
                } else {
                    "prflx".into()
                }
            })
        });
        (res, info)
    };

    loop {
        let now = Instant::now();
        if !connected && now >= relay_at {
            if let Some(room) = relay.take() {
                info.local_candidates.push("relay".into());
                ice.add_relay(&mut rtc, Relay::start(room, transfer_id, true), |signal| {
                    send_signal_raw(signal_tx, &req.owner_id, transfer_id, &req.item_id, signal)
                });
            }
        }
        if !connected && now >= connect_deadline {
            return finalize(
                Err(format!("Couldn't connect to {}'s machine. A network may be blocking it.", req.owner_name)),
                info,
                connected,
                active_peer,
                &remote_cand_map,
            );
        }
        if now >= transfer_deadline {
            return finalize(
                Err(format!("Direct transfer from {} timed out.", req.owner_name)),
                info,
                connected,
                active_peer,
                &remote_cand_map,
            );
        }

        // Process any incoming signalling messages from the owner.
        while let Ok(sig) = signal_rx.try_recv() {
            match sig {
                PeerSignal::Answer { sdp } => {
                    for (addr, label) in parse_sdp_candidates(&sdp) {
                        remote_cand_map.insert(addr, label.clone());
                        if !info.remote_candidates.contains(&label) {
                            info.remote_candidates.push(label);
                        }
                    }
                    if let Some(p) = pending.take() {
                        let ans = match SdpAnswer::from_sdp_string(&sdp) {
                            Ok(a) => a,
                            Err(_) => {
                                return finalize(
                                    Err("Couldn't establish a direct connection.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                        };
                        if rtc.sdp_api().accept_answer(p, ans).is_err() {
                            return finalize(
                                Err("Couldn't establish a direct connection.".into()),
                                info,
                                connected,
                                active_peer,
                                &remote_cand_map,
                            );
                        }
                    }
                }
                PeerSignal::Candidate { candidate } => {
                    for (addr, label) in parse_sdp_candidates(&candidate) {
                        remote_cand_map.insert(addr, label.clone());
                        if !info.remote_candidates.contains(&label) {
                            info.remote_candidates.push(label);
                        }
                    }
                    if let Ok(c) = Candidate::from_sdp_string(&candidate) {
                        rtc.add_remote_candidate(c);
                    }
                }
                PeerSignal::Reject { reason } => {
                    return finalize(Err(reason), info, connected, active_peer, &remote_cand_map);
                }
                PeerSignal::Offer { .. } => {}
            }
        }

        // Drain all str0m outputs until Output::Timeout.
        let timeout = loop {
            let out = match rtc.poll_output() {
                Ok(o) => o,
                Err(e) => {
                    return finalize(
                        Err(format!("Direct connection failed ({e})")),
                        info,
                        connected,
                        active_peer,
                        &remote_cand_map,
                    );
                }
            };
            match out {
                Output::Transmit(tx) => {
                    if connected && active_peer.is_none() {
                        active_peer = Some(tx.destination);
                    }
                    ice.send(&tx);
                }
                Output::Event(ev) => match ev {
                    Event::ChannelOpen(_, _) => {
                        connected = true;
                        if let Some(src) = last_recv_source {
                            active_peer = Some(src);
                        }
                    }
                    Event::ChannelData(cd) => {
                        connected = true;
                        if let Some(src) = last_recv_source {
                            active_peer = Some(src);
                        }
                        if expected_len.is_none() {
                            if cd.data.is_empty() {
                                return finalize(
                                    Err("The direct transfer was incomplete.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                            if cd.data[0] == DIRECT_MSG_ERR {
                                let msg = String::from_utf8_lossy(&cd.data[1..]).to_string();
                                return finalize(
                                    Err(if msg.is_empty() {
                                        "Owner could not send the item.".into()
                                    } else {
                                        msg
                                    }),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                            if cd.data[0] != DIRECT_MSG_OK || cd.data.len() != 9 {
                                return finalize(
                                    Err("The direct transfer couldn't be read.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                            let Ok(len_bytes): Result<[u8; 8], _> = cd.data[1..9].try_into() else {
                                return finalize(
                                    Err("The direct transfer couldn't be read.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            };
                            let len = u64::from_be_bytes(len_bytes);
                            if len > req.max_bytes || len > MAX_FILE_BYTES {
                                return finalize(
                                    Err("Shared item exceeds size limit.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                            expected_len = Some(len as usize);
                            received = Vec::with_capacity(len as usize);
                            if len == 0 {
                                send_ack_and_flush(&mut rtc, cid, &ice);
                                return finalize(Ok(received), info, connected, active_peer, &remote_cand_map);
                            }
                        } else if let Some(target) = expected_len {
                            if received.len().saturating_add(cd.data.len()) > target {
                                return finalize(
                                    Err("The shared item was larger than expected, so it was discarded.".into()),
                                    info,
                                    connected,
                                    active_peer,
                                    &remote_cand_map,
                                );
                            }
                            received.extend_from_slice(&cd.data);
                            transfer_deadline = Instant::now() + STALL_TIMEOUT;
                            if received.len() == target {
                                send_ack_and_flush(&mut rtc, cid, &ice);
                                return finalize(Ok(received), info, connected, active_peer, &remote_cand_map);
                            }
                        }
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Connected | IceConnectionState::Completed) => {
                        connected = true;
                        if let Some(src) = last_recv_source {
                            active_peer = Some(src);
                        }
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        return finalize(
                            Err(format!("The connection to {}'s machine dropped.", req.owner_name)),
                            info,
                            connected,
                            active_peer,
                            &remote_cand_map,
                        );
                    }
                    _ => {}
                },
                Output::Timeout(t) => break t,
            }
        };

        let input = match ice.recv(&mut buf, timeout.saturating_duration_since(Instant::now())) {
            Ok(Some((n, source, dst))) => {
                last_recv_source = Some(source);
                match Receive::new(Protocol::Udp, source, dst, &buf[..n]) {
                    Ok(r) => Input::Receive(Instant::now(), r),
                    Err(_) => Input::Timeout(Instant::now()),
                }
            }
            Ok(None) => Input::Timeout(Instant::now()),
            Err(e) => {
                return finalize(
                    Err(format!("Direct connection read failed ({e})")),
                    info,
                    connected,
                    active_peer,
                    &remote_cand_map,
                );
            }
        };
        if let Err(e) = rtc.handle_input(input) {
            return finalize(
                Err(format!("Direct connection failed ({e})")),
                info,
                connected,
                active_peer,
                &remote_cand_map,
            );
        }
    }
}

fn send_ack_and_flush(rtc: &mut str0m::Rtc, cid: ChannelId, ice: &IceSocket) {
    if let Some(mut ch) = rtc.channel(cid) {
        let _ = ch.write(true, &[DIRECT_MSG_ACK]);
    }
    let _ = rtc.handle_input(Input::Timeout(Instant::now()));
    while let Ok(out) = rtc.poll_output() {
        match out {
            Output::Transmit(tx) => {
                ice.send(&tx);
            }
            Output::Timeout(_) => break,
            Output::Event(_) => {}
        }
    }
}

fn direct_respond_str0m(
    to: &str,
    transfer_id: &str,
    item_id: &str,
    offer_sdp: &str,
    payload: Vec<u8>,
    signal_tx: &Sender<String>,
    signal_rx: Receiver<PeerSignal>,
    lookup_server: Option<&str>,
    mut relay: Option<&RelayRoom>,
) -> Result<(), String> {
    let mut ice = IceSocket::bind(lookup_server)?;
    let mut rtc = RtcConfig::new().set_sctp_max_buffered_amount(DIRECT_IN_FLIGHT_BYTES).build(Instant::now());
    ice.add_local_candidates(&mut rtc)?;

    let offer = SdpOffer::from_sdp_string(offer_sdp).map_err(|e| e.to_string())?;
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| e.to_string())?;
    send_signal_raw(
        signal_tx,
        to,
        transfer_id,
        item_id,
        PeerSignal::Answer {
            sdp: answer.to_sdp_string(),
        },
    );

    let connect_deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut transfer_deadline = Instant::now() + STALL_TIMEOUT;
    let mut connected = false;
    let mut channel_id: Option<ChannelId> = None;
    let mut header_sent = false;
    let mut offset = 0usize;
    let mut done_at: Option<Instant> = None;
    let mut buf = vec![0u8; 4096];

    loop {
        let now = Instant::now();
        if !connected && now >= connect_deadline {
            return Err("direct responder connect timeout".into());
        }
        if now >= transfer_deadline {
            return Err("direct responder transfer timeout".into());
        }
        if let Some(t) = done_at {
            if now.duration_since(t) >= Duration::from_secs(2) {
                return Ok(());
            }
        }

        while let Ok(sig) = signal_rx.try_recv() {
            if let PeerSignal::Candidate { candidate } = sig {
                if let Ok(c) = Candidate::from_sdp_string(&candidate) {
                    // The teammate's direct path is blocked: meet them in the room.
                    if let Some(room) = relay.take_if(|_| is_relay(c.addr())) {
                        ice.add_relay(&mut rtc, Relay::start(room, transfer_id, false), |signal| {
                            send_signal_raw(signal_tx, to, transfer_id, item_id, signal)
                        });
                    }
                    rtc.add_remote_candidate(c);
                }
            }
        }

        // Write header + next chunks when channel is open and buffer has room.
        if let Some(cid) = channel_id {
            if let Some(mut ch) = rtc.channel(cid) {
                if !header_sent {
                    let mut hdr = [0u8; 9];
                    hdr[0] = DIRECT_MSG_OK;
                    hdr[1..9].copy_from_slice(&(payload.len() as u64).to_be_bytes());
                    if matches!(ch.write(true, &hdr), Ok(true)) {
                        header_sent = true;
                    }
                }
                while header_sent && offset < payload.len() {
                    let end = (offset + DIRECT_CHUNK_BYTES).min(payload.len());
                    // Ok(false): the send buffer is full and nothing was taken.
                    if matches!(ch.write(true, &payload[offset..end]), Ok(true)) {
                        offset = end;
                        transfer_deadline = Instant::now() + STALL_TIMEOUT;
                    } else {
                        break;
                    }
                }
                if header_sent && offset >= payload.len() && ch.buffered_amount() == 0 && done_at.is_none() {
                    done_at = Some(Instant::now());
                }
            }
        }

        let timeout = loop {
            match rtc.poll_output().map_err(|e| e.to_string())? {
                Output::Transmit(tx) => {
                    ice.send(&tx);
                }
                Output::Event(ev) => match ev {
                    Event::ChannelOpen(cid, _) => {
                        connected = true;
                        channel_id = Some(cid);
                    }
                    Event::ChannelData(cd) => {
                        if cd.data.first() == Some(&DIRECT_MSG_ACK) && offset >= payload.len() {
                            return Ok(());
                        }
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Connected | IceConnectionState::Completed) => {
                        connected = true;
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        return if offset >= payload.len() {
                            Ok(())
                        } else {
                            Err("peer disconnected".into())
                        };
                    }
                    _ => {}
                },
                Output::Timeout(t) => break t,
            }
        };

        let input = match ice.recv(&mut buf, timeout.saturating_duration_since(Instant::now())) {
            Ok(Some((n, source, dst))) => {
                match Receive::new(Protocol::Udp, source, dst, &buf[..n]) {
                    Ok(r) => Input::Receive(Instant::now(), r),
                    Err(_) => Input::Timeout(Instant::now()),
                }
            }
            Ok(None) => Input::Timeout(Instant::now()),
            Err(e) => return Err(e.to_string()),
        };
        rtc.handle_input(input).map_err(|e| e.to_string())?;
    }
}
