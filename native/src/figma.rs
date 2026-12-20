// Figma maps: read a file's version and frames, keep each frame image, and have the user's own agent describe the frames.
use crate::board::{ContextMap, Ingested, MapItem, MapItemKind};
use crate::maps::{IngestJob, IngestResult, JobRunner, LIST_TREE_MD, MapError, clean_contracts, content_id, cut, job_error, job_parts, safe_url, status_error};
use crate::mcp::{McpError, McpSession};
use crate::sharing::{ContentTransport, FetchRequest};
use crate::store::{self, SourceAuthState};
use crate::t3;
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const DESCRIBE_FRAMES_MD: &str = include_str!("../../skills/collabcore-ingest/jobs/describe-frames.md");
/// T3 Code takes images up to 10 MiB.
pub const MAX_IMAGE: usize = 10 * 1024 * 1024;
/// T3 Code takes 8 attachments per message.
const FRAME_BATCH: usize = 8;
const MAX_FRAMES: usize = 400;
const NODE_CHARS: usize = 12_000;
const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Id prefix of a frame added by hand; a refresh never removes these.
pub const HAND_PREFIX: &str = "img-";

/// One top-level frame of a Figma file.
#[derive(Clone, Debug)]
pub struct Frame {
    pub id: String,
    pub title: String,
    pub url: String,
}

pub struct Tree {
    pub title: String,
    pub version: Option<String>,
    pub frames: Vec<Frame>,
}

/// The file key in a Figma link (`/design/<key>/...`, `/file/<key>/...`).
pub fn file_key(url: &str) -> Option<String> {
    let path = url.split("figma.com/").nth(1)?;
    let mut parts = path.split(['/', '?', '#']);
    let kind = parts.next()?;
    if !matches!(kind, "design" | "file" | "proto" | "board" | "slides" | "make") {
        return None;
    }
    parts.next().filter(|k| !k.is_empty()).map(String::from)
}

/// The link to one frame: the file link with `node-id`.
pub fn frame_url(file_url: &str, node_id: &str) -> String {
    let base = file_url.split(['?', '#']).next().unwrap_or(file_url);
    format!("{base}?node-id={}", node_id.replace(':', "-"))
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&apos;", "'").replace("&amp;", "&")
}

pub(crate) fn attr(tag: &str, key: &str) -> Option<String> {
    let pat = format!(" {key}=\"");
    let s = tag.find(&pat)? + pat.len();
    let e = tag[s..].find('"')? + s;
    Some(unescape(&tag[s..e]))
}

/// Reads the metadata text (XML) of a file: its name, version, and the frames directly under each page.
pub fn parse_metadata(xml: &str) -> Option<Tree> {
    let mut stack: Vec<String> = Vec::new();
    let (mut title, mut version) = (String::new(), None);
    let mut frames = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find('<') {
        let Some(e) = rest[s..].find('>') else { break };
        let inner = &rest[s + 1..s + e];
        rest = &rest[s + e + 1..];
        if inner.starts_with('?') || inner.starts_with('!') {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            let name = name.trim();
            if let Some(i) = stack.iter().rposition(|n| n == name) {
                stack.truncate(i);
            }
            continue;
        }
        let self_close = inner.ends_with('/');
        let name = inner.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_lowercase();
        let tag = format!(" {}", inner.trim_end_matches('/'));
        if matches!(name.as_str(), "file" | "document") && title.is_empty() {
            title = attr(&tag, "name").unwrap_or_default();
            version = attr(&tag, "version").or_else(|| attr(&tag, "lastModified"));
        }
        let parent = stack.last().map(String::as_str);
        if name == "frame" && matches!(parent, Some("page" | "canvas")) && frames.len() < MAX_FRAMES {
            if let Some(id) = attr(&tag, "id") {
                frames.push(Frame { id, title: attr(&tag, "name").unwrap_or_default(), url: String::new() });
            }
        }
        if !self_close {
            stack.push(name);
        }
    }
    (!frames.is_empty() || !title.is_empty()).then_some(Tree { title, version, frames })
}

pub fn is_png(b: &[u8]) -> bool {
    b.len() > 24 && b.starts_with(PNG_SIG)
}

/// Width and height from a PNG header.
pub fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    is_png(b).then(|| (u32::from_be_bytes([b[16], b[17], b[18], b[19]]), u32::from_be_bytes([b[20], b[21], b[22], b[23]])))
}

/// Any image as PNG bytes.
pub fn as_png(b: Vec<u8>) -> Option<Vec<u8>> {
    if is_png(&b) {
        return Some(b);
    }
    let img = image::load_from_memory(&b).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// The PNG, shrunk so its longer side is at most `max_side` (unchanged when it already fits).
pub fn downscale(b: &[u8], max_side: u32) -> Vec<u8> {
    match png_size(b) {
        Some((w, h)) if w.max(h) > max_side => {
            let Ok(img) = image::load_from_memory(b) else { return b.to_vec() };
            let small = img.resize(max_side, max_side, image::imageops::FilterType::Triangle);
            let mut out = std::io::Cursor::new(Vec::new());
            if small.write_to(&mut out, image::ImageFormat::Png).is_ok() { out.into_inner() } else { b.to_vec() }
        }
        _ => b.to_vec(),
    }
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("The image link is not http or https.".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(crate::t3::system_tls()).build().into();
    let mut res = agent.get(url).call().map_err(|e| format!("Couldn't download the frame image: {e}"))?;
    res.body_mut().with_config().limit(MAX_IMAGE as u64).read_to_vec().map_err(|e| format!("Couldn't download the frame image: {e}"))
}

/// The image bytes in a tool answer: inline image data, an image link, or a local file path.
pub fn image_from(v: &Value) -> Result<Vec<u8>, String> {
    let raw = if let Some(d) = v["image"]["data"].as_str() {
        base64::engine::general_purpose::STANDARD.decode(d).map_err(|_| "The frame image was not readable.".to_string())?
    } else if let Some(u) = v["imageUrl"].as_str().filter(|u| !u.is_empty()) {
        download(u)?
    } else if let Some(p) = v["imagePath"].as_str().filter(|p| !p.is_empty()) {
        let meta = std::fs::metadata(p).map_err(|_| "The frame image file is missing.".to_string())?;
        if meta.len() as usize > MAX_IMAGE {
            return Err("The frame image is over 10 MB.".into());
        }
        std::fs::read(p).map_err(|_| "The frame image file is not readable.".to_string())?
    } else if let Some(u) = v.as_str().filter(|u| u.starts_with("http")) {
        download(u)?
    } else {
        return Err("The connector gave no frame image.".into());
    };
    as_png(raw).ok_or_else(|| "The frame image is not a picture.".into())
}

// ---------- local frame cache ----------

fn frames_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("frames")
}

/// The image of this exact version (hash in the name, so a changed frame gets a new path and a fresh image).
pub fn image_path(data_dir: &Path, map_id: &str, frame_id: &str, hash: &str) -> PathBuf {
    frames_dir(data_dir).join(format!("{}-{}.png", crate::maps::cache_key(map_id, frame_id), &hash[..hash.len().min(16)]))
}

/// The last image seen of a frame, kept after the frame is removed.
pub fn latest_path(data_dir: &Path, map_id: &str, frame_id: &str) -> PathBuf {
    frames_dir(data_dir).join(format!("{}.png", crate::maps::cache_key(map_id, frame_id)))
}

fn node_path(data_dir: &Path, map_id: &str, frame_id: &str) -> PathBuf {
    frames_dir(data_dir).join(format!("{}.node.txt", crate::maps::cache_key(map_id, frame_id)))
}

/// Saves a frame image; returns its sha-256.
pub fn save_image(data_dir: &Path, map_id: &str, frame_id: &str, png: &[u8]) -> String {
    let hash = store::sha256_hex(png);
    let _ = std::fs::create_dir_all(frames_dir(data_dir));
    let _ = store::write_bytes_atomic(&image_path(data_dir, map_id, frame_id, &hash), png);
    let _ = store::write_bytes_atomic(&latest_path(data_dir, map_id, frame_id), png);
    hash
}

pub fn read_node(data_dir: &Path, map_id: &str, frame_id: &str) -> Option<String> {
    std::fs::read_to_string(node_path(data_dir, map_id, frame_id)).ok()
}

fn save_node(data_dir: &Path, map_id: &str, frame_id: &str, text: &str) {
    let _ = std::fs::create_dir_all(frames_dir(data_dir));
    let _ = store::write_bytes_atomic(&node_path(data_dir, map_id, frame_id), text.as_bytes());
}

/// Where the image of a frame is on disk: this version, else the last one seen.
pub fn cached_image(data_dir: &Path, map_id: &str, frame_id: &str, hash: Option<&str>) -> Option<PathBuf> {
    if let Some(h) = hash {
        let p = image_path(data_dir, map_id, frame_id, h);
        if p.exists() {
            return Some(p);
        }
        return None;
    }
    let p = latest_path(data_dir, map_id, frame_id);
    p.exists().then_some(p)
}

/// The image bytes of a frame: the local copy, else the content store (checked against the hash).
pub fn frame_image(data_dir: &Path, transport: Option<&Arc<dyn ContentTransport>>, map: &ContextMap, item: &MapItem) -> Option<Vec<u8>> {
    if let Some(p) = cached_image(data_dir, &map.id, &item.id, item.hash.as_deref()) {
        return std::fs::read(p).ok();
    }
    let (cid, hash, tr) = (item.content_id.as_ref()?, item.hash.as_ref()?, transport?);
    let req = FetchRequest {
        item_id: cid.clone(),
        owner_id: map.by.clone(),
        owner_name: String::new(),
        expected_size: 0,
        expected_hash: hash.clone(),
        max_bytes: MAX_IMAGE as u64,
    };
    let bytes = tr.fetch_raw(&req).ok()?;
    if &store::sha256_hex(&bytes) != hash || !is_png(&bytes) {
        return None;
    }
    save_image(data_dir, &map.id, &item.id, &bytes);
    Some(bytes)
}

/// The node data of a frame: the local copy, else the room's copy (checked against the hash), saved locally once read.
pub fn frame_node(data_dir: &Path, transport: Option<&Arc<dyn ContentTransport>>, map: &ContextMap, item: &MapItem) -> Option<String> {
    let local = read_node(data_dir, &map.id, &item.id);
    if local.as_deref().is_some_and(|n| item.node_hash.as_deref().is_none_or(|h| store::sha256_hex(n.as_bytes()) == h)) {
        return local;
    }
    let (cid, hash, tr) = (item.node_content_id.as_ref()?, item.node_hash.as_ref()?, transport?);
    let req = FetchRequest {
        item_id: cid.clone(),
        owner_id: map.by.clone(),
        owner_name: String::new(),
        expected_size: 0,
        expected_hash: hash.clone(),
        max_bytes: MAX_IMAGE as u64,
    };
    let bytes = tr.fetch_raw(&req).ok()?;
    if &store::sha256_hex(&bytes) != hash {
        return local;
    }
    let text = String::from_utf8(bytes).ok()?;
    save_node(data_dir, &map.id, &item.id, &text);
    Some(text)
}

/// Each node in node data: its tag text (attributes and the text after the tag) and, where the tag has
/// x, y, width and height, its bounds in frame coordinates (child positions add up through their parents).
fn nodes_of(text: &str, frame_id: &str) -> (HashMap<String, String>, HashMap<String, [f64; 4]>) {
    let (mut tags, mut bounds) = (HashMap::<String, String>::new(), HashMap::new());
    let mut stack: Vec<(String, f64, f64)> = Vec::new();
    let mut rest = text;
    while let Some(s) = rest.find('<') {
        let Some(e) = rest[s..].find('>') else { break };
        let inner = &rest[s + 1..s + e];
        rest = &rest[s + e + 1..];
        if inner.starts_with('?') || inner.starts_with('!') {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            if let Some(i) = stack.iter().rposition(|(n, _, _)| n == name.trim()) {
                stack.truncate(i);
            }
            continue;
        }
        let name = inner.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string();
        let tag = format!(" {}", inner.trim_end_matches('/'));
        let (px, py) = stack.last().map(|(_, x, y)| (*x, *y)).unwrap_or((0., 0.));
        let num = |k: &str| attr(&tag, k).and_then(|v| v.parse::<f64>().ok());
        let id = attr(&tag, "id").or_else(|| attr(&tag, "data-node-id"));
        // The frame is the origin: its own x and y are its place on the page.
        let (ox, oy) = match (&id, num("x"), num("y")) {
            (Some(i), _, _) if i == frame_id => (0., 0.),
            (_, Some(x), Some(y)) => (px + x, py + y),
            _ => (px, py),
        };
        if let Some(i) = &id {
            let after = rest.split('<').next().unwrap_or("").trim();
            tags.entry(i.clone()).or_default().push_str(&format!("{}|{after};", inner.trim()));
            if let (Some(w), Some(h)) = (num("width"), num("height")) {
                bounds.insert(i.clone(), [ox, oy, w, h]);
            }
        }
        if !inner.ends_with('/') {
            stack.push((name, ox, oy));
        }
    }
    (tags, bounds)
}

/// Bounds [x, y, w, h], as fractions of the frame, of the nodes whose data differs between two reads of one frame.
/// None when that cannot be told: no node changed, the frame itself changed, or a changed node has no bounds.
pub fn changed_rects(old: &str, new: &str, frame_id: &str) -> Option<Vec<[f64; 4]>> {
    let (old_tags, old_bounds) = nodes_of(old, frame_id);
    let (new_tags, new_bounds) = nodes_of(new, frame_id);
    let [_, _, fw, fh] = *new_bounds.get(frame_id)?;
    if fw <= 0. || fh <= 0. {
        return None;
    }
    let mut ids: Vec<&String> = new_tags.keys().chain(old_tags.keys()).filter(|i| new_tags.get(*i) != old_tags.get(*i)).collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() || ids.iter().any(|i| i.as_str() == frame_id) {
        return None;
    }
    let clamp = |v: f64| (v.clamp(0., 1.) * 10_000.).round() / 10_000.;
    ids.iter()
        .take(100)
        .map(|i| {
            let [x, y, w, h] = *new_bounds.get(*i).or_else(|| old_bounds.get(*i))?;
            let (x0, y0) = (clamp(x / fw), clamp(y / fh));
            Some([x0, y0, clamp(w / fw).min(1. - x0), clamp(h / fh).min(1. - y0)])
        })
        .collect()
}

// ---------- ingest ----------

/// What the describe-frames job said about one frame.
#[derive(Default)]
struct Described {
    summary: String,
    contracts: Vec<String>,
    image: Option<Value>,
}

/// One frame read for the job: node data and image when the app read them itself.
struct Read {
    frame: Frame,
    node: Option<String>,
    png: Option<Vec<u8>>,
}

/// Describes frames with the user's own agent, 8 per helper thread, each image attached.
fn describe(r: &JobRunner, url: &str, frames: &[Read], need_connector: bool) -> (HashMap<String, Described>, Option<MapError>) {
    let (prompt, schema) = job_parts(DESCRIBE_FRAMES_MD);
    let mut out = HashMap::new();
    let mut first_err = None;
    let batches: Vec<&[Read]> = frames.chunks(FRAME_BATCH).collect();
    for (bi, batch) in batches.iter().enumerate() {
        let mut images = Vec::new();
        let list: Vec<Value> = batch
            .iter()
            .map(|f| {
                let mut v = json!({ "id": f.frame.id, "title": f.frame.title, "url": f.frame.url });
                if let Some(png) = &f.png {
                    images.push((format!("frame-{}.png", f.frame.id.replace(':', "-")), downscale(png, 2000)));
                    v["image"] = json!(images.len());
                }
                if let Some(n) = &f.node {
                    v["nodeData"] = json!(n.chars().take(NODE_CHARS).collect::<String>());
                }
                v
            })
            .collect();
        let text = prompt.replace("{{URL}}", url).replace("{{FRAMES_JSON}}", &serde_json::to_string_pretty(&list).unwrap_or_default());
        let title = format!("Describe frames: Figma {}/{}", bi + 1, batches.len());
        let res = r.run(&title, &text, &schema, 300, need_connector, &images).and_then(|o| job_error(o, "Figma"));
        let obj = match res {
            Ok(o) => o,
            Err(e) => {
                first_err.get_or_insert(e);
                continue;
            }
        };
        if let Some(e) = status_error(&obj, "Figma").filter(|_| obj["frames"].as_array().is_none_or(|a| a.is_empty())) {
            first_err.get_or_insert(e);
            continue;
        }
        for f in obj["frames"].as_array().into_iter().flatten() {
            let Some(id) = f["id"].as_str() else { continue };
            if f["status"].as_str() != Some("ok") {
                first_err.get_or_insert(MapError::Failed(format!("Frame {id}: {}", f["reason"].as_str().unwrap_or("not read"))));
                continue;
            }
            let image = (f["imageUrl"].is_string() || f["imagePath"].is_string()).then(|| json!({ "imageUrl": f["imageUrl"], "imagePath": f["imagePath"] }));
            out.insert(id.to_string(), Described { summary: cut(f["summary"].as_str().unwrap_or(""), 400), contracts: clean_contracts(&f["contracts"]), image });
        }
    }
    (out, first_err)
}

pub(crate) fn mcp_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v if v["text"].is_string() => v["text"].as_str().unwrap_or("").to_string(),
        v => v.to_string(),
    }
}

/// The agent lists the file's frames with its own Figma connector.
fn list_via_agent(r: &JobRunner, url: &str) -> Result<Tree, MapError> {
    let (prompt, schema) = job_parts(LIST_TREE_MD);
    let prompt = prompt.replace("{{SOURCE}}", "figma").replace("{{URL}}", url).replace("{{MAX_ITEMS}}", &MAX_FRAMES.to_string());
    let obj = job_error(r.run("List map: Figma", &prompt, &schema, 300, true, &[])?, "Figma")?;
    if let Some(e) = status_error(&obj, "Figma") {
        return Err(e);
    }
    let frames = obj["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["kind"].as_str() == Some("frame"))
        .filter_map(|i| Some(Frame { id: i["id"].as_str().filter(|s| !s.is_empty())?.to_string(), title: i["title"].as_str().unwrap_or("").to_string(), url: String::new() }))
        .collect();
    Ok(Tree { title: obj["title"].as_str().unwrap_or("").to_string(), version: obj["version"].as_str().map(String::from), frames })
}

/// Reads the Figma file, compares frames with the stored map, describes the changed ones, and builds the items.
/// Blocking; run it off the UI thread.
pub fn run_figma_ingest(mut job: IngestJob) -> Result<IngestResult, (MapError, Option<SourceAuthState>)> {
    let cancel = AtomicBool::new(false);
    let runner = JobRunner { t3: &job.t3, target: &job.target, rungs: &job.rungs, cancel: &cancel, started: job.started.clone(), threads: job.threads.clone() };
    let old_version = job.existing.as_ref().and_then(|m| m.version.clone());
    let unchanged = |title: String| IngestResult { title, upsert: vec![], remove: vec![], raws: vec![], auth: None, error: None, pages: 0, version: None, unchanged: true, cut: None, stale: vec![] };
    let mut auth = None;
    let reads: Vec<Read>;
    let mut frame_errors: Vec<String> = Vec::new();
    let tree;
    if let Some(mcp) = job.direct.as_mut() {
        let key = file_key(&job.url).ok_or((MapError::Failed("That is not a Figma file link.".into()), None))?;
        let res = read_direct(mcp, &key, &job.url, old_version.as_deref(), &mut frame_errors);
        if mcp.auth_updated {
            auth = Some(mcp.auth.clone());
        }
        match res {
            Ok(None) => return Ok(IngestResult { auth, ..unchanged(String::new()) }),
            Ok(Some((t, r))) => {
                tree = t;
                reads = r;
            }
            Err(McpError::NeedsAuth) => return Err((MapError::NeedsSignIn("Figma".into()), auth)),
            Err(e) => return Err((MapError::Failed(format!("Couldn't read Figma: {e}")), auth)),
        }
    } else {
        let mut t = list_via_agent(&runner, &job.url).map_err(|e| (e, None))?;
        if t.version.is_some() && t.version == old_version {
            return Ok(unchanged(t.title));
        }
        for f in &mut t.frames {
            f.url = frame_url(&job.url, &f.id);
        }
        reads = t.frames.iter().map(|f| Read { frame: f.clone(), node: None, png: None }).collect();
        tree = t;
    }
    if tree.frames.is_empty() {
        return Err((MapError::Failed("The file has no frames.".into()), auth));
    }
    let old_items = job.existing.as_ref().map(|m| m.items.clone()).unwrap_or_default();
    // Direct: compare image and node data before any model work. Agent: the agent reads every frame, then compare.
    let direct = job.direct.is_some();
    let to_describe: Vec<Read> = if direct {
        reads
            .into_iter()
            .filter(|r| {
                let Some(old) = old_items.get(&r.frame.id) else { return true };
                let hash = r.png.as_deref().map(store::sha256_hex);
                let node_same = r.node.as_deref().is_none_or(|n| read_node(&job.data_dir, &job.map_id, &r.frame.id).is_none_or(|o| o == n));
                hash != old.hash || !node_same
            })
            .collect()
    } else {
        reads
    };
    let (described, err) = if to_describe.is_empty() { (HashMap::new(), None) } else { describe(&runner, &job.url, &to_describe, !direct) };
    let now = t3::now_iso();
    let edited = tree.version.clone().unwrap_or_else(|| now.clone());
    let mut upsert = Vec::new();
    let mut raws = Vec::new();
    let mut missing = 0;
    for r in to_describe {
        let Some(d) = described.get(&r.frame.id) else {
            missing += 1;
            continue;
        };
        let png = match r.png {
            Some(p) => Some(p),
            None => match d.image.as_ref().map(image_from) {
                Some(Ok(p)) => Some(p),
                Some(Err(e)) => {
                    frame_errors.push(format!("{}: {e}", r.frame.title));
                    None
                }
                None => None,
            },
        };
        let hash = png.as_ref().map(|p| save_image(&job.data_dir, &job.map_id, &r.frame.id, p));
        let changed = match (read_node(&job.data_dir, &job.map_id, &r.frame.id), &r.node) {
            (Some(old), Some(new)) => changed_rects(&old, new, &r.frame.id),
            _ => None,
        };
        if let Some(n) = &r.node {
            save_node(&job.data_dir, &job.map_id, &r.frame.id, n);
        }
        let node_cid = r.node.as_ref().filter(|_| job.stored).map(|n| {
            let c = content_id(&job.map_id, &format!("{}#node", r.frame.id));
            raws.push((c.clone(), n.as_bytes().to_vec()));
            (c, store::sha256_hex(n.as_bytes()))
        });
        if let Some(old) = old_items.get(&r.frame.id).filter(|_| !direct) {
            if old.hash == hash && old.contracts == d.contracts && hash.is_some() {
                continue;
            }
        }
        let cid = (job.stored && hash.is_some()).then(|| content_id(&job.map_id, &r.frame.id));
        if let (Some(c), Some(p)) = (&cid, &png) {
            raws.push((c.clone(), p.clone()));
        }
        upsert.push(MapItem {
            id: r.frame.id.clone(),
            parent_id: None,
            title: cut(&r.frame.title, 200),
            url: safe_url(&r.frame.url),
            kind: MapItemKind::Frame,
            summary: d.summary.clone(),
            edited_at: cut(&edited, 200),
            contracts: d.contracts.clone(),
            content_id: cid,
            hash,
            duplicate_of: None,
            ingested: Ingested { by: job.me.clone(), model: cut(&job.target.model, 100), at: now.clone() },
            changed,
            node_hash: node_cid.as_ref().map(|(_, h)| h.clone()),
            node_content_id: node_cid.map(|(c, _)| c),
        });
    }
    let live: std::collections::HashSet<&str> = tree.frames.iter().map(|f| f.id.as_str()).collect();
    let remove = old_items.keys().filter(|k| !k.starts_with(HAND_PREFIX) && !live.contains(k.as_str())).cloned().collect();
    let error = err.map(|e| e.plain()).or_else(|| (!frame_errors.is_empty()).then(|| frame_errors.join(" ")));
    // Keep the old version when a frame was not read, so the next refresh tries it again.
    let version = (missing == 0 && frame_errors.is_empty()).then_some(tree.version.clone()).flatten();
    Ok(IngestResult { title: cut(&tree.title, 200), upsert, remove, raws, auth, error, pages: tree.frames.len(), version, unchanged: false, cut: None, stale: vec![] })
}

/// The app's own Figma connection: version first; on a new version, node data and image of every frame.
/// None when the version did not move.
fn read_direct(mcp: &mut McpSession, key: &str, url: &str, old_version: Option<&str>, errors: &mut Vec<String>) -> Result<Option<(Tree, Vec<Read>)>, McpError> {
    let meta = mcp.call_tool("get_metadata", json!({ "fileKey": key }))?;
    let mut tree = parse_metadata(&mcp_text(&meta)).ok_or_else(|| McpError::Protocol("The Figma file list was not readable.".into()))?;
    if tree.version.is_some() && tree.version.as_deref() == old_version {
        return Ok(None);
    }
    let mut reads = Vec::new();
    for f in &mut tree.frames {
        f.url = frame_url(url, &f.id);
        let node = match mcp.call_tool("get_design_context", json!({ "fileKey": key, "nodeId": f.id })) {
            // The frame's own metadata carries each node's bounds; kept with the node data so a refresh can tell where it changed.
            Ok(v) => Some(match mcp.call_tool("get_metadata", json!({ "fileKey": key, "nodeId": f.id })) {
                Ok(m) => format!("{}\n{}", mcp_text(&v), mcp_text(&m)),
                Err(McpError::NeedsAuth) => return Err(McpError::NeedsAuth),
                Err(_) => mcp_text(&v),
            }),
            Err(McpError::NeedsAuth) => return Err(McpError::NeedsAuth),
            Err(e) => {
                errors.push(format!("{}: {e}", f.title));
                None
            }
        };
        let png = match mcp.call_tool("get_screenshot", json!({ "fileKey": key, "nodeId": f.id })) {
            Ok(v) => match image_from(&v) {
                Ok(p) => Some(p),
                Err(e) => {
                    errors.push(format!("{}: {e}", f.title));
                    None
                }
            },
            Err(McpError::NeedsAuth) => return Err(McpError::NeedsAuth),
            Err(e) => {
                errors.push(format!("{}: {e}", f.title));
                None
            }
        };
        reads.push(Read { frame: f.clone(), node, png });
    }
    Ok(Some((tree, reads)))
}
