// A small MCP server on 127.0.0.1, so a thread pulls a full context page only when it needs it, reads its notices and the
// decisions, raises a proposal, and reads the ingest skill. Tools: list_context, get_page, get_spec, list_notices, list_decisions,
// send_proposal, get_frame, list_open_items, get_item, get_ingest_skill.
// Streamable HTTP with plain JSON replies, bearer token required. Only send_proposal changes anything, and it goes through the app.
use crate::board::{Board, SharingMode, ThreadCard};
use crate::context_flow::Copies;
use crate::maps::{items_in, page_text, scope_sources, source_word, tree_rows};
use crate::sharing::ContentTransport;
use crate::store::{self, FetchedHashes, LocalFiles};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FILE: &str = "pull-server.json";
const MAX_BODY: usize = 1024 * 1024;

pub struct PullData {
    pub board: Option<Board>,
    pub transport: Option<Arc<dyn ContentTransport>>,
    pub data_dir: PathBuf,
    pub me: String,
    pub online: Vec<String>,
    pub hashes: FetchedHashes,
    pub files: LocalFiles,
    /// The app's proposal inbox: send_proposal hands its request to the app, which sends it like the panel does.
    pub asks: Option<futures::channel::mpsc::UnboundedSender<Ask>>,
    /// Every tools/call this server answered, as "tool argument" lines, oldest first (the last 200).
    pub calls: Vec<String>,
}

/// A proposal a thread asks the app to send. The app answers on `reply` with the room's verdict.
pub struct Ask {
    pub card_id: String,
    pub change: String,
    pub reason: String,
    pub kind: String,
    pub target: String,
    pub reply: std::sync::mpsc::Sender<Result<Value, String>>,
}

pub struct PullServer {
    pub port: u16,
    pub token: String,
    pub data: Arc<Mutex<PullData>>,
}

impl PullServer {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    port: u16,
    token: String,
}

/// Starts the server. It keeps its port and token in the data folder, so a registration stays valid after a restart.
pub fn start(data_dir: &Path) -> Option<PullServer> {
    let mut saved: Saved = store::read(data_dir, FILE);
    if saved.token.len() < 32 {
        saved.token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    }
    let listener = (saved.port != 0).then(|| TcpListener::bind(("127.0.0.1", saved.port)).ok()).flatten().or_else(|| TcpListener::bind(("127.0.0.1", 0)).ok())?;
    saved.port = listener.local_addr().ok()?.port();
    let _ = store::write(data_dir, FILE, &saved);
    let data = Arc::new(Mutex::new(PullData { board: None, transport: None, data_dir: data_dir.to_path_buf(), me: String::new(), online: vec![], hashes: Default::default(), files: Default::default(), asks: None, calls: vec![] }));
    let (d, token) = (data.clone(), saved.token.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (d, token) = (d.clone(), token.clone());
            std::thread::spawn(move || {
                let _ = serve(stream, &d, &token);
            });
        }
    });
    Some(PullServer { port: saved.port, token: saved.token, data })
}

fn reply(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())
}

fn serve(mut stream: TcpStream, data: &Mutex<PullData>, token: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (mut len, mut auth) = (0usize, String::new());
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().unwrap_or(0),
                "authorization" => auth = v.trim().to_string(),
                _ => {}
            }
        }
    }
    if auth != format!("Bearer {token}") {
        return reply(&mut stream, "401 Unauthorized", r#"{"error":"unauthorized"}"#);
    }
    if method != "POST" || path.split('?').next() != Some("/mcp") {
        return reply(&mut stream, "405 Method Not Allowed", r#"{"error":"POST /mcp only"}"#);
    }
    if len > MAX_BODY {
        return reply(&mut stream, "413 Payload Too Large", r#"{"error":"too large"}"#);
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return reply(&mut stream, "400 Bad Request", r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}"#);
    };
    let Some(id) = msg.get("id").cloned() else {
        // A notification: nothing to answer.
        return reply(&mut stream, "202 Accepted", "");
    };
    let result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => Ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "collabcore", "version": env!("CARGO_PKG_VERSION") },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let args = &msg["params"]["arguments"];
            let name = msg["params"]["name"].as_str().unwrap_or("");
            {
                let mut d = data.lock().unwrap();
                let arg = ["id", "cardId", "regionId", "frameId"].iter().find_map(|k| args[*k].as_str()).unwrap_or("");
                d.calls.push(format!("{name} {arg}").trim().to_string());
                let n = d.calls.len();
                d.calls.drain(..n.saturating_sub(200));
            }
            let out = call(data, name, args);
            Ok(match out {
                Ok(mut v) => {
                    // get_frame: the image goes as MCP image content, not inside the JSON.
                    let png = v.as_object_mut().and_then(|o| o.remove("_png"));
                    let mut content = vec![json!({ "type": "text", "text": v.to_string() })];
                    if let Some(data) = png {
                        content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
                    }
                    json!({ "content": content, "structuredContent": v })
                }
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            })
        }
        m => Err(format!("unknown method {m}")),
    };
    let body = match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": e } }),
    };
    reply(&mut stream, "200 OK", &body.to_string())
}

fn tools() -> Value {
    let obj = |props: Value, req: Vec<&str>| json!({ "type": "object", "properties": props, "required": req });
    json!([
        { "name": "list_context", "description": "List the context you may use: items (links and files, with who added them, where they come from, and whether this is the newest copy), and the board's context maps and pages with one-line summaries. Give cardId to get that thread's own items, those of the threads above it and the project, what the threads below it added (from.kind \"child thread\"), and only the pages in its scope.",
          "inputSchema": obj(json!({ "cardId": { "type": "string" } }), vec![]) },
        { "name": "get_page", "description": "Get the full text of one context page, or the text or file path of one context item. id is the page id, \"mapId/pageId\" or the item id. For an item of a thread, give your cardId too.",
          "inputSchema": obj(json!({ "id": { "type": "string" }, "cardId": { "type": "string" } }), vec!["id"]) },
        { "name": "get_spec", "description": "Get the shared spec (text and version) that a card's branch follows.",
          "inputSchema": obj(json!({ "cardId": { "type": "string" } }), vec!["cardId"]) },
        { "name": "list_notices", "description": "List the notices sent to a card (heads-up, must review, report, bounced, reversed), new ones first.",
          "inputSchema": obj(json!({ "cardId": { "type": "string" } }), vec!["cardId"]) },
        { "name": "list_decisions", "description": "List the board's decisions, newest first: what, why, who, when, outcome.",
          "inputSchema": obj(json!({}), vec![]) },
        { "name": "send_proposal", "description": "Propose a change to the card's parent. targetKind is region, page or contract; targetId is a region id, \"mapId/pageId\" or a contract name. Returns state open, or bounced with the reason.",
          "inputSchema": obj(json!({ "cardId": { "type": "string" }, "change": { "type": "string" }, "reason": { "type": "string" },
                                     "targetKind": { "type": "string", "enum": ["region", "page", "contract"] }, "targetId": { "type": "string" } }),
                             vec!["cardId", "change", "reason", "targetKind", "targetId"]) },
        { "name": "get_frame", "description": "Get one screen: the frame image (PNG), its description, node data when CollabCore has it, and its regions with bounds (fractions of the image) and the endpoints they need. Give regionId, or frameId as \"mapId/frameId\".",
          "inputSchema": obj(json!({ "regionId": { "type": "string" }, "frameId": { "type": "string" } }), vec![]) },
        { "name": "list_open_items", "description": "List the open questions in a card's scope (open, or possibly answered), oldest first, each with its proof: exact quote, author, time, link, and the answer so far.",
          "inputSchema": obj(json!({ "cardId": { "type": "string" } }), vec!["cardId"]) },
        { "name": "get_item", "description": "Get one question with its full proof: the quote, author, time and link of the ask and of its answer, why they were linked, its flags, and the picture of the frame area it is pinned to (PNG).",
          "inputSchema": obj(json!({ "id": { "type": "string" } }), vec!["id"]) },
        { "name": "get_ingest_skill", "description": "Get the CollabCore ingest skill that CollabCore's own helper threads follow: SKILL.md, the record schema, and the job files (list-tree, read-items, describe-frames, collect-asks, link-answers). Follow it to list, summarise, describe or link context for this board with your own connectors.",
          "inputSchema": obj(json!({}), vec![]) },
    ])
}

/// The shipped ingest skill, as files: the same text every CollabCore helper thread gets in its prompt.
fn ingest_skill() -> Value {
    json!({
        "name": "collabcore-ingest",
        "skill": crate::maps::SKILL_MD,
        "schema": crate::maps::SCHEMA_MD,
        "jobs": {
            "list-tree": include_str!("../../skills/collabcore-ingest/jobs/list-tree.md"),
            "read-items": include_str!("../../skills/collabcore-ingest/jobs/read-items.md"),
            "describe-frames": include_str!("../../skills/collabcore-ingest/jobs/describe-frames.md"),
            "collect-asks": include_str!("../../skills/collabcore-ingest/jobs/collect-asks.md"),
            "link-answers": include_str!("../../skills/collabcore-ingest/jobs/link-answers.md"),
        },
    })
}

fn call(data: &Mutex<PullData>, name: &str, args: &Value) -> Result<Value, String> {
    if name == "get_ingest_skill" {
        return Ok(ingest_skill());
    }
    let (board, transport, dir, asks, me, online, hashes, files) = {
        let d = data.lock().unwrap();
        (d.board.clone(), d.transport.clone(), d.data_dir.clone(), d.asks.clone(), d.me.clone(), d.online.clone(), d.hashes.clone(), d.files.clone())
    };
    let board = board.ok_or("No board is open in CollabCore.")?;
    let copies = Copies { board: &board, me: &me, online: &online, hashes: &hashes, files: &files, dir: &dir, peer: board.sharing_mode == SharingMode::Direct };
    let text = |k: &str| args[k].as_str().map(str::to_string).ok_or_else(|| format!("{k} is required"));
    match name {
        "list_notices" => {
            let card = text("cardId")?;
            if !board.cards.contains_key(&card) {
                return Err(format!("No card {card}."));
            }
            let notices: Vec<Value> = crate::proposals::inbox(&board, &card)
                .into_iter()
                .map(|n| json!({ "id": n.id, "kind": n.kind, "text": n.text, "state": n.state, "source": crate::proposals::notice_source(&board, &n), "at": n.at }))
                .collect();
            Ok(json!({ "notices": notices }))
        }
        "list_decisions" => Ok(json!({ "decisions": crate::proposals::decisions_json(&board) })),
        "send_proposal" => {
            let (reply, answer) = std::sync::mpsc::channel();
            let ask = Ask { card_id: text("cardId")?, change: text("change")?, reason: text("reason")?, kind: text("targetKind")?, target: text("targetId")?, reply };
            asks.ok_or("CollabCore cannot send proposals right now.")?.unbounded_send(ask).map_err(|_| "CollabCore is closing.".to_string())?;
            answer.recv_timeout(Duration::from_secs(20)).map_err(|_| "The board did not answer in time.".to_string())?
        }
        "list_context" => {
            let card = args["cardId"].as_str();
            let pages: Vec<Value> = match card {
                Some(c) => {
                    if !board.cards.contains_key(c) {
                        return Err(format!("No card {c}."));
                    }
                    items_in(&board, &scope_sources(&board, c)).into_iter().map(|(m, i)| page_json(m, i)).collect()
                }
                None => board.maps.values().flat_map(|m| tree_rows(m).into_iter().map(move |(_, i)| page_json(m, i))).collect(),
            };
            let maps: Vec<Value> = board.maps.values().map(|m| json!({ "id": m.id, "title": m.title, "url": m.url, "source": source_word(m.source), "refreshedAt": m.refreshed_at })).collect();
            Ok(json!({ "howToRead": "This list leaves out the texts. To read the text of an item or a page, call get_page with its id and your cardId.", "items": copies.list(card), "maps": maps, "pages": pages }))
        }
        "get_page" => {
            let id = args["id"].as_str().ok_or("id is required")?;
            if board.contexts.contains_key(id) {
                return copies.get(id, args["cardId"].as_str());
            }
            let (map_id, item_id) = id.split_once('/').map_or((None, id), |(m, i)| (Some(m), i));
            let (map, item) = board
                .maps
                .values()
                .filter(|m| map_id.is_none_or(|x| x == m.id))
                .find_map(|m| m.items.get(item_id).map(|i| (m, i)))
                .ok_or_else(|| format!("No page {id}."))?;
            let mut v = page_json(map, item);
            match page_text(&dir, transport.as_ref(), map, item) {
                Some(t) => v["text"] = json!(t),
                None => {
                    v["text"] = Value::Null;
                    v["howToRead"] = json!(format!("CollabCore has no copy of this page. Read {} with your own {} connector.", item.url, source_word(map.source)));
                }
            }
            Ok(v)
        }
        "get_spec" => {
            let id = args["cardId"].as_str().ok_or("cardId is required")?;
            let mut card = board.cards.get(id).and_then(ThreadCard::from_json).ok_or_else(|| format!("No card {id}."))?;
            let mut hops = 0;
            while let Some(p) = card.parent_id.as_deref().and_then(|p| board.cards.get(p)).and_then(ThreadCard::from_json) {
                card = p;
                hops += 1;
                if hops > 64 {
                    break;
                }
            }
            Ok(match card.spec {
                Some(s) => json!({ "rootCardId": card.id, "text": s.text, "version": s.version, "by": s.by, "at": s.at }),
                None => json!({ "rootCardId": card.id, "text": null, "version": null }),
            })
        }
        "get_frame" => {
            let (map_id, frame_id, regions) = if let Some(rid) = args["regionId"].as_str() {
                let r = board.regions.get(rid).ok_or_else(|| format!("No region {rid}."))?;
                (r.map_id.clone(), r.frame_id.clone(), vec![r.clone()])
            } else if let Some(f) = args["frameId"].as_str() {
                let (m, i) = match f.split_once('/') {
                    Some((m, i)) => (m.to_string(), i.to_string()),
                    None => (board.maps.values().find(|m| m.items.contains_key(f)).map(|m| m.id.clone()).ok_or_else(|| format!("No frame {f}."))?, f.to_string()),
                };
                let regions = board.regions.values().filter(|r| r.map_id == m && r.frame_id == i).cloned().collect();
                (m, i, regions)
            } else {
                return Err("regionId or frameId is required".into());
            };
            let map = board.maps.get(&map_id);
            let item = map.and_then(|m| m.items.get(&frame_id));
            if item.is_none() && regions.is_empty() {
                return Err(format!("No frame {map_id}/{frame_id}."));
            }
            let png = match (map, item) {
                (Some(m), Some(i)) => crate::figma::frame_image(&dir, transport.as_ref(), m, i),
                _ => crate::figma::cached_image(&dir, &map_id, &frame_id, None).and_then(|p| std::fs::read(p).ok()),
            };
            let regions: Vec<Value> = regions
                .iter()
                .map(|r| json!({ "id": r.id, "label": r.label, "x": r.x, "y": r.y, "w": r.w, "h": r.h, "endpoints": r.endpoints, "cardId": r.card_id,
                                 "cardTitle": r.card_id.as_deref().and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json).map(|c| c.title) }))
                .collect();
            let mut v = json!({
                "mapId": map_id, "frameId": frame_id, "title": item.map(|i| i.title.clone()), "url": item.map(|i| i.url.clone()),
                "summary": item.map(|i| i.summary.clone()), "contracts": item.map(|i| i.contracts.clone()).unwrap_or_default(),
                "editedAt": item.map(|i| i.edited_at.clone()), "removed": item.is_none(),
                "nodeData": match (map, item) {
                    (Some(m), Some(i)) => crate::figma::frame_node(&dir, transport.as_ref(), m, i),
                    _ => crate::figma::read_node(&dir, &map_id, &frame_id),
                },
                "regions": regions, "image": Value::Null,
            });
            match png {
                Some(png) => {
                    let small = crate::figma::downscale(&png, 1600);
                    let (w, h) = crate::figma::png_size(&small).unwrap_or((0, 0));
                    v["image"] = json!({ "width": w, "height": h, "downscaled": small.len() != png.len() || small != png });
                    v["_png"] = json!(base64::engine::general_purpose::STANDARD.encode(&small));
                }
                None => {
                    v["howToGetImage"] = json!(format!("CollabCore has no copy of this image. Read frame {frame_id} with your own Figma connector."));
                }
            }
            Ok(v)
        }
        "list_open_items" => {
            let card = text("cardId")?;
            if !board.cards.contains_key(&card) {
                return Err(format!("No card {card}."));
            }
            let items: Vec<Value> = crate::ledger::open_in_scope(&board, &card).into_iter().map(|i| crate::ledger::item_json(&board, i, &dir)).collect();
            Ok(json!({ "cardId": card, "items": items }))
        }
        "get_item" => {
            let id = text("id")?;
            let item = board.ledger.get(&id).ok_or_else(|| format!("No question {id}."))?;
            let png = item.ask.crop.as_deref().and_then(|c| crate::ledger::crop_bytes(&dir, transport.as_ref(), &item.ingested.by, c));
            let mut v = crate::ledger::item_json(&board, item, &dir);
            if let Some(png) = png {
                v["_png"] = json!(base64::engine::general_purpose::STANDARD.encode(&png));
            }
            Ok(v)
        }
        _ => Err(format!("Unknown tool {name}.")),
    }
}

fn page_json(m: &crate::board::ContextMap, i: &crate::board::MapItem) -> Value {
    json!({
        "id": format!("{}/{}", m.id, i.id), "pageId": i.id, "mapId": m.id, "parentId": i.parent_id, "title": i.title, "url": i.url,
        "summary": i.summary, "editedAt": i.edited_at, "contracts": i.contracts, "source": source_word(m.source),
        "ingested": i.ingested,
    })
}
