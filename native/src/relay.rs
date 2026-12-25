//! The fallback for networks that block the direct path. The same encrypted packets that go straight between two
//! machines travel through a second WebSocket to the room, which hands them to the other machine. Only the two machines
//! have the keys, and the room keeps nothing.
use crate::room::{Socket, open_relay};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel};
use std::time::Duration;
use tungstenite::Message;

/// How long the direct path gets before the packets may also go through the room.
pub const RELAY_AFTER: Duration = Duration::from_secs(3);
/// Packets waiting for the socket. More are dropped, as a busy network would do, so the sender slows down.
const QUEUE: usize = 256;
const MAX_BATCH_BYTES: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(2);

/// Stand-in addresses (RFC 5737, never real ones) for the two ends, so the connection code can treat the room as one more path.
const FETCHER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 3478);
const OWNER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2)), 3478);

pub fn is_relay(addr: SocketAddr) -> bool {
    addr == FETCHER || addr == OWNER
}

/// Which room to go through.
#[derive(Clone)]
pub struct RelayRoom {
    pub service: String,
    pub room_id: String,
    pub secret: String,
}

pub struct Relay {
    pub own: SocketAddr,
    pub peer: SocketAddr,
    out: SyncSender<Vec<u8>>,
    packets: Receiver<Vec<u8>>,
}

impl Relay {
    /// Connects in the background. Packets sent before the other side is there get lost; the connection code repeats them.
    pub fn start(room: &RelayRoom, transfer_id: &str, fetcher: bool) -> Self {
        let (out, out_rx) = sync_channel::<Vec<u8>>(QUEUE);
        let (in_tx, packets) = channel::<Vec<u8>>();
        let (room, id) = (room.clone(), transfer_id.to_string());
        let _ = std::thread::Builder::new().name("relay".into()).spawn(move || match open_relay(&room.service, &room.room_id, &room.secret, &id) {
            Ok((ws, handle)) => pump(ws, &handle, &out_rx, &in_tx),
            Err(e) => eprintln!("relay ({id}): {e}"),
        });
        let (own, peer) = if fetcher { (FETCHER, OWNER) } else { (OWNER, FETCHER) };
        Self { own, peer, out, packets }
    }

    pub fn send(&self, packet: &[u8]) {
        let _ = self.out.try_send(packet.to_vec());
    }

    pub fn recv(&self) -> Option<Vec<u8>> {
        self.packets.try_recv().ok()
    }
}

/// Runs until the transfer drops its `Relay` or the socket closes. A message is a run of packets, each after its length.
fn pump(mut ws: Socket, handle: &TcpStream, out: &Receiver<Vec<u8>>, packets: &Sender<Vec<u8>>) {
    let _ = handle.set_read_timeout(Some(POLL));
    loop {
        let mut batch = Vec::new();
        let done = loop {
            if batch.len() >= MAX_BATCH_BYTES {
                break false;
            }
            match out.try_recv() {
                Ok(p) => {
                    batch.extend_from_slice(&(p.len() as u16).to_be_bytes());
                    batch.extend_from_slice(&p);
                }
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if !batch.is_empty() && ws.send(Message::binary(batch)).is_err() {
            return;
        }
        if done {
            let _ = ws.close(None);
            let _ = ws.flush();
            return;
        }
        match ws.read() {
            Ok(Message::Binary(data)) => {
                let mut rest = &data[..];
                while let Some((len, tail)) = rest.split_first_chunk::<2>() {
                    let Some((packet, next)) = tail.split_at_checked(u16::from_be_bytes(*len) as usize) else { break };
                    let _ = packets.send(packet.to_vec());
                    rest = next;
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}
