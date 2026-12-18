// The question ledger: every question or request in the board's sources becomes one item with its proof.
// Plain code gathers Figma comments, Notion comments and email files, orders them newest first, keeps track of what is
// new, and sets the flags it can see (frame removed, branch done while open, a Linear ticket that disagrees with the
// design, no owner). Model steps run on the adding
// person's own agent in T3 Code helper threads: `collect-asks` finds the asks and reads attachments, `link-answers`
// links newer messages to older asks. Only open and possibly answered items are checked again, and only against what
// is new. CollabCore never writes to a source.
use crate::app::CollabCore;
use crate::board::*;
use crate::context_adapter::{McpSupport, adapter_for};
use crate::email;
use crate::figma;
use crate::maps::{JobRunner, cut, job_error, job_parts, safe_url, status_error, upload_raws};
use crate::mcp::{McpError, McpSession};
use crate::sharing::{ContentTransport, FetchRequest};
use crate::store::{self, SourceAuthState};
use crate::t3::{self, AgentTarget, Model, T3};
use gpui_kit::{Context, Window};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const COLLECT_MD: &str = include_str!("../../skills/collabcore-ingest/jobs/collect-asks.md");
const LINK_MD: &str = include_str!("../../skills/collabcore-ingest/jobs/link-answers.md");

const PUT_BATCH: usize = 40;
const MAX_QUOTE: usize = 1200;
const MAX_NAME: usize = 200;
const MAX_ATT_TEXT: usize = 4000;
const MAX_SUMMARY: usize = 400;
const MAX_WHY: usize = 2000;
const MAX_LIST: usize = 100;
/// T3 Code takes at most 8 images per message, each a PNG of at most 10 MiB.
const MAX_IMAGES: usize = 8;
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// The crop around a comment pin, as fractions of the frame image.
pub const CROP_W: f64 = 0.5;
pub const CROP_H: f64 = 0.25;
/// `ingested.model` of records that plain code made without a model.
pub const PLAIN: &str = "plain-code";
pub const BOT: &str = "CollabCore";

/// What the person sees: "possibly answered" is an answered item whose link is not sure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shown {
    Open,
    Possibly,
    Answered,
    Superseded,
    Confirmed,
}

impl Shown {
    pub const ALL: [Shown; 5] = [Shown::Open, Shown::Possibly, Shown::Answered, Shown::Superseded, Shown::Confirmed];
    pub fn word(self) -> &'static str {
        match self {
            Shown::Open => "Open",
            Shown::Possibly => "Possibly answered",
            Shown::Answered => "Answered",
            Shown::Superseded => "Overtaken",
            Shown::Confirmed => "Confirmed",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Shown::Open => "open",
            Shown::Possibly => "possibly",
            Shown::Answered => "answered",
            Shown::Superseded => "superseded",
            Shown::Confirmed => "confirmed",
        }
    }
}

pub fn shown(i: &LedgerItem) -> Shown {
    match i.state {
        LedgerState::Open => Shown::Open,
        LedgerState::Answered if i.answer.as_ref().is_some_and(|a| !a.sure) => Shown::Possibly,
        LedgerState::Answered => Shown::Answered,
        LedgerState::Superseded => Shown::Superseded,
        LedgerState::Confirmed => Shown::Confirmed,
    }
}

pub fn is_open(i: &LedgerItem) -> bool {
    matches!(shown(i), Shown::Open | Shown::Possibly)
}

/// The other side of a conflict is kept as a linked item that is not listed on its own.
pub fn is_companion(i: &LedgerItem) -> bool {
    i.id.starts_with("qx")
}

pub fn flag_word(f: LedgerFlag) -> &'static str {
    match f {
        LedgerFlag::Orphaned => "Frame removed",
        LedgerFlag::Conflict => "Sources disagree",
        LedgerFlag::Mismatch => "Done, but still open",
        LedgerFlag::Ambiguous => "Unclear reply",
        LedgerFlag::NoOwner => "No owner",
        LedgerFlag::Duplicate => "Duplicate",
        LedgerFlag::Reversed => "May reverse a decision",
        LedgerFlag::Partial => "Partly answered",
    }
}

pub fn flag_key(f: LedgerFlag) -> String {
    serde_json::to_value(f).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

pub fn source_word(s: ProofSource) -> &'static str {
    match s {
        ProofSource::Figma => "Figma",
        ProofSource::Notion => "Notion",
        ProofSource::Email => "Email",
        ProofSource::File => "File",
        ProofSource::Manual => "Logged by hand",
        ProofSource::Linear => "Linear",
    }
}

/// The figma map that holds a frame id, preferring the region's map.
fn frame_item<'a>(board: &'a Board, region: Option<&Region>, frame: &str) -> Option<(&'a ContextMap, &'a MapItem)> {
    let maps = board.maps.values().filter(|m| m.source == MapSource::Figma);
    if let Some(r) = region {
        return board.maps.get(&r.map_id).and_then(|m| m.items.get(frame).map(|i| (m, i)));
    }
    maps.into_iter().find_map(|m| m.items.get(frame).map(|i| (m, i)))
}

fn orphaned(board: &Board, i: &LedgerItem) -> bool {
    let Some(frame) = i.ask.frame_id.as_deref().filter(|_| i.ask.source == ProofSource::Figma) else { return false };
    if !board.maps.values().any(|m| m.source == MapSource::Figma) {
        return false;
    }
    let region = i.region_id.as_ref().and_then(|r| board.regions.get(r));
    frame_item(board, region, frame).is_none()
}

/// The card of the item's region is closed as done while the item is still open.
pub fn done_card(board: &Board, i: &LedgerItem) -> Option<ThreadCard> {
    let region = board.regions.get(i.region_id.as_ref()?)?;
    let card = board.cards.get(region.card_id.as_ref()?).and_then(ThreadCard::from_json)?;
    card.closed.as_ref().is_some_and(|c| c.as_ == CloseAs::Done).then_some(card)
}

fn no_owner(board: &Board, i: &LedgerItem) -> bool {
    is_open(i) && !i.owner_id.as_ref().is_some_and(|o| board.members.contains_key(o) && !board.left.contains(o))
}

/// Records plain code makes, not asks: a done branch whose screen changed ("qm"), a Linear ticket that disagrees with
/// the design ("ql"). They keep their mismatch flag and are never sent to the link step.
pub fn is_plain_record(id: &str) -> bool {
    id.starts_with("qm") || id.starts_with("ql")
}

/// A Linear ticket that disagrees with the design.
pub fn is_ticket(i: &LedgerItem) -> bool {
    i.id.starts_with("ql")
}

/// The Figma link of the frame an item is on.
pub fn frame_link(board: &Board, i: &LedgerItem) -> Option<String> {
    let frame = i.ask.frame_id.as_deref()?;
    let region = i.region_id.as_ref().and_then(|r| board.regions.get(r));
    frame_item(board, region, frame).map(|(m, f)| if f.url.is_empty() { figma::frame_url(&m.url, frame) } else { f.url.clone() })
}

const PLAIN_FLAGS: [LedgerFlag; 3] = [LedgerFlag::Orphaned, LedgerFlag::Mismatch, LedgerFlag::NoOwner];

/// Flags as shown: the stored model flags, with the plain-code flags worked out from the board now.
pub fn flags_of(board: &Board, i: &LedgerItem) -> Vec<LedgerFlag> {
    let mut out: Vec<LedgerFlag> = i.flags.iter().copied().filter(|f| !PLAIN_FLAGS.contains(f) || (*f == LedgerFlag::Mismatch && is_plain_record(&i.id))).collect();
    let mut add = |f: LedgerFlag, on: bool| {
        if on && !out.contains(&f) {
            out.push(f);
        }
    };
    add(LedgerFlag::Orphaned, orphaned(board, i));
    add(LedgerFlag::Mismatch, is_open(i) && done_card(board, i).is_some());
    add(LedgerFlag::NoOwner, no_owner(board, i));
    out
}

/// Listed items: open first, then possibly answered, answered, overtaken, confirmed; oldest first in each.
pub fn listed(board: &Board) -> Vec<&LedgerItem> {
    let mut v: Vec<&LedgerItem> = board.ledger.values().filter(|i| !is_companion(i)).collect();
    v.sort_by(|a, b| (shown(a), &a.ask.at, &a.id).cmp(&(shown(b), &b.ask.at, &b.id)));
    v
}

pub fn open_count(board: &Board) -> usize {
    board.ledger.values().filter(|i| !is_companion(i) && is_open(i)).count()
}

pub fn companions<'a>(board: &'a Board, id: &str) -> Vec<&'a LedgerItem> {
    board.ledger.values().filter(|c| is_companion(c) && c.candidates.first().map(String::as_str) == Some(id)).collect()
}

/// Open items in a card's scope, as the contract defines it, without the hidden conflict sides.
pub fn open_in_scope<'a>(board: &'a Board, card_id: &str) -> Vec<&'a LedgerItem> {
    let mut v: Vec<&LedgerItem> = open_items_for(board, card_id).into_iter().filter(|i| !is_companion(i)).collect();
    v.sort_by(|a, b| (shown(a), &a.ask.at).cmp(&(shown(b), &b.ask.at)));
    v
}

pub fn crops_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("questions").join("crops")
}

pub fn crop_path(data_dir: &Path, cid: &str) -> Option<PathBuf> {
    let p = crops_dir(data_dir).join(format!("{cid}.png"));
    p.exists().then_some(p)
}

fn save_crop(data_dir: &Path, cid: &str, png: &[u8]) {
    let dir = crops_dir(data_dir);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{cid}.png")), png);
}

/// A stored crop or screenshot: the local copy, else the room's content store (any member may read it).
pub fn crop_bytes(data_dir: &Path, transport: Option<&Arc<dyn ContentTransport>>, owner: &str, cid: &str) -> Option<Vec<u8>> {
    if let Some(p) = crop_path(data_dir, cid) {
        return std::fs::read(p).ok();
    }
    let req = FetchRequest { item_id: cid.into(), owner_id: owner.into(), owner_name: String::new(), expected_size: 0, expected_hash: String::new(), max_bytes: 10 * 1024 * 1024 };
    let bytes = transport?.fetch_raw(&req).ok()?;
    figma::is_png(&bytes).then(|| {
        save_crop(data_dir, cid, &bytes);
        bytes
    })
}

/// The crop box around a pin: [x, y, w, h] as fractions of the image.
pub fn crop_box(pin: (f64, f64)) -> [f64; 4] {
    [(pin.0 - CROP_W / 2.).clamp(0., 1. - CROP_W), (pin.1 - CROP_H / 2.).clamp(0., 1. - CROP_H), CROP_W, CROP_H]
}

fn crop_png(png: &[u8], pin: (f64, f64)) -> Option<Vec<u8>> {
    let img = image::load_from_memory(png).ok()?;
    let (w, h) = (img.width(), img.height());
    let b = crop_box(pin);
    let x = ((b[0] * w as f64).round() as u32).min(w.saturating_sub(1));
    let y = ((b[1] * h as f64).round() as u32).min(h.saturating_sub(1));
    let cw = ((b[2] * w as f64).round() as u32).clamp(1, w - x);
    let ch = ((b[3] * h as f64).round() as u32).clamp(1, h - y);
    let mut out = std::io::Cursor::new(Vec::new());
    img.crop_imm(x, y, cw, ch).write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn hex(s: &str, n: usize) -> String {
    store::sha256_hex(s.as_bytes())[..n].to_string()
}

/// One proof as JSON, the same in the app state and the threads' MCP tools.
fn proof_json(p: &Proof, data_dir: &Path) -> Value {
    json!({
        "quote": p.quote, "author": p.author, "at": p.at, "url": p.url, "source": source_word(p.source),
        "attachment": p.attachment.as_ref().map(|a| json!({ "text": a.text, "summary": a.summary, "url": a.url })),
        "frameId": p.frame_id, "crop": p.crop, "cropSize": p.crop.as_deref().and_then(|c| crop_path(data_dir, c)).and_then(|p| std::fs::read(p).ok()).and_then(|b| figma::png_size(&b)).map(|(w, h)| vec![w, h]),
    })
}

/// One item with its proof, as the Questions view shows it.
pub fn item_json(board: &Board, i: &LedgerItem, data_dir: &Path) -> Value {
    let name = |id: &str| board.members.get(id).map(|m| m.name.clone());
    let ask = proof_json(&i.ask, data_dir);
    json!({
        "id": i.id, "state": shown(i).key(), "label": shown(i).word(),
        "flags": flags_of(board, i).into_iter().map(flag_key).collect::<Vec<_>>(),
        "ask": ask,
        "answer": i.answer.as_ref().map(|a| {
            let mut v = proof_json(&a.proof, data_dir);
            v["why"] = json!(a.why);
            v["sure"] = json!(a.sure);
            v["left"] = json!(a.left);
            v
        }),
        "others": companions(board, &i.id).iter().map(|c| proof_json(&c.ask, data_dir)).collect::<Vec<_>>(),
        "candidates": i.candidates, "ownerId": i.owner_id, "owner": i.owner_id.as_deref().and_then(name), "ownerLeft": i.owner_left.as_deref().and_then(name), "raisedBy": i.raised_by,
        "regionId": i.region_id, "region": i.region_id.as_ref().and_then(|r| board.regions.get(r)).map(|r| r.label.clone()), "scope": i.scope,
        "closedInSource": i.closed_in_source, "decisionId": i.decision_id,
        "decision": i.decision_id.as_ref().and_then(|d| board.decisions.get(d)).map(|d| json!({ "text": d.text, "by": name(&d.by), "at": d.at, "possiblyReversed": d.possibly_reversed_by.is_some() })),
        "doneBranch": done_card(board, i).map(|c| c.title),
        "frameUrl": frame_link(board, i),
        "ingested": { "by": name(&i.ingested.by), "model": i.ingested.model, "at": i.ingested.at },
    })
}

// ---------- local state of this member ----------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EmailRef {
    pub message_id: String,
    pub file: String,
    pub subject: String,
}

/// What this member's app keeps: the email files it added, the message keys it has seen, where each attachment is.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Local {
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub seen: BTreeSet<String>,
    /// Item id -> message key it came from.
    #[serde(default)]
    pub origin: BTreeMap<String, String>,
    /// Attachment id ("<message key>@<n>") -> local attachment file.
    #[serde(default)]
    pub atts: BTreeMap<String, String>,
    /// "author|at" of an email message -> its Message-ID and file.
    #[serde(default)]
    pub refs: BTreeMap<String, EmailRef>,
    /// Conflict items already raised to the board owner.
    #[serde(default)]
    pub raised: BTreeSet<String>,
    /// Attachment id -> what the agent read in it: every image and PDF of every email added here.
    #[serde(default)]
    pub readings: BTreeMap<String, ProofAttachment>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QForm {
    Ask { to: Option<String>, proposal: bool },
    Decide,
    Owner,
    Move,
}

#[derive(Default)]
pub struct QuestionsUi {
    pub busy: bool,
    pub error: Option<String>,
    pub refused: Option<String>,
    pub state_filter: Option<Shown>,
    pub source_filter: Option<ProofSource>,
    pub focus: Option<String>,
    pub form: Option<(String, QForm)>,
    pub jobs_started: Arc<AtomicUsize>,
    pub job_threads: Arc<Mutex<Vec<String>>>,
    pub checks: usize,
    pub last_collect: Vec<String>,
    pub last_link_asks: Vec<String>,
    pub last_link_candidates: Vec<String>,
    pub fetching: HashSet<String>,
    pub last_thread_message: Option<String>,
    pub last_ask_note: Option<String>,
    pub sending: bool,
    pub reading: Option<String>,
    pub local: Local,
    pub local_board: Option<String>,
}

// ---------- gathering (plain code) ----------

#[derive(Clone, Debug, Default)]
struct Msg {
    key: String,
    text: String,
    author: String,
    at: String,
    url: String,
    source: Option<ProofSource>,
    frame_id: Option<String>,
    map_id: Option<String>,
    page: Option<String>,
    reply_to: Option<String>,
    pin: Option<(f64, f64)>,
    closed: bool,
    subject: String,
    /// Every image and PDF of the message, in order.
    atts: Vec<Att>,
    email_ref: Option<EmailRef>,
}

/// One attachment: its local copy, and what the agent read in it.
#[derive(Clone, Debug, Default)]
struct Att {
    /// "<message key>@<n>", counted from 1.
    id: String,
    path: PathBuf,
    mime: String,
    name: String,
    reading: Option<ProofAttachment>,
}

impl Att {
    fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
    /// The name the agent sees: the stored file, as a PNG for images.
    fn file(&self) -> String {
        let n = self.path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if self.is_image() { n.replace(".jpg", ".png") } else { n }
    }
}

impl Msg {
    fn proof(&self) -> Proof {
        Proof {
            quote: cut(&self.text, MAX_QUOTE),
            author: cut(&self.author, MAX_NAME),
            at: cut(&self.at, 40),
            url: safe_url(&self.url),
            source: self.source.unwrap_or(ProofSource::Email),
            attachment: self.atts.iter().find_map(|a| a.reading.clone()),
            frame_id: self.frame_id.clone(),
            crop: None,
        }
    }
}

/// An image as T3 Code takes it: a PNG of at most 10 MiB, scaled down when larger.
fn image_png(path: &Path) -> Option<Vec<u8>> {
    let png = std::fs::read(path).ok().and_then(figma::as_png)?;
    if png.len() <= MAX_IMAGE_BYTES {
        return Some(png);
    }
    Some(figma::downscale(&png, 2000)).filter(|p| p.len() <= MAX_IMAGE_BYTES)
}

fn norm_at(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_else(|_| s.to_string())
}

fn mcp_json(v: &Value) -> Value {
    let text = figma::mcp_text(v);
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn list_of(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        v => v["comments"].as_array().or_else(|| v["results"].as_array()).cloned().unwrap_or_default(),
    }
}

/// Frame sizes from the file metadata (`<frame id=.. width=.. height=..>`).
fn frame_sizes(xml: &str) -> HashMap<String, (f64, f64)> {
    let mut out = HashMap::new();
    for part in xml.split("<frame").skip(1) {
        let tag = format!(" {}", part.split('>').next().unwrap_or(""));
        let num = |k: &str| figma::attr(&tag, k).and_then(|v| v.parse::<f64>().ok());
        if let (Some(id), Some(w), Some(h)) = (figma::attr(&tag, "id"), num("width"), num("height")) {
            out.insert(id, (w, h));
        }
    }
    out
}

fn figma_messages(mcp: &mut McpSession, map: &ContextMap) -> Result<Vec<Msg>, McpError> {
    let Some(key) = figma::file_key(&map.url) else { return Ok(vec![]) };
    let sizes = mcp.call_tool("get_metadata", json!({ "fileKey": key })).map(|v| frame_sizes(&figma::mcp_text(&v))).unwrap_or_default();
    let all = list_of(&mcp_json(&mcp.call_tool("get_comments", json!({ "fileKey": key }))?));
    let by_id: HashMap<String, &Value> = all.iter().filter_map(|c| c["id"].as_str().map(|id| (id.to_string(), c))).collect();
    let mut out = Vec::new();
    for c in &all {
        let Some(id) = c["id"].as_str() else { continue };
        let parent = c["parent_id"].as_str().filter(|p| !p.is_empty());
        let root = parent.and_then(|p| by_id.get(p)).copied().unwrap_or(c);
        let node = root["client_meta"]["node_id"].as_str().map(String::from);
        let pin = node.as_ref().and_then(|n| {
            let (w, h) = sizes.get(n).copied()?;
            let o = &root["client_meta"]["node_offset"];
            Some(((o["x"].as_f64()? / w).clamp(0., 1.), (o["y"].as_f64()? / h).clamp(0., 1.)))
        });
        let user = &c["user"];
        out.push(Msg {
            key: format!("figma:{id}"),
            text: c["message"].as_str().unwrap_or("").to_string(),
            author: user["handle"].as_str().or_else(|| user["name"].as_str()).unwrap_or("").to_string(),
            at: norm_at(c["created_at"].as_str().unwrap_or("")),
            url: node.as_ref().map(|n| format!("{}#{id}", figma::frame_url(&map.url, n))).unwrap_or_default(),
            source: Some(ProofSource::Figma),
            frame_id: node,
            map_id: Some(map.id.clone()),
            reply_to: parent.map(|p| format!("figma:{p}")),
            pin,
            closed: !root["resolved_at"].is_null() && root["resolved_at"].as_str().is_some_and(|s| !s.is_empty()),
            ..Default::default()
        });
    }
    Ok(out)
}

fn notion_messages(mcp: &mut McpSession, map: &ContextMap) -> Result<Vec<Msg>, McpError> {
    let mut out = Vec::new();
    for item in map.items.values().filter(|i| i.kind == MapItemKind::Page) {
        let res = match mcp.call_tool("notion-get-comments", json!({ "page_id": item.id })) {
            Ok(v) => v,
            Err(McpError::NeedsAuth) => return Err(McpError::NeedsAuth),
            Err(_) => continue,
        };
        let base = item.url.split(['?', '#']).next().unwrap_or(&item.url).to_string();
        for c in list_of(&mcp_json(&res)) {
            let Some(id) = c["id"].as_str() else { continue };
            let author = c["author"].as_str().map(String::from).or_else(|| c["created_by"]["name"].as_str().map(String::from)).unwrap_or_default();
            let text = c["text"].as_str().map(String::from).unwrap_or_else(|| {
                c["rich_text"].as_array().map(|a| a.iter().filter_map(|t| t["plain_text"].as_str()).collect::<String>()).unwrap_or_default()
            });
            let thread = c["discussion_id"].as_str().unwrap_or(id).to_string();
            out.push(Msg {
                key: format!("notion:{id}"),
                text,
                author,
                at: norm_at(c["createdTime"].as_str().or_else(|| c["created_time"].as_str()).unwrap_or("")),
                url: format!("{base}?d={thread}"),
                source: Some(ProofSource::Notion),
                map_id: Some(map.id.clone()),
                page: Some(item.id.clone()),
                closed: c["resolved"].as_bool().unwrap_or(false),
                ..Default::default()
            });
        }
    }
    Ok(out)
}

fn att_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("questions").join("att")
}

fn email_messages(data_dir: &Path, files: &[String], errors: &mut Vec<String>) -> Vec<Msg> {
    let mut out = Vec::new();
    for f in files {
        let path = PathBuf::from(f);
        let msgs = match email::parse_file(&path) {
            Ok(m) => m,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        // The stored copy is named "<12 hex>-<original name>"; the proof shows the original name.
        let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let file = match file.split_once('-') {
            Some((h, rest)) if h.len() == 12 && h.chars().all(|c| c.is_ascii_hexdigit()) => rest.to_string(),
            _ => file,
        };
        for m in msgs {
            // Every image and PDF is kept beside the message and read by the agent; images go to the vision model.
            let atts: Vec<Att> = m
                .attachments
                .iter()
                .filter(|a| a.mime.starts_with("image/") || a.mime == "application/pdf")
                .enumerate()
                .map(|(n, a)| {
                    let ext = if a.mime == "application/pdf" { "pdf" } else if a.mime.contains("jp") { "jpg" } else { "png" };
                    let dir = att_dir(data_dir);
                    let _ = std::fs::create_dir_all(&dir);
                    let p = dir.join(format!("{}.{ext}", hex(&format!("{}/{}/{n}", m.id, a.name), 24)));
                    let _ = std::fs::write(&p, &a.bytes);
                    Att { id: format!("email:{}@{}", m.id, n + 1), path: p, mime: a.mime.clone(), name: a.name.clone(), reading: None }
                })
                .collect();
            let (author, at) = (if m.from.is_empty() { file.clone() } else { m.from.clone() }, m.at.clone());
            out.push(Msg {
                key: format!("email:{}", m.id),
                text: if m.text.is_empty() { format!("[{}]", m.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")) } else { m.text.clone() },
                author,
                at,
                source: Some(ProofSource::Email),
                reply_to: m.reply_to.as_ref().map(|r| format!("email:{r}")),
                subject: m.subject.clone(),
                atts,
                email_ref: Some(EmailRef { message_id: if m.message_id.is_empty() { m.id.clone() } else { m.message_id.clone() }, file: file.clone(), subject: m.subject.clone() }),
                ..Default::default()
            });
        }
    }
    out
}

// ---------- the check (runs off the UI thread) ----------

pub struct CheckJob {
    board: Board,
    me: String,
    data_dir: PathBuf,
    t3: Arc<T3>,
    target: Option<AgentTarget>,
    rungs: Vec<AgentTarget>,
    figma: Option<McpSession>,
    notion: Option<McpSession>,
    linear: Option<McpSession>,
    local: Local,
    started: Arc<AtomicUsize>,
    threads: Arc<Mutex<Vec<String>>>,
}

#[derive(Default)]
pub struct CheckResult {
    items: Vec<LedgerItem>,
    uploads: Vec<(String, Vec<u8>)>,
    local: Local,
    collect: Vec<String>,
    link_asks: Vec<String>,
    link_candidates: Vec<String>,
    errors: Vec<String>,
    raise: Vec<(String, String)>,
    figma_auth: Option<SourceAuthState>,
    notion_auth: Option<SourceAuthState>,
    linear_auth: Option<SourceAuthState>,
}

fn place(board: &Board, m: &Msg) -> (Option<String>, Vec<String>) {
    match m.source {
        Some(ProofSource::Figma) => {
            let Some(frame) = m.frame_id.as_deref() else { return (None, vec![]) };
            let mut on: Vec<&Region> = board.regions.values().filter(|r| r.frame_id == frame && m.map_id.as_ref().is_none_or(|id| &r.map_id == id)).collect();
            on.sort_by(|a, b| a.id.cmp(&b.id));
            let inside = m.pin.and_then(|(x, y)| on.iter().find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).copied());
            match inside.or(on.first().copied()) {
                Some(r) => (Some(r.id.clone()), r.card_id.iter().cloned().collect()),
                None => (None, vec![]),
            }
        }
        Some(ProofSource::Notion) => {
            let (Some(map), Some(page)) = (m.map_id.as_deref(), m.page.as_deref()) else { return (None, vec![]) };
            let full = format!("{map}/{page}");
            let cards = board.cards.values().filter_map(ThreadCard::from_json).filter(|c| c.scope.sources.iter().any(|s| s == map || *s == full)).map(|c| c.id).take(MAX_LIST).collect();
            (None, cards)
        }
        _ => (None, vec![]),
    }
}

fn default_owner(board: &Board, scope: &[String]) -> Option<String> {
    scope.iter().filter_map(|c| board.cards.get(c).and_then(ThreadCard::from_json)).map(|c| c.driver().to_string()).find(|d| board.members.contains_key(d) && !board.left.contains(d))
}

fn ingested(me: &str, model: &str) -> Ingested {
    Ingested { by: me.into(), model: cut(model, 100), at: t3::now_iso() }
}

fn new_item(id: String, ask: Proof, board: &Board, region: Option<String>, scope: Vec<String>, me: &str, model: &str) -> LedgerItem {
    let owner = default_owner(board, &scope);
    LedgerItem {
        id,
        raised_by: ask.author.clone(),
        ask,
        state: LedgerState::Open,
        flags: vec![],
        candidates: vec![],
        owner_id: owner,
        owner_left: None,
        answer: None,
        region_id: region,
        scope,
        closed_in_source: false,
        decision_id: None,
        ingested: ingested(me, model),
    }
}

fn run_job(runner: &JobRunner, title: &str, prompt: &str, schema: &Value, images: &[(String, Vec<u8>)]) -> Result<Value, String> {
    let out = job_error(runner.run(title, prompt, schema, 600, false, images).map_err(|e| e.plain())?, "T3 Code").map_err(|e| e.plain())?;
    if let Some(e) = status_error(&out, "T3 Code") {
        return Err(e.plain());
    }
    Ok(out)
}

fn reading_of(v: &Value) -> Option<ProofAttachment> {
    v.is_object().then(|| ProofAttachment { url: safe_url(v["url"].as_str().unwrap_or("")), text: cut(v["text"].as_str().unwrap_or(""), MAX_ATT_TEXT), summary: cut(v["summary"].as_str().unwrap_or(""), MAX_SUMMARY) })
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Runs `collect-asks` on new messages: one helper thread per 8 images (T3 Code's limit per message), so a message with
/// more images is read over several threads. Returns asks as (message key, quote, reading) and fills in the reading of
/// every attachment.
fn collect(runner: &JobRunner, msgs: &mut [Msg]) -> Result<Vec<(String, String, Option<ProofAttachment>)>, String> {
    let (prompt, schema) = job_parts(COLLECT_MD);
    // Each batch: (message index, its attachment indexes in this batch, asks are read here).
    let mut batches: Vec<Vec<(usize, Vec<usize>, bool)>> = vec![vec![]];
    let mut imgs = 0;
    for (i, m) in msgs.iter().enumerate() {
        let (mut part, mut first) = (Vec::new(), true);
        for (k, a) in m.atts.iter().enumerate() {
            if a.is_image() && imgs == MAX_IMAGES {
                if !part.is_empty() {
                    batches.last_mut().unwrap().push((i, std::mem::take(&mut part), first));
                    first = false;
                }
                batches.push(vec![]);
                imgs = 0;
            }
            imgs += usize::from(a.is_image());
            part.push(k);
        }
        batches.last_mut().unwrap().push((i, part, first));
    }
    let mut asks = Vec::new();
    for batch in batches.into_iter().filter(|b| !b.is_empty()) {
        let mut images = Vec::new();
        let input: Vec<Value> = batch
            .iter()
            .map(|(i, part, _)| {
                let m = &msgs[*i];
                let atts: Vec<Value> = part
                    .iter()
                    .map(|&k| {
                        let a = &m.atts[k];
                        if a.is_image() {
                            if let Some(png) = image_png(&a.path) {
                                images.push((a.file(), png));
                            }
                        }
                        json!({ "id": a.id, "name": a.file(), "path": a.path.display().to_string(), "type": a.mime })
                    })
                    .collect();
                json!({
                    "id": m.key, "source": m.source.map(source_word).unwrap_or("Email").to_lowercase(), "from": m.author, "author": m.author, "at": m.at, "url": m.url,
                    "frameId": m.frame_id, "replyToId": m.reply_to, "subject": m.subject, "text": m.text, "attachments": atts,
                })
            })
            .collect();
        let p = prompt
            .replace("{{SOURCE}}", "messages")
            .replace("{{URL}}", "")
            .replace("{{TODAY}}", &chrono::Utc::now().format("%Y-%m-%d").to_string())
            .replace("{{MESSAGES_JSON}}", &serde_json::to_string_pretty(&input).unwrap_or_default());
        let out = run_job(runner, "Read questions", &p, &schema, &images)?;
        for r in out["messages"].as_array().into_iter().flatten() {
            let Some(m) = msgs.iter_mut().find(|m| Some(m.key.as_str()) == r["id"].as_str()) else { continue };
            for ra in r["attachments"].as_array().into_iter().flatten() {
                let id = ra["id"].as_str().unwrap_or("");
                let Some(a) = m.atts.iter_mut().find(|a| a.id == id || (!id.is_empty() && a.file() == id)) else { continue };
                if let Some(mut rd) = reading_of(ra) {
                    // The summary names the original file, so the reading leads back to it.
                    if !rd.summary.contains(&a.name) {
                        rd.summary = cut(&format!("{}: {}", a.name, rd.summary), MAX_SUMMARY);
                    }
                    a.reading = Some(rd);
                }
            }
        }
        // Asks come from the batch that holds the start of the message; later batches only read its other images.
        let asked: HashSet<&str> = batch.iter().filter(|(_, _, first)| *first).map(|(i, _, _)| msgs[*i].key.as_str()).collect();
        for a in out["asks"].as_array().into_iter().flatten() {
            let id = a["id"].as_str().unwrap_or("");
            let base = id.split('#').next().unwrap_or(id);
            let base = if msgs.iter().any(|m| m.key == id) { id } else { base };
            let Some(m) = msgs.iter().find(|m| m.key == base && asked.contains(m.key.as_str())) else { continue };
            // An ask quote must be words of the message; else the whole message is the quote.
            let q = a["quote"].as_str().unwrap_or("").trim();
            let quote = if !q.is_empty() && squash(&m.text).contains(&squash(q)) { q.to_string() } else { m.text.clone() };
            let n = if id.contains('#') { id.rsplit('#').next().unwrap_or("1").to_string() } else { "1".into() };
            asks.push((format!("{}#{n}", m.key), quote, reading_of(&a["attachment"])));
        }
    }
    Ok(asks)
}

const MODEL_FLAGS: [LedgerFlag; 6] = [LedgerFlag::Conflict, LedgerFlag::Ambiguous, LedgerFlag::Duplicate, LedgerFlag::Reversed, LedgerFlag::Partial, LedgerFlag::Mismatch];

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n { format!("{}…", t.trim_end()) } else { t }
}

pub fn day(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.format("%-d %b %Y %H:%M").to_string()).unwrap_or_else(|_| iso.to_string())
}

pub fn run_check(mut job: CheckJob) -> CheckResult {
    let mut res = CheckResult { local: job.local.clone(), ..Default::default() };
    let board = job.board.clone();
    let model = job.target.as_ref().map(|t| t.model.clone()).unwrap_or_else(|| PLAIN.into());
    // 1. Gather every message, newest first.
    let mut msgs: Vec<Msg> = Vec::new();
    for map in board.maps.values() {
        let session = match map.source {
            MapSource::Figma => job.figma.as_mut(),
            MapSource::Notion => job.notion.as_mut(),
            _ => None,
        };
        let Some(mcp) = session else {
            if matches!(map.source, MapSource::Figma | MapSource::Notion) {
                res.errors.push(format!("{}: connect {} in Context to read its comments.", map.title, crate::maps::source_word(map.source)));
            }
            continue;
        };
        let got = if map.source == MapSource::Figma { figma_messages(mcp, map) } else { notion_messages(mcp, map) };
        match got {
            Ok(m) => msgs.extend(m),
            Err(McpError::NeedsAuth) => res.errors.push(format!("Sign in to {} again in Context.", crate::maps::source_word(map.source))),
            Err(e) => res.errors.push(format!("{}: {e}", map.title)),
        }
    }
    if let Some(m) = &job.figma {
        res.figma_auth = m.auth_updated.then(|| m.auth.clone());
    }
    if let Some(m) = &job.notion {
        res.notion_auth = m.auth_updated.then(|| m.auth.clone());
    }
    // Linear tickets, read by plain code: compared with the design below (step 4).
    let tickets = job.linear.as_mut().map(|mcp| {
        let got = linear_tickets(mcp);
        res.linear_auth = mcp.auth_updated.then(|| mcp.auth.clone());
        got
    });
    let tickets = match tickets {
        Some(Ok(t)) => Some(t),
        Some(Err(McpError::NeedsAuth)) => {
            res.errors.push("Sign in to Linear again in Context.".into());
            None
        }
        Some(Err(e)) => {
            res.errors.push(format!("Linear: {e}"));
            None
        }
        None => None,
    };
    msgs.extend(email_messages(&job.data_dir, &job.local.emails, &mut res.errors));
    msgs.sort_by(|a, b| b.at.cmp(&a.at).then(a.key.cmp(&b.key)));
    let mut dedup = HashSet::new();
    msgs.retain(|m| dedup.insert(m.key.clone()));
    for m in &msgs {
        if m.email_ref.is_some() {
            for a in &m.atts {
                res.local.atts.insert(a.id.clone(), a.path.display().to_string());
            }
        }
        if let Some(r) = &m.email_ref {
            res.local.refs.insert(format!("{}|{}", m.author, m.at), r.clone());
        }
    }
    let by_key: HashMap<String, Msg> = msgs.iter().map(|m| (m.key.clone(), m.clone())).collect();
    let mut fresh: Vec<Msg> = msgs.iter().filter(|m| !job.local.seen.contains(&m.key)).cloned().collect();

    // Every item this check may touch, by id.
    let mut pool: BTreeMap<String, LedgerItem> = board.ledger.clone();
    let mut touched: BTreeSet<String> = BTreeSet::new();
    let mut crops: Vec<(String, Vec<u8>)> = Vec::new();

    // 2. Model steps, only when something is new.
    if !fresh.is_empty() {
        match &job.target {
            None => res.errors.push("Connect T3 Code first: new messages are read by your own agent.".into()),
            Some(target) => {
                let cancel = AtomicBool::new(false);
                let runner = JobRunner { t3: &job.t3, target, rungs: &job.rungs, cancel: &cancel, started: job.started.clone(), threads: job.threads.clone() };
                res.collect = fresh.iter().map(|m| m.key.clone()).collect();
                match collect(&runner, &mut fresh) {
                    Err(e) => res.errors.push(format!("Reading new messages failed: {e}")),
                    Ok(asks) => {
                        // Every attachment's reading is kept, linked to its message and file, whether or not it holds an ask.
                        for a in fresh.iter().flat_map(|m| &m.atts) {
                            if let Some(r) = &a.reading {
                                res.local.readings.insert(a.id.clone(), r.clone());
                            }
                        }
                        for (key, quote, reading) in asks {
                            let base = key.rsplit_once('#').map(|(b, _)| b).unwrap_or(&key);
                            let Some(m) = fresh.iter().find(|m| m.key == base) else { continue };
                            // "qa" keeps asks apart from the "qd", "qm" and "qx" items whatever the hash starts with.
                            let id = format!("qa{}", hex(&key, 24));
                            if pool.contains_key(&id) {
                                continue;
                            }
                            let mut ask = m.proof();
                            ask.quote = cut(&quote, MAX_QUOTE);
                            // The attachment that holds the ask, else the message's first reading.
                            if reading.is_some() {
                                ask.attachment = reading;
                            }
                            let (region, scope) = place(&board, m);
                            if let (Some(pin), Some(frame), Some(map)) = (m.pin, m.frame_id.as_deref(), m.map_id.as_deref()) {
                                let png = figma::cached_image(&job.data_dir, map, frame, None).and_then(|p| std::fs::read(p).ok());
                                if let Some(c) = png.and_then(|p| crop_png(&p, pin)) {
                                    let cid = format!("c{}", hex(&id, 40));
                                    save_crop(&job.data_dir, &cid, &c);
                                    crops.push((cid.clone(), c));
                                    ask.crop = Some(cid);
                                }
                            }
                            let mut item = new_item(id.clone(), ask, &board, region, scope, &job.me, &model);
                            item.closed_in_source = m.closed;
                            res.local.origin.insert(id.clone(), m.key.clone());
                            touched.insert(id.clone());
                            pool.insert(id, item);
                        }
                        // 3. Link newer messages to open asks, newest first.
                        let mut asks: Vec<&LedgerItem> = pool.values().filter(|i| is_open(i) && !is_companion(i) && !i.id.starts_with("qd") && !is_plain_record(&i.id)).collect();
                        asks.sort_by(|a, b| b.ask.at.cmp(&a.ask.at));
                        res.link_asks = asks.iter().map(|i| i.id.clone()).collect();
                        res.link_candidates = fresh.iter().map(|m| m.key.clone()).collect();
                        if !asks.is_empty() {
                            let (prompt, schema) = job_parts(LINK_MD);
                            let ask_json: Vec<Value> = asks
                                .iter()
                                .map(|i| json!({ "id": i.id, "quote": i.ask.quote, "author": i.ask.author, "at": i.ask.at, "source": source_word(i.ask.source).to_lowercase(), "sourceOwner": i.ask.author, "frameId": i.ask.frame_id, "frameMissing": orphaned(&board, i), "closedInSource": i.closed_in_source, "replyToId": res.local.origin.get(&i.id).and_then(|k| by_key.get(k)).and_then(|m| m.reply_to.clone()), "messageId": res.local.origin.get(&i.id) }))
                                .collect();
                            let cand_json: Vec<Value> = fresh
                                .iter()
                                .map(|m| json!({ "id": m.key, "quote": m.text, "author": m.author, "at": m.at, "source": m.source.map(source_word).unwrap_or("Email").to_lowercase(), "sourceOwner": m.author, "replyToId": m.reply_to, "attachments": m.atts.iter().filter_map(|a| a.reading.as_ref().map(|r| json!({ "id": a.id, "name": a.name, "text": r.text, "summary": r.summary }))).collect::<Vec<_>>() }))
                                .collect();
                            let dec_json: Vec<Value> = board.decisions.values().filter(|d| d.outcome != DecisionOutcome::Rejected).map(|d| json!({ "id": d.id, "text": d.text, "why": d.why, "at": d.at })).collect();
                            let p = prompt
                                .replace("{{TODAY}}", &chrono::Utc::now().format("%Y-%m-%d").to_string())
                                .replace("{{ASKS_JSON}}", &serde_json::to_string_pretty(&ask_json).unwrap_or_default())
                                .replace("{{CANDIDATES_JSON}}", &serde_json::to_string_pretty(&cand_json).unwrap_or_default())
                                .replace("{{DECISIONS_JSON}}", &serde_json::to_string_pretty(&dec_json).unwrap_or_default());
                            match run_job(&runner, "Link answers", &p, &schema, &[]) {
                                Err(e) => res.errors.push(format!("Linking answers failed: {e}")),
                                Ok(out) => apply_links(&out, &board, &job, &model, &fresh, &mut pool, &mut touched, &mut crops, &mut res),
                            }
                        }
                    }
                }
            }
        }
        if res.errors.iter().all(|e| !e.starts_with("Reading") && !e.starts_with("Connect T3")) {
            res.local.seen.extend(fresh.iter().map(|m| m.key.clone()));
        }
    }

    // 4. Plain-code records: near-duplicate pages, and a done branch whose screen changed after it was closed.
    for map in board.maps.values().filter(|m| m.source == MapSource::Notion) {
        for item in map.items.values() {
            let Some(other) = item.duplicate_of.as_ref().and_then(|o| map.items.get(o)) else { continue };
            let (a, b) = if item.id < other.id { (item, other) } else { (other, item) };
            let id = format!("qd{}", hex(&format!("{}/{}/{}", map.id, a.id, b.id), 24));
            if pool.contains_key(&id) {
                continue;
            }
            let last = if a.edited_at >= b.edited_at { a } else { b };
            let ask = Proof {
                quote: cut(&format!("Two pages look like copies of each other: \"{}\" and \"{}\". Which one is the main copy?", a.title, b.title), MAX_QUOTE),
                author: BOT.into(),
                at: norm_at(&last.edited_at),
                url: safe_url(&last.url),
                source: ProofSource::Notion,
                attachment: None,
                frame_id: None,
                crop: None,
            };
            let refs = [format!("{}/{}", map.id, a.id), format!("{}/{}", map.id, b.id)];
            let scope: Vec<String> = board.cards.values().filter_map(ThreadCard::from_json).filter(|c| c.scope.sources.iter().any(|s| *s == map.id || refs.contains(s))).map(|c| c.id).take(MAX_LIST).collect();
            let mut it = new_item(id.clone(), ask, &board, None, scope, &job.me, PLAIN);
            it.owner_id = board.owner_id.clone().filter(|o| board.members.contains_key(o));
            it.flags = vec![LedgerFlag::Duplicate];
            it.candidates = refs.to_vec();
            it.raised_by = BOT.into();
            // The lead is asked to pick one, like a conflict.
            if !res.local.raised.contains(&id) {
                res.raise.push((id.clone(), format!("Two pages look like copies of the final spec: \"{}\" and \"{}\". \"{}\" was edited last. Please pick the main copy. [question {id}]", a.title, b.title, last.title)));
            }
            touched.insert(id.clone());
            pool.insert(id, it);
        }
    }
    for r in board.regions.values() {
        let Some(card) = r.card_id.as_ref().and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json) else { continue };
        let Some(closed) = card.closed.as_ref().filter(|c| c.as_ == CloseAs::Done) else { continue };
        let Some((_, frame)) = frame_item(&board, Some(r), &r.frame_id) else { continue };
        if frame.ingested.at <= closed.at {
            continue;
        }
        let id = format!("qm{}", hex(&format!("{}/{}", r.id, frame.ingested.at), 24));
        if pool.contains_key(&id) {
            continue;
        }
        let ask = Proof {
            quote: format!("\"{}\" was marked done on {}, but its screen \"{}\" changed after that.", card.title, day(&closed.at), frame.title),
            author: BOT.into(),
            at: norm_at(&frame.ingested.at),
            url: safe_url(&frame.url),
            source: ProofSource::Figma,
            attachment: None,
            frame_id: Some(r.frame_id.clone()),
            crop: None,
        };
        let mut it = new_item(id.clone(), ask, &board, Some(r.id.clone()), vec![card.id.clone()], &job.me, PLAIN);
        it.flags = vec![LedgerFlag::Mismatch];
        it.raised_by = BOT.into();
        touched.insert(id.clone());
        pool.insert(id, it);
    }
    if let Some(tickets) = &tickets {
        ticket_records(&board, tickets, &job.me, &mut pool, &mut touched);
    }

    // 5. Plain-code facts on every item: closed in the source, frame removed, branch done, owner.
    let ids: Vec<String> = pool.keys().cloned().collect();
    for id in ids {
        let snapshot = pool[&id].clone();
        let mut it = snapshot.clone();
        if let Some(m) = res.local.origin.get(&id).and_then(|k| by_key.get(k)) {
            it.closed_in_source = m.closed;
        }
        let mut flags: Vec<LedgerFlag> = it.flags.iter().copied().filter(|f| !PLAIN_FLAGS.contains(f) || (*f == LedgerFlag::Mismatch && is_plain_record(&id))).collect();
        for f in flags_of(&board, &it) {
            if PLAIN_FLAGS.contains(&f) && !flags.contains(&f) {
                flags.push(f);
            }
        }
        it.flags = flags;
        if it != snapshot {
            if !touched.contains(&id) || it.ingested.by != job.me {
                it.ingested = ingested(&job.me, &it.ingested.model);
            }
            touched.insert(id.clone());
            pool.insert(id, it);
        }
    }
    res.items = touched.iter().filter_map(|id| pool.get(id).cloned()).map(trim).collect();
    res.uploads = crops;
    res
}

/// Caps every text and list to what the room accepts.
fn trim(mut i: LedgerItem) -> LedgerItem {
    let fix = |p: &mut Proof| {
        p.quote = cut(&p.quote, MAX_QUOTE);
        p.author = cut(&p.author, MAX_NAME);
        p.at = cut(&p.at, 40);
        p.url = safe_url(&p.url);
        if let Some(a) = p.attachment.as_mut() {
            a.text = cut(&a.text, MAX_ATT_TEXT);
            a.summary = cut(&a.summary, MAX_SUMMARY);
            a.url = safe_url(&a.url);
        }
    };
    fix(&mut i.ask);
    if let Some(a) = i.answer.as_mut() {
        fix(&mut a.proof);
        a.why = cut(&a.why, MAX_WHY);
    }
    i.raised_by = cut(&i.raised_by, MAX_NAME);
    let mut seen: Vec<LedgerFlag> = Vec::new();
    i.flags.retain(|f| {
        let fresh = !seen.contains(f);
        seen.push(*f);
        fresh
    });
    i.flags.truncate(8);
    i.candidates.truncate(MAX_LIST);
    i.scope.truncate(MAX_LIST);
    i
}

#[allow(clippy::too_many_arguments)]
fn apply_links(out: &Value, board: &Board, job: &CheckJob, model: &str, fresh: &[Msg], pool: &mut BTreeMap<String, LedgerItem>, touched: &mut BTreeSet<String>, crops: &mut Vec<(String, Vec<u8>)>, res: &mut CheckResult) {
    // A message id, or an attachment id ("<message key>@<n>") when the answer is inside that attachment.
    let find = |id: Option<&str>| -> Option<(&Msg, Option<&Att>)> {
        let id = id?;
        if let Some(m) = fresh.iter().find(|m| m.key == id) {
            return Some((m, None));
        }
        fresh.iter().find_map(|m| m.atts.iter().find(|a| a.id == id).map(|a| (m, Some(a))))
    };
    let msg = |id: Option<&str>| find(id).map(|(m, _)| m);
    // An answer read from an attachment keeps that attachment as its proof: its reading, and the image stored like a crop.
    // The exact answer sentences when the agent copied them word for word; else the whole message.
    let answer_of = |m: &Msg, att: Option<&Att>, quote: Option<&str>, why: &str, sure: bool, left: &str, crops: &mut Vec<(String, Vec<u8>)>| {
        let mut p = m.proof();
        let q = quote.map(str::trim).filter(|q| !q.is_empty());
        let in_body = q.is_some_and(|q| p.quote.contains(q));
        if let Some(q) = q.filter(|_| in_body) {
            p.quote = q.to_string();
        }
        // Which attachment: the one the agent named, else the one whose text holds the quoted answer, else (when the
        // answer is not in the body) the first one read.
        let att = att
            .or_else(|| q.and_then(|q| m.atts.iter().find(|a| a.reading.as_ref().is_some_and(|r| squash(&r.text).contains(&squash(q))))))
            .or_else(|| m.atts.iter().find(|a| a.reading.is_some()).filter(|_| !in_body));
        p.attachment = None;
        if let Some(a) = att {
            p.attachment = a.reading.clone();
            if let Some(png) = a.is_image().then(|| image_png(&a.path)).flatten() {
                let cid = format!("c{}", hex(&a.id, 40));
                save_crop(&job.data_dir, &cid, &png);
                if !crops.iter().any(|(c, _)| *c == cid) {
                    crops.push((cid.clone(), png));
                }
                p.crop = Some(cid);
            }
        }
        LedgerAnswer { proof: p, why: cut(why, MAX_WHY), sure, left: cut(left, MAX_WHY) }
    };
    for l in out["links"].as_array().into_iter().flatten() {
        let Some(id) = l["askId"].as_str().map(String::from) else { continue };
        let Some(mut it) = pool.get(&id).cloned() else { continue };
        let before = it.clone();
        let is_new = !board.ledger.contains_key(&id);
        let mut flags: Vec<LedgerFlag> = l["flags"].as_array().into_iter().flatten().filter_map(|f| serde_json::from_value::<LedgerFlag>(f.clone()).ok()).filter(|f| MODEL_FLAGS.contains(f)).collect();
        let ans = find(l["answerMessageId"].as_str()).filter(|(m, _)| it.ask.at.is_empty() || m.at > it.ask.at);
        let why = l["why"].as_str().unwrap_or("");
        // What a partial answer leaves open; the reason stands in when the agent left it empty.
        let left = l["left"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(why);
        let sure = l["sure"].as_bool().unwrap_or(false) && !flags.iter().any(|f| matches!(f, LedgerFlag::Ambiguous | LedgerFlag::Conflict | LedgerFlag::Partial));
        match (l["state"].as_str(), ans) {
            (Some("answered"), Some((m, a))) if !flags.contains(&LedgerFlag::Partial) => {
                it.state = LedgerState::Answered;
                it.answer = Some(answer_of(m, a, l["answerQuote"].as_str(), why, sure, "", crops));
            }
            // Answers only part: the item stays open for the part that is left, which it shows.
            (_, Some((m, a))) if flags.contains(&LedgerFlag::Partial) => {
                it.state = LedgerState::Open;
                it.answer = Some(answer_of(m, a, l["answerQuote"].as_str(), why, false, left, crops));
            }
            _ if is_new => {
                flags.retain(|f| matches!(f, LedgerFlag::Duplicate | LedgerFlag::Mismatch));
            }
            _ => continue,
        }
        let known = |c: &&str| pool.contains_key(*c);
        it.candidates = if flags.contains(&LedgerFlag::Ambiguous) || flags.contains(&LedgerFlag::Duplicate) {
            let mut c: Vec<String> = l["candidates"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).filter(known).map(String::from).collect();
            if flags.contains(&LedgerFlag::Ambiguous) && !c.contains(&id) {
                c.insert(0, id.clone());
            }
            c
        } else {
            vec![]
        };
        if flags.contains(&LedgerFlag::Ambiguous) && it.candidates.len() < 2 {
            flags.retain(|f| *f != LedgerFlag::Ambiguous);
            it.candidates.clear();
        }
        match l["decisionId"].as_str().filter(|d| board.decisions.contains_key(*d)) {
            // Only a sure link may say a logged decision was reversed; an ambiguous reply must not.
            Some(d) if flags.contains(&LedgerFlag::Reversed) && !flags.contains(&LedgerFlag::Ambiguous) => it.decision_id = Some(d.to_string()),
            _ => flags.retain(|f| *f != LedgerFlag::Reversed),
        }
        // The other side of a conflict, shown beside the answer.
        let others: Vec<&Msg> = l["conflictWith"].as_array().into_iter().flatten().filter_map(|v| msg(v.as_str())).filter(|m| ans.is_some_and(|(a, _)| a.key != m.key)).collect();
        if flags.contains(&LedgerFlag::Conflict) && others.is_empty() {
            flags.retain(|f| *f != LedgerFlag::Conflict);
        }
        for o in &others {
            let cid = format!("qx{}", hex(&format!("{id}/{}", o.key), 24));
            let mut c = new_item(cid.clone(), o.proof(), board, it.region_id.clone(), it.scope.clone(), &job.me, model);
            c.state = LedgerState::Superseded;
            c.owner_id = None;
            c.flags = vec![LedgerFlag::Conflict];
            c.candidates = vec![id.clone()];
            touched.insert(cid.clone());
            pool.insert(cid, c);
        }
        if flags.contains(&LedgerFlag::Conflict) && !res.local.raised.contains(&id) {
            if let (Some(a), Some(b)) = (it.answer.as_ref(), others.first()) {
                let note = format!(
                    "Two sources disagree. Asked: \"{}\" ({}). One says: \"{}\" ({}, {}). Another says: \"{}\" ({}, {}). Please pick one. [question {}]",
                    short(&it.ask.quote, 90),
                    it.ask.author,
                    short(&a.proof.quote, 80),
                    a.proof.author,
                    day(&a.proof.at),
                    short(&b.text, 80),
                    b.author,
                    day(&b.at),
                    id
                );
                res.raise.push((id.clone(), note));
            }
        }
        // Model flags replace the old model flags; plain-code flags are set later.
        let mut all: Vec<LedgerFlag> = it.flags.iter().copied().filter(|f| PLAIN_FLAGS.contains(f) && !(*f == LedgerFlag::Mismatch && !is_plain_record(&id))).collect();
        all.extend(flags);
        it.flags = all;
        if it != before {
            it.ingested = ingested(&job.me, model);
            touched.insert(id.clone());
            pool.insert(id, it);
        }
    }
}

// ---------- the app side ----------

impl CollabCore {
    fn questions_file(&self) -> Option<String> {
        self.board.as_ref().map(|b| format!("questions-{}.json", hex(&b.id, 16)))
    }

    /// Loads this member's local ledger state for the open board.
    pub fn questions_local(&mut self) -> &mut Local {
        let board = self.board.as_ref().map(|b| b.id.clone());
        if self.questions.local_board != board {
            self.questions.local = self.questions_file().map(|f| store::read(&self.cfg.data_dir, &f)).unwrap_or_default();
            self.questions.local_board = board;
        }
        &mut self.questions.local
    }

    fn save_questions_local(&self) {
        if let Some(f) = self.questions_file() {
            let _ = store::write(&self.cfg.data_dir, &f, &self.questions.local);
        }
    }

    /// An email thread file (.eml, .txt or .pdf) joins this member's sources; the next check reads it.
    pub fn add_email_file(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<String, String> {
        if self.board.is_none() {
            return Err("Open a board first".into());
        }
        let msgs = email::parse_file(&path)?;
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let dir = self.cfg.data_dir.join("questions").join("emails");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("email").to_string();
        let keep = dir.join(format!("{}-{name}", hex(&store::sha256_hex(&bytes), 12)));
        std::fs::write(&keep, &bytes).map_err(|e| e.to_string())?;
        let keep = keep.display().to_string();
        let local = self.questions_local();
        if !local.emails.contains(&keep) {
            local.emails.push(keep);
        }
        self.save_questions_local();
        self.toast(format!("Added {name}: {} messages. Check sources to read them.", msgs.len()), cx);
        Ok(msgs.first().map(|m| m.id.clone()).unwrap_or_default())
    }

    pub fn pick_email_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Add email threads".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |s, cx| {
                for p in paths {
                    if let Err(e) = s.add_email_file(p, cx) {
                        s.toast(e, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn direct_session(&self, source: ContextSource) -> Option<McpSession> {
        let a = adapter_for(source);
        match a.mcp_support() {
            McpSupport::Supported { endpoint, .. } => self.context_auth.get(a.key()).cloned().map(|auth| McpSession::new(endpoint, auth)),
            _ => None,
        }
    }

    fn agent_target(&self, model: &Model) -> AgentTarget {
        AgentTarget {
            provider_instance_id: model.instance_id.clone(),
            model: model.model.clone(),
            project_id: self.board.as_ref().and_then(|b| b.project.as_ref()).map(|p| p.id.clone()),
            display_name: t3::agent_display_name(&model.instance_id),
            ..Default::default()
        }
    }

    /// Check sources: gather, read what is new with the person's own agent, link answers, send the records.
    pub fn check_questions(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.clone() else { return };
        if self.questions.busy {
            return;
        }
        let model = self.can_send_to_agent().then(|| self.map_model()).flatten();
        let local = self.questions_local().clone();
        let job = CheckJob {
            board,
            me: self.my_id().to_string(),
            data_dir: self.cfg.data_dir.clone(),
            t3: self.t3.clone(),
            target: model.as_ref().map(|m| self.agent_target(m)),
            rungs: model.as_ref().map(|m| t3::ladder(&self.models, &self.agent_target(m))).unwrap_or_default(),
            figma: self.direct_session(ContextSource::Figma),
            notion: self.direct_session(ContextSource::Notion),
            linear: self.direct_session(ContextSource::Linear).filter(|_| self.context_auth.get("linear").is_some_and(|a| a.access_token().is_some())),
            local,
            started: self.questions.jobs_started.clone(),
            threads: self.questions.job_threads.clone(),
        };
        self.questions.busy = true;
        self.questions.error = None;
        self.questions.refused = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { run_check(job) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| s.finish_check(res, cx));
        })
        .detach();
    }

    fn finish_check(&mut self, res: CheckResult, cx: &mut Context<Self>) {
        self.questions.busy = false;
        self.questions.checks += 1;
        self.questions.last_collect = res.collect;
        self.questions.last_link_asks = res.link_asks;
        self.questions.last_link_candidates = res.link_candidates;
        if let Some(a) = res.figma_auth {
            self.context_auth.insert("figma".into(), a);
        }
        if let Some(a) = res.notion_auth {
            self.context_auth.insert("notion".into(), a);
        }
        if let Some(a) = res.linear_auth {
            self.context_auth.insert("linear".into(), a);
        }
        let _ = store::write(&self.cfg.data_dir, "context-auth.json", &self.context_auth);
        self.questions.error = (!res.errors.is_empty()).then(|| res.errors.join(" "));
        for chunk in res.items.chunks(PUT_BATCH) {
            self.send(Op::LedgerPut { items: chunk.to_vec(), remove: vec![] }, cx);
        }
        // Conflicts and duplicate pages go to the board owner as an ask on the root card.
        let owner = self.board.as_ref().and_then(|b| b.owner_id.clone()).filter(|o| o != self.my_id());
        let mut local = res.local;
        for (id, note) in res.raise {
            let Some(owner) = owner.clone() else { continue };
            let scope = res.items.iter().find(|i| i.id == id).map(|i| i.scope.clone()).unwrap_or_default();
            let Some(card) = self.ask_card(&scope) else { continue };
            let ask = Ask { id: uuid::Uuid::new_v4().to_string(), card_id: card, from: self.my_id().into(), to: Some(owner), note: note.chars().take(MAX_NOTE).collect(), at: t3::now_iso() };
            if self.send(Op::AskAdd { ask }, cx) {
                local.raised.insert(id);
            }
        }
        self.questions.local = local;
        self.save_questions_local();
        if let (Some(tr), false) = (self.transport.clone(), res.uploads.is_empty()) {
            let (done, errors) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::new())));
            cx.background_executor().spawn(async move { upload_raws(tr, res.uploads, done, errors) }).detach();
        }
        cx.notify();
    }

    /// Where an ask about an item goes: its first open branch, else the first open root card.
    /// The first open thread in the item's scope, else the open root thread.
    fn ask_card(&self, scope: &[String]) -> Option<String> {
        let board = self.board.as_ref()?;
        let open = |id: &str| board.cards.get(id).and_then(ThreadCard::from_json).filter(|c| c.kind == "thread" && c.closed.is_none());
        scope.iter().find_map(|c| open(c)).or_else(|| board.cards.values().filter_map(ThreadCard::from_json).find(|c| c.parent_id.is_none() && c.kind == "thread" && c.closed.is_none())).map(|c| c.id)
    }

    fn item(&self, id: &str) -> Option<LedgerItem> {
        self.board.as_ref()?.ledger.get(id).cloned()
    }

    fn put_items(&mut self, items: Vec<LedgerItem>, cx: &mut Context<Self>) -> bool {
        let me = self.my_id().to_string();
        let items: Vec<LedgerItem> = items
            .into_iter()
            .map(|mut i| {
                i.ingested = Ingested { by: me.clone(), model: i.ingested.model.clone(), at: t3::now_iso() };
                trim(i)
            })
            .collect();
        self.send(Op::LedgerPut { items, remove: vec![] }, cx)
    }

    /// Confirm keeps the answer and logs a decision (the room does that); Reject returns the item to open.
    pub fn confirm_item(&mut self, id: String, accept: bool, cx: &mut Context<Self>) {
        self.send(Op::LedgerConfirm { id, accept }, cx);
        cx.notify();
    }

    /// A person picks which ask an unclear reply answers: that one is confirmed, the others return to open.
    pub fn pick_candidate(&mut self, id: String, chosen: String, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let Some(item) = board.ledger.get(&id) else { return };
        let answer = item.answer.clone();
        let mut puts = Vec::new();
        for c in item.candidates.clone() {
            let Some(mut other) = board.ledger.get(&c).cloned() else { continue };
            other.flags.retain(|f| *f != LedgerFlag::Ambiguous);
            other.candidates.clear();
            if c == chosen {
                other.state = LedgerState::Answered;
                other.answer = answer.clone().or(other.answer).map(|mut a| {
                    a.sure = false;
                    a.why = format!("Picked by {} as the question this reply answers.", self.name_of(self.my_id()));
                    a
                });
            } else if other.state == LedgerState::Answered && other.answer.as_ref().is_some_and(|a| !a.sure) {
                other.state = LedgerState::Open;
                other.answer = None;
            }
            puts.push(other);
        }
        if self.put_items(puts, cx) {
            self.send(Op::LedgerConfirm { id: chosen, accept: true }, cx);
        }
        cx.notify();
    }

    pub fn set_item_owner(&mut self, id: String, owner: Option<String>, cx: &mut Context<Self>) {
        self.questions.form = None;
        self.send(Op::LedgerOwner { id, owner_id: owner }, cx);
        cx.notify();
    }

    fn manual_answer(&self, text: &str, why: String) -> LedgerAnswer {
        LedgerAnswer {
            proof: Proof { quote: cut(text, MAX_QUOTE), author: self.name_of(self.my_id()), at: t3::now_iso(), url: String::new(), source: ProofSource::Manual, attachment: None, frame_id: None, crop: None },
            why,
            sure: true,
            left: String::new(),
        }
    }

    fn log_item_decision(&mut self, item: &LedgerItem, text: &str, why: &str, target: DecisionTarget, at: String, cx: &mut Context<Self>) -> Option<String> {
        let decision = Decision {
            id: uuid::Uuid::new_v4().to_string(),
            proposal_id: None,
            ledger_id: Some(item.id.clone()),
            by: self.my_id().into(),
            text: text.chars().take(MAX_TEXT).collect(),
            why: why.chars().take(MAX_TEXT).collect(),
            outcome: DecisionOutcome::Logged,
            target: Some(target),
            possibly_reversed_by: None,
            at,
        };
        let id = decision.id.clone();
        self.send(Op::DecisionAdd { decision }, cx).then_some(id)
    }

    /// A decision made somewhere that left no written answer: log it by hand; the item is then settled by it.
    pub fn settle_with_decision(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.inputs.q_decision.read(cx).value().trim().to_string();
        if text.is_empty() {
            return self.toast("Write what was decided first", cx);
        }
        let Some(mut item) = self.item(&id) else { return };
        let who = self.name_of(self.my_id());
        let answer = self.manual_answer(&text, format!("Settled by a decision that {who} logged by hand."));
        let Some(did) = self.log_item_decision(&item, &text, &format!("Logged by hand by {who}"), DecisionTarget { kind: "ledger".into(), id: id.clone() }, answer.proof.at.clone(), cx) else { return };
        item.state = LedgerState::Superseded;
        item.answer = Some(answer);
        item.decision_id = Some(did);
        self.put_items(vec![item], cx);
        self.questions.form = None;
        self.inputs.q_decision.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    /// Board owner: of two near-duplicate pages, this one is the main copy. Logged as a decision on the page.
    pub fn pick_canonical(&mut self, id: String, page: String, cx: &mut Context<Self>) {
        if !self.is_board_owner() {
            return self.toast("Only the board owner picks the main copy", cx);
        }
        let Some(mut item) = self.item(&id) else { return };
        let title = page_title(self.board.as_ref(), &page).unwrap_or_else(|| page.clone());
        let text = format!("Main copy: \"{title}\"");
        let answer = self.manual_answer(&text, format!("Picked by {}, the board owner.", self.name_of(self.my_id())));
        let Some(did) = self.log_item_decision(&item, &text, "Picked as the main copy of two near-duplicate pages", DecisionTarget { kind: "page".into(), id: page.clone() }, answer.proof.at.clone(), cx) else { return };
        item.state = LedgerState::Superseded;
        item.answer = Some(answer);
        item.decision_id = Some(did);
        self.put_items(vec![item], cx);
        cx.notify();
    }

    /// A comment whose frame is gone: a person closes it by hand.
    pub fn close_orphan(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(mut item) = self.item(&id) else { return };
        item.state = LedgerState::Superseded;
        item.answer = Some(self.manual_answer("Closed by hand: the frame it was pinned to was removed.", format!("Closed by {}.", self.name_of(self.my_id()))));
        self.put_items(vec![item], cx);
        cx.notify();
    }

    /// Moves an item to another region (and its frame); it keeps its stored crop.
    pub fn move_item(&mut self, id: String, region_id: String, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let (Some(mut item), Some(r)) = (board.ledger.get(&id).cloned(), board.regions.get(&region_id).cloned()) else { return };
        item.region_id = Some(r.id.clone());
        item.ask.frame_id = Some(r.frame_id.clone());
        item.scope = r.card_id.iter().cloned().collect();
        item.flags.retain(|f| *f != LedgerFlag::Orphaned);
        self.questions.form = None;
        self.put_items(vec![item], cx);
        cx.notify();
    }

    /// The question, with its proof, for a member (an ask) or as a proposal on a branch the user drives.
    pub fn ask_about_item(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, QForm::Ask { to, proposal })) = self.questions.form.clone() else { return };
        let Some(item) = self.item(&id) else { return };
        let mut extra = self.inputs.q_note.read(cx).value().trim().to_string();
        if !extra.is_empty() {
            extra.push_str("\n\n");
        }
        let proof = format!("About: \"{}\" ({}, {}){}", short(&item.ask.quote, 160), item.ask.author, day(&item.ask.at), if item.ask.url.is_empty() { String::new() } else { format!("\n{}", item.ask.url) });
        let tag = format!("\n[question {}]", item.id);
        let room = MAX_NOTE.saturating_sub(proof.chars().count() + tag.chars().count());
        let note = format!("{}{proof}{tag}", extra.chars().take(room).collect::<String>());
        if proposal {
            let board = self.board.as_ref();
            let card = item.scope.iter().filter_map(|c| self.card(c)).find(|c| self.drives(c)).map(|c| c.id);
            let Some(card) = card else { return self.toast("Send it as a proposal from a branch you build whose scope holds this question", cx) };
            let target = match item.region_id.clone().filter(|r| board.is_some_and(|b| b.regions.contains_key(r))) {
                Some(r) => ProposalTarget { kind: TargetKind::Region, id: r },
                None => return self.toast("Only a question on a screen region can go as a proposal", cx),
            };
            let change = format!("Settle: \"{}\"", short(&item.ask.quote, 300));
            match self.submit_proposal(&card, &change, &note, target, cx) {
                Ok(_) => self.toast("Sent as a proposal", cx),
                Err(e) => return self.toast(e, cx),
            }
        } else {
            let Some(card) = self.ask_card(&item.scope) else { return self.toast("No open thread to ask on", cx) };
            let ask = Ask { id: uuid::Uuid::new_v4().to_string(), card_id: card, from: self.my_id().into(), to, note: note.clone(), at: t3::now_iso() };
            if !self.send(Op::AskAdd { ask }, cx) {
                return;
            }
            self.toast("Asked, with the proof attached", cx);
        }
        self.questions.last_ask_note = Some(note);
        self.questions.form = None;
        self.inputs.q_note.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    /// The driver of a branch sends the item with its proof (and the crop) into the card's own T3 thread.
    pub fn send_item_to_thread(&mut self, id: String, card_id: String, cx: &mut Context<Self>) {
        let (Some(item), Some(card)) = (self.item(&id), self.card(&card_id)) else { return };
        if !self.drives(&card) {
            return self.toast("Only the person building this branch can send it to its thread", cx);
        }
        let Some(t3_ref) = card.t3.clone() else { return self.toast("This branch has no T3 Code thread yet", cx) };
        if !self.can_send_to_agent() {
            return self.toast("Connect T3 Code first", cx);
        }
        let mut msg = format!("Open question from the board ({}):\n\"{}\"\n{}, {}, {}", shown(&item).word(), item.ask.quote, item.ask.author, day(&item.ask.at), source_word(item.ask.source));
        if !item.ask.url.is_empty() {
            msg.push_str(&format!("\nLink: {}", item.ask.url));
        }
        if let Some(a) = &item.answer {
            msg.push_str(&format!("\nAnswer so far: \"{}\" ({}, {}). Why linked: {}", a.proof.quote, a.proof.author, day(&a.proof.at), a.why));
        }
        let crop = item.ask.crop.as_deref().and_then(|c| crop_bytes(&self.cfg.data_dir, self.transport.as_ref(), &item.ingested.by, c));
        self.questions.last_thread_message = Some(msg.clone());
        self.questions.sending = true;
        cx.notify();
        let t3 = self.t3.clone();
        let key = format!("collabcore:question:{}:{}", item.id, uuid::Uuid::new_v4());
        let task = cx.background_executor().spawn(async move {
            match crop {
                Some(png) => t3::send_images(&t3, &t3_ref.thread_id, &msg, &[("question-crop.png".into(), png)]),
                None => t3::send_message(&t3, &t3_ref.thread_id, &msg, &key),
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.questions.sending = false;
                match res {
                    Ok(()) => s.toast("Sent to the branch's thread", cx),
                    Err(e) => s.toast(e.to_string(), cx),
                }
            });
        })
        .detach();
    }

    /// A hard-to-read attachment is read again by a stronger model of the person's own agent.
    pub fn read_again(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(item) = self.item(&id) else { return };
        let strong = self.models.iter().find(|m| m.model.contains("sonnet") || m.model.contains("opus")).cloned().or_else(|| self.models.first().cloned());
        let (Some(model), true) = (strong, self.can_send_to_agent()) else { return self.toast("Connect T3 Code first", cx) };
        let local = self.questions_local().clone();
        let answer_side = item.answer.as_ref().is_some_and(|a| a.proof.attachment.is_some());
        let key = local.refs.iter().find(|(k, _)| {
            let p = if answer_side { &item.answer.as_ref().unwrap().proof } else { &item.ask };
            **k == format!("{}|{}", p.author, p.at)
        });
        let Some((_, r)) = key else { return self.toast("Only the member who added this email can read it again", cx) };
        let mkey = format!("email:{}", r.message_id);
        // The attachment the proof shows (its picture is named after it), else the message's first one.
        let p = if answer_side { &item.answer.as_ref().unwrap().proof } else { &item.ask };
        let mine: Vec<(&String, &String)> = local.atts.iter().filter(|(k, _)| k.strip_prefix(mkey.as_str()).is_some_and(|r| r.starts_with('@'))).collect();
        let Some((att_id, path)) = mine.iter().find(|(k, _)| p.crop.as_deref() == Some(format!("c{}", hex(k, 40)).as_str())).or(mine.first()).map(|(k, v)| ((*k).clone(), (*v).clone())) else {
            return self.toast("The attachment file is not on this computer", cx);
        };
        let target = self.agent_target(&model);
        let t3 = self.t3.clone();
        let (started, threads) = (self.questions.jobs_started.clone(), self.questions.job_threads.clone());
        self.questions.reading = Some(id.clone());
        cx.notify();
        let p = if answer_side { item.answer.clone().unwrap().proof } else { item.ask.clone() };
        let model_name = target.model.clone();
        let task = cx.background_executor().spawn(async move {
            let cancel = AtomicBool::new(false);
            let runner = JobRunner { t3: &t3, target: &target, rungs: &[], cancel: &cancel, started, threads };
            let ext = if path.ends_with(".pdf") { "application/pdf" } else { "image/png" };
            let att = Att { id: att_id, path: PathBuf::from(path), mime: ext.into(), name: String::new(), reading: None };
            let mut msgs = vec![Msg { key: mkey, text: p.quote.clone(), author: p.author.clone(), at: p.at.clone(), source: Some(ProofSource::Email), atts: vec![att], ..Default::default() }];
            collect(&runner, &mut msgs).map(|_| msgs.remove(0).atts.remove(0).reading)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.questions.reading = None;
                match res {
                    Ok(Some(reading)) => {
                        if let Some(mut it) = s.item(&id) {
                            match it.answer.as_mut().filter(|_| answer_side) {
                                Some(a) => a.proof.attachment = Some(reading),
                                None => it.ask.attachment = Some(reading),
                            }
                            it.ingested.model = model_name.clone();
                            s.put_items(vec![it], cx);
                        }
                    }
                    Ok(None) => s.toast("The stronger model found nothing more to read", cx),
                    Err(e) => s.toast(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches crops and screenshots that are not on this computer yet.
    pub fn sync_questions(&mut self, cx: &mut Context<Self>) {
        let (Some(board), Some(tr)) = (self.board.as_ref(), self.transport.clone()) else { return };
        let mut want = Vec::new();
        for i in board.ledger.values() {
            for cid in [i.ask.crop.as_ref(), i.answer.as_ref().and_then(|a| a.proof.crop.as_ref())].into_iter().flatten() {
                if crop_path(&self.cfg.data_dir, cid).is_none() && !self.questions.fetching.contains(cid) {
                    want.push((cid.clone(), i.ingested.by.clone()));
                }
            }
        }
        for (cid, owner) in want {
            self.questions.fetching.insert(cid.clone());
            let (dir, tr) = (self.cfg.data_dir.clone(), tr.clone());
            let task = cx.background_executor().spawn(async move {
                for _ in 0..20 {
                    if crop_bytes(&dir, Some(&tr), &owner, &cid).is_some() {
                        return (cid, true);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                (cid, false)
            });
            cx.spawn(async move |this, cx| {
                let (cid, ok) = task.await;
                let _ = this.update(cx, |s, cx| {
                    if !ok {
                        s.questions.fetching.remove(&cid);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn email_ref(&self, p: &Proof) -> Option<EmailRef> {
        (p.source == ProofSource::Email).then(|| self.questions.local.refs.get(&format!("{}|{}", p.author, p.at)).cloned()).flatten()
    }

    pub fn questions_state(&self) -> Value {
        let Some(board) = self.board.as_ref() else { return json!(null) };
        let items: Vec<Value> = listed(board)
            .into_iter()
            .map(|i| {
                let mut v = item_json(board, i, &self.cfg.data_dir);
                v["ask"]["ref"] = json!(self.email_ref(&i.ask).map(|r| format!("{} in {}", r.message_id, r.file)));
                if let Some(a) = &i.answer {
                    v["answer"]["ref"] = json!(self.email_ref(&a.proof).map(|r| format!("{} in {}", r.message_id, r.file)));
                }
                v
            })
            .collect();
        let by_card: BTreeMap<String, Vec<String>> = board.cards.keys().map(|c| (c.clone(), open_in_scope(board, c).into_iter().map(|i| i.id.clone()).collect())).collect();
        json!({
            "items": items, "openCount": open_count(board), "busy": self.questions.busy, "error": self.questions.error, "refused": self.questions.refused,
            "checks": self.questions.checks, "jobsStarted": self.questions.jobs_started.load(Ordering::Relaxed), "jobThreads": *self.questions.job_threads.lock().unwrap(),
            "lastCollect": self.questions.last_collect, "lastLink": { "asks": self.questions.last_link_asks, "candidates": self.questions.last_link_candidates },
            "emails": self.questions.local.emails.len(), "focus": self.questions.focus, "form": self.questions.form.as_ref().map(|(id, f)| json!({ "id": id, "kind": format!("{f:?}") })),
            "filter": { "state": self.questions.state_filter.map(Shown::key), "source": self.questions.source_filter.map(source_word) },
            "byCard": by_card, "lastThreadMessage": self.questions.last_thread_message, "lastAskNote": self.questions.last_ask_note, "reading": self.questions.reading,
            "model": self.map_model().map(|m| format!("{}/{}", m.instance_id, m.model)),
            "attachments": self.questions.local.readings.iter().map(|(id, r)| json!({ "id": id, "file": self.questions.local.atts.contains_key(id), "text": r.text, "summary": r.summary })).collect::<Vec<_>>(),
            "leftMembers": board.left.iter().filter_map(|id| board.members.get(id).map(|m| m.name.clone())).collect::<Vec<_>>(),
            "linearConnected": self.context_auth.get("linear").is_some_and(|a| a.access_token().is_some()),
        })
    }
}

/// Title of a page by "mapId/itemId".
pub fn page_title(board: Option<&Board>, page: &str) -> Option<String> {
    let (map, item) = page.split_once('/')?;
    board?.maps.get(map)?.items.get(item).map(|i| i.title.clone())
}

pub fn page_item<'a>(board: &'a Board, page: &str) -> Option<&'a MapItem> {
    let (map, item) = page.split_once('/')?;
    board.maps.get(map)?.items.get(item)
}


// ---------- Linear tickets against the design (plain code) ----------

/// A Linear issue, as far as the ledger needs it.
#[derive(Clone, Debug, Default)]
struct Ticket {
    key: String,
    title: String,
    url: String,
    status: String,
    done: bool,
    created: String,
    closed: String,
    /// Figma frames it links to: (file key, node id as "1:10").
    frames: Vec<(String, String)>,
}

/// The Figma frames a text or link names: "figma.com/design/<key>/...?node-id=1-10".
fn figma_frames(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in text.split("https://").skip(1) {
        let url = format!("https://{}", part.split(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '<' | '>')).next().unwrap_or(""));
        let Some(key) = figma::file_key(&url) else { continue };
        let node = url.split(['?', '&']).find_map(|q| q.strip_prefix("node-id=")).map(|n| n.split('#').next().unwrap_or(n).replace("%3A", ":").replace('-', ":"));
        if let Some(node) = node.filter(|n| !n.is_empty()) {
            if !out.contains(&(key.clone(), node.clone())) {
                out.push((key, node));
            }
        }
    }
    out
}

/// Issues from the Linear MCP server (`list_issues`), newest change first.
fn linear_tickets(mcp: &mut McpSession) -> Result<Vec<Ticket>, McpError> {
    let v = mcp_json(&mcp.call_tool("list_issues", json!({ "limit": 100, "orderBy": "updatedAt" }))?);
    let list = match &v {
        Value::Array(a) => a.clone(),
        v => v["issues"].as_array().or_else(|| v["nodes"].as_array()).or_else(|| v["results"].as_array()).cloned().unwrap_or_default(),
    };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    Ok(list
        .iter()
        .map(|i| {
            let state = &i["state"];
            let status = state["name"].as_str().or_else(|| state.as_str()).or_else(|| i["status"].as_str()).unwrap_or("").to_string();
            let kind = state["type"].as_str().unwrap_or("");
            let completed = s(&i["completedAt"]);
            let done = !completed.is_empty() || kind == "completed" || matches!(status.to_lowercase().as_str(), "done" | "completed");
            let links = match &i["attachments"] {
                Value::Array(a) => a.clone(),
                v => v["nodes"].as_array().cloned().unwrap_or_default(),
            };
            let mut text = s(&i["description"]);
            for l in &links {
                text.push(' ');
                text.push_str(l["url"].as_str().unwrap_or(""));
            }
            Ticket {
                key: i["identifier"].as_str().or_else(|| i["id"].as_str()).unwrap_or("").to_string(),
                title: s(&i["title"]),
                url: s(&i["url"]),
                status,
                done,
                created: norm_at(&s(&i["createdAt"])),
                closed: norm_at(&if completed.is_empty() { s(&i["updatedAt"]) } else { completed }),
                frames: figma_frames(&text),
            }
        })
        .filter(|t| !t.key.is_empty())
        .collect())
}

/// When the design of a frame last changed, as far as the board saw it: the refresh that changed it, or None when it
/// has not changed since the map was built.
fn frame_changed(map: &ContextMap, frame: &MapItem) -> Option<String> {
    let built = map.items.values().map(|i| i.ingested.at.as_str()).min()?;
    (frame.ingested.at.as_str() > built).then(|| frame.ingested.at.clone())
}

/// Section 11 row 5: a ticket closed while its frame still shows the old design, or the design changed while its ticket
/// is still open. One record per ticket, region and kind, on the region and its branch, with both links. A record whose
/// ticket and design agree again is settled.
fn ticket_records(board: &Board, tickets: &[Ticket], me: &str, pool: &mut BTreeMap<String, LedgerItem>, touched: &mut BTreeSet<String>) {
    let mut live: BTreeSet<String> = BTreeSet::new();
    for t in tickets {
        for r in board.regions.values() {
            let Some(map) = board.maps.get(&r.map_id).filter(|m| m.source == MapSource::Figma) else { continue };
            if !t.frames.iter().any(|(k, n)| figma::file_key(&map.url).as_deref() == Some(k.as_str()) && *n == r.frame_id) {
                continue;
            }
            let Some(frame) = map.items.get(&r.frame_id) else { continue };
            let changed = frame_changed(map, frame);
            let opened = t.created.as_str();
            let (kind, at, quote) = if t.done && changed.as_deref().is_none_or(|c| c <= opened) {
                ("closed", t.closed.clone(), format!("{} \"{}\" was closed on {}, but the design of \"{}\" has not changed since the ticket was opened on {}.", t.key, t.title, day(&t.closed), frame.title, day(opened)))
            } else if !t.done && let Some(c) = changed.as_deref().filter(|c| *c > opened) {
                ("open", c.to_string(), format!("The design of \"{}\" changed on {}, but {} \"{}\" is still open ({}).", frame.title, day(c), t.key, t.title, if t.status.is_empty() { "not done" } else { &t.status }))
            } else {
                continue;
            };
            let id = format!("ql{}", hex(&format!("{}/{}/{kind}", t.key, r.id), 24));
            live.insert(id.clone());
            if pool.contains_key(&id) {
                continue;
            }
            let ask = Proof { quote: cut(&quote, MAX_QUOTE), author: BOT.into(), at: norm_at(&at), url: safe_url(&t.url), source: ProofSource::Linear, attachment: None, frame_id: Some(r.frame_id.clone()), crop: None };
            let mut it = new_item(id.clone(), ask, board, Some(r.id.clone()), r.card_id.iter().cloned().collect(), me, PLAIN);
            it.flags = vec![LedgerFlag::Mismatch];
            it.raised_by = BOT.into();
            touched.insert(id.clone());
            pool.insert(id, it);
        }
    }
    let settled: Vec<String> = pool.values().filter(|i| is_ticket(i) && is_open(i) && !live.contains(&i.id)).map(|i| i.id.clone()).collect();
    for id in settled {
        let Some(it) = pool.get_mut(&id) else { continue };
        it.state = LedgerState::Superseded;
        it.answer = Some(LedgerAnswer {
            proof: Proof { quote: "The ticket and the design agree now.".into(), author: BOT.into(), at: t3::now_iso(), url: it.ask.url.clone(), source: ProofSource::Linear, attachment: None, frame_id: it.ask.frame_id.clone(), crop: None },
            why: "Checked again: the design changed after the ticket was opened, or the ticket's state changed.".into(),
            sure: true,
            left: String::new(),
        });
        touched.insert(id);
    }
}
