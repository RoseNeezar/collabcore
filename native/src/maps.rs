// Context maps: crawl a source tree, summarise its pages with the user's own agent, and keep the map in step.
use crate::app::CollabCore;
use crate::board::{Board, ContextMap, ContextSource, Ingested, MapItem, MapItemKind, MapSource, Op, SharingMode, ThreadCard};
use crate::context_adapter::{McpSupport, adapter_for};
use crate::mcp::{McpError, McpSession};
use crate::sharing::{ContentTransport, FetchRequest};
use crate::store::{self, SourceAuthState};
use crate::t3::{self, AgentJob, AgentJobOutcome, AgentTarget, Model, T3};
use gpui_kit::{Context, Window};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const LIST_TREE_MD: &str = include_str!("../../skills/collabcore-ingest/jobs/list-tree.md");
const READ_ITEMS_MD: &str = include_str!("../../skills/collabcore-ingest/jobs/read-items.md");
pub(crate) const SKILL_MD: &str = include_str!("../../skills/collabcore-ingest/SKILL.md");
pub(crate) const SCHEMA_MD: &str = include_str!("../../skills/collabcore-ingest/schema.md");

const MAX_ITEMS: usize = 400;
/// At most this many attachments are read per page, and per summary job (T3 Code takes 8 per message).
const MAX_ATTACHMENTS: usize = 8;
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const CHUNK: usize = 60;
const BATCH: usize = 8;
const PARALLEL: usize = 3;
const INLINE_TEXT: usize = 12_000;
const MAX_SUMMARY: usize = 400;
const MAX_TITLE: usize = 200;
const MAX_CONTRACTS: usize = 100;
const MAX_CONTRACT: usize = 160;
const MAX_URL: usize = 2048;
const LAUNCH_PAGES: usize = 30;

/// Map state of this app that is not on the board.
#[derive(Default)]
pub struct MapsUi {
    pub form_open: bool,
    pub model_open: bool,
    /// Model for the next new map; None means the cheapest.
    pub model: Option<Model>,
    /// Map id -> what is running. A new map shows here before it is on the board.
    pub busy: BTreeMap<String, String>,
    pub errors: BTreeMap<String, String>,
    /// Map id -> time of the last refresh that found nothing new.
    pub checked: BTreeMap<String, String>,
    /// Map id -> pages the last crawl saw.
    pub crawled: BTreeMap<String, usize>,
    /// (map id, item id) of the open page.
    pub open_item: Option<(String, String)>,
    /// Map id whose page list is open in the scope picker.
    pub scope_pages: Option<String>,
    pub sending_page: bool,
    pub jobs_started: Arc<AtomicUsize>,
    pub job_threads: Arc<Mutex<Vec<String>>>,
    pub item_ops: usize,
    pub uploads: Arc<AtomicUsize>,
    pub upload_errors: Arc<Mutex<Vec<String>>>,
    /// Map id -> model used for its summaries (picked once per map).
    pub models: BTreeMap<String, Model>,
    pub pull: Option<crate::pull_server::PullServer>,
    pub registered: bool,
    /// Map id -> (pages kept, pages seen) when the last read stopped at the item cap. Local to the adder.
    pub cut: BTreeMap<String, (usize, usize)>,
    /// Map id -> items that are out of date: their page changed and the last read of it failed.
    pub stale: BTreeMap<String, BTreeSet<String>>,
}

/// The item cap. The test build can lower it (`COLLABCORE_TEST_MAX_ITEMS`) so a check need not read 400 pages.
pub fn max_items() -> usize {
    #[cfg(feature = "automation")]
    if let Some(n) = std::env::var("COLLABCORE_TEST_MAX_ITEMS").ok().and_then(|v| v.parse().ok()) {
        return n;
    }
    MAX_ITEMS
}

/// The shipped ingest skill (SKILL.md and schema.md) around one filled-in job prompt. Every helper thread gets this.
pub(crate) fn skill_job(job: &str, prompt: &str) -> String {
    let skill = SKILL_MD.splitn(3, "---").nth(2).unwrap_or(SKILL_MD).trim();
    format!(
        "You run one job of the CollabCore ingest skill. The skill and its record schema come first. The job `{job}` follows them: \
         it is the job file's `## Prompt`, and the app has already filled in its values.\n\n{skill}\n\n---\n\n{}\n\n---\n\n## Job: {job}\n\n{prompt}",
        SCHEMA_MD.trim()
    )
}

/// One page of a source tree, as a crawl sees it.
#[derive(Clone, Debug)]
pub struct Page {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub url: String,
    pub edited_at: String,
    /// Raw text when the crawl read it.
    pub text: Option<String>,
    /// Images and PDFs of the page that the crawl downloaded.
    pub attachments: Vec<Attachment>,
}

/// One image or PDF of a page, downloaded by plain code for the read-items job.
#[derive(Clone, Debug)]
pub struct Attachment {
    /// Where the file came from (the tag's source link).
    pub source: String,
    /// "image" or "pdf".
    pub kind: &'static str,
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// What a crawl found: the pages it kept, and how many it saw when it stopped at the cap.
pub struct Crawl {
    pub pages: Vec<Page>,
    pub cut: Option<(usize, usize)>,
}

#[derive(Debug)]
pub enum MapError {
    NoConnector(String),
    NeedsSignIn(String),
    Failed(String),
}

impl MapError {
    pub fn plain(&self) -> String {
        match self {
            MapError::NoConnector(c) => format!("Your agent has no {c} connector. Switch it on in T3 Code, then try again."),
            MapError::NeedsSignIn(c) => format!("{c} needs sign-in. Sign in, then try again."),
            MapError::Failed(r) => r.clone(),
        }
    }
}

pub fn source_of(url: &str) -> Option<MapSource> {
    match ContextSource::from_url(url) {
        ContextSource::Notion => Some(MapSource::Notion),
        ContextSource::GoogleDrive => Some(MapSource::Gdoc),
        ContextSource::Figma => Some(MapSource::Figma),
        _ => None,
    }
}

pub fn source_word(s: MapSource) -> &'static str {
    match s {
        MapSource::Notion => "Notion",
        MapSource::Gdoc => "Google Drive",
        MapSource::Figma => "Figma",
        MapSource::File => "File",
    }
}

fn job_source(s: MapSource) -> &'static str {
    match s {
        MapSource::Notion => "notion",
        MapSource::Gdoc => "gdoc",
        MapSource::Figma | MapSource::File => "figma",
    }
}

/// The prompt (between "## Prompt" and "## Output schema") and the last json block of a job file.
/// The prompt comes inside the shipped skill (SKILL.md and schema.md), so every helper thread follows the same skill.
pub(crate) fn job_parts(md: &str) -> (String, Value) {
    let name = md.lines().next().and_then(|l| l.strip_prefix("# Job:")).unwrap_or("job").trim();
    let prompt = md.split("## Prompt").nth(1).and_then(|r| r.split("## Output schema").next()).unwrap_or("").trim();
    let prompt = skill_job(name, prompt);
    let schema_text = md.rsplit("```json").next().and_then(|r| r.split("```").next()).unwrap_or("{}");
    (prompt, serde_json::from_str(schema_text).unwrap_or_else(|_| json!({})))
}

pub(crate) fn cut(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

/// The model this account offers that is likely cheapest: small model families first (the newest Haiku), then the first one.
pub fn cheapest(models: &[Model]) -> Option<Model> {
    let rank = |m: &Model| {
        let id = m.model.to_ascii_lowercase();
        if ["mini", "nano", "flash", "lite", "luna", "hydrogen", "small"].iter().any(|k| id.contains(k)) {
            0
        } else {
            1
        }
    };
    t3::newest(models, "haiku").or_else(|| models.iter().min_by_key(|m| rank(m))).cloned()
}

/// Cache key of a page's raw copy in `context-cache`.
pub fn cache_key(map_id: &str, item_id: &str) -> String {
    format!("map-{}", &store::sha256_hex(format!("{map_id}/{item_id}").as_bytes())[..40])
}

/// Content id of a page's raw copy in the room's content store.
pub fn content_id(map_id: &str, item_id: &str) -> String {
    format!("m{}", &store::sha256_hex(format!("{map_id}/{item_id}").as_bytes())[..40])
}

/// Page id from a Notion link: the last 32 hex characters of the path.
fn notion_id(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let hex: String = path.chars().rev().filter(|c| *c != '-').take_while(|c| c.is_ascii_hexdigit()).collect();
    (hex.len() >= 32).then(|| hex.chars().take(32).collect::<String>().chars().rev().collect())
}

/// Value of `attr="..."` in one tag, without the `{{ }}` that Notion puts around some links.
fn tag_attr(tag: &str, attr: &str) -> Option<String> {
    let start = tag.find(&format!(" {attr}=\""))? + attr.len() + 3;
    let end = tag[start..].find('"')? + start;
    let v = tag[start..end].trim();
    Some(v.strip_prefix("{{").and_then(|v| v.strip_suffix("}}")).unwrap_or(v).to_string())
}

/// Opening tags `<name ...>` in a text, in order.
fn tags<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name} ");
    text.match_indices(&open).filter_map(|(i, _)| text[i..].find('>').map(|e| &text[i..i + e])).collect()
}

/// Sub-pages and child databases of a Notion page text, in Notion-flavored Markdown:
/// `<page url="...">Title</page>` and `<database url="..." ...>Title</database>`. The fetch result wraps the page
/// itself in a `<page url="...">` tag too; the crawl skips it because its id is already seen.
fn child_links(text: &str) -> Vec<String> {
    let mut out: Vec<(usize, String)> = ["page", "database"]
        .iter()
        .flat_map(|t| tags(text, t))
        .filter_map(|tag| Some((tag.as_ptr() as usize, tag_attr(tag, "url")?)))
        .collect();
    out.sort();
    out.into_iter().map(|(_, u)| u).filter(|u| !u.starts_with("collection://")).collect()
}

/// Images and PDFs a page text links: `<image source>`, `<pdf source>`, `<file source>` (v1 uses `src`) and `![caption](url)`.
fn attachment_links(text: &str) -> Vec<(&'static str, String, String)> {
    let mut out: Vec<(usize, &'static str, String, String)> = Vec::new();
    for t in ["image", "pdf", "file"] {
        for tag in tags(text, t) {
            let Some(src) = tag_attr(tag, "source").or_else(|| tag_attr(tag, "src")) else { continue };
            let close = format!("</{t}>");
            let after = &text[tag.as_ptr() as usize - text.as_ptr() as usize + tag.len() + 1..];
            let caption = after.find(&close).map(|e| after[..e].trim().to_string()).filter(|c| !c.is_empty() && !c.contains('<')).unwrap_or_default();
            let kind = if t == "image" { "image" } else if t == "pdf" || src.split(['?', '#']).next().unwrap_or("").to_lowercase().ends_with(".pdf") { "pdf" } else { continue };
            out.push((tag.as_ptr() as usize, kind, src, caption));
        }
    }
    for (i, _) in text.match_indices("![") {
        let rest = &text[i + 2..];
        let Some(mid) = rest.find("](") else { continue };
        let Some(end) = rest[mid + 2..].find(')') else { continue };
        out.push((text.as_ptr() as usize + i, "image", rest[mid + 2..mid + 2 + end].trim().to_string(), rest[..mid].trim().to_string()));
    }
    out.sort_by_key(|a| a.0);
    let mut seen = BTreeSet::new();
    out.into_iter().filter(|a| seen.insert(a.2.clone())).map(|(_, k, s, c)| (k, s, c)).take(MAX_ATTACHMENTS).collect()
}

/// Downloads the attachments a page links, by plain HTTP. A file that cannot be read is left out.
fn download_attachments(text: &str) -> Vec<Attachment> {
    let agent = t3::http();
    attachment_links(text)
        .into_iter()
        .filter(|(_, src, _)| src.starts_with("https://") || src.starts_with("http://"))
        .filter_map(|(kind, source, caption)| {
            let mut res = agent.get(&source).call().ok().filter(|r| r.status().is_success())?;
            let bytes = res.body_mut().with_config().limit(MAX_ATTACHMENT_BYTES as u64).read_to_vec().ok()?;
            let path_name = source.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
            let name = if caption.is_empty() { path_name.clone() } else { caption };
            let mime = if kind == "pdf" {
                "application/pdf".to_string()
            } else {
                let fmt = image::guess_format(&bytes).ok()?;
                // T3 Code takes PNG, JPEG and GIF; anything else becomes PNG.
                match fmt {
                    image::ImageFormat::Png => "image/png".into(),
                    image::ImageFormat::Jpeg => "image/jpeg".into(),
                    image::ImageFormat::Gif => "image/gif".into(),
                    _ => {
                        let img = image::load_from_memory(&bytes).ok()?;
                        let mut png = Vec::new();
                        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
                        return Some(Attachment { source, kind, name: if name.is_empty() { "image.png".into() } else { name }, mime: "image/png".into(), bytes: png });
                    }
                }
            };
            Some(Attachment { source, kind, name: if name.is_empty() { format!("file.{}", if kind == "pdf" { "pdf" } else { "png" }) } else { name }, mime, bytes })
        })
        .collect()
}

/// Walks a Notion tree with the app's own MCP connection. Every page keeps its raw text, edit time and attachments.
/// Stops at the item cap and says how many pages it had seen by then.
pub fn crawl_notion(mcp: &mut McpSession, root_url: &str) -> Result<Crawl, McpError> {
    let tool = if mcp.has_tool("fetch") && !mcp.has_tool("notion-fetch") { "fetch" } else { "notion-fetch" };
    let cap = max_items();
    let mut out: Vec<Page> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut queue = std::collections::VecDeque::from([(root_url.to_string(), None::<String>)]);
    while let Some((link, parent)) = queue.pop_front() {
        let arg = notion_id(&link).unwrap_or_else(|| link.clone());
        if seen.contains(&arg) {
            continue;
        }
        if out.len() >= cap {
            // Pages seen = kept + the distinct links still waiting (their own sub-pages are not known yet).
            let waiting: BTreeSet<String> = std::iter::once(arg).chain(queue.iter().map(|(l, _)| notion_id(l).unwrap_or_else(|| l.clone()))).filter(|a| !seen.contains(a)).collect();
            return Ok(Crawl { pages: out, cut: Some((cap, cap + waiting.len())) });
        }
        seen.insert(arg.clone());
        let v = mcp.call_tool(tool, json!({ "id": arg }))?;
        let text = v["text"].as_str().map(String::from).unwrap_or_else(|| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
        // The hosted Notion MCP opens the text with `Here is the result of "fetch" for the Page with URL ... as of <now>:`.
        // That line changes on every fetch, so the stored copy starts after it.
        let text = match text.split_once('\n') {
            Some((first, rest)) if first.starts_with("Here is the result of") => rest.to_string(),
            _ => text,
        };
        let id = v["id"].as_str().and_then(notion_id).or_else(|| v["url"].as_str().and_then(notion_id)).unwrap_or(arg);
        let url = v["url"].as_str().map(String::from).unwrap_or(link);
        // With no edit time in the answer, the text's hash stands in, so a refresh still sees a changed page.
        let edited_at = [&v["editedAt"], &v["last_edited_time"], &v["page_last_edited_at"], &v["metadata"]["last_edited_time"], &v["metadata"]["page_last_edited_at"]]
            .iter()
            .find_map(|x| x.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("text-{}", &store::sha256_hex(text.as_bytes())[..16]));
        let title = v["title"].as_str().map(String::from).unwrap_or_else(|| text.lines().next().unwrap_or("Untitled").trim_start_matches('#').trim().to_string());
        for child in child_links(&text) {
            queue.push_back((child, Some(id.clone())));
        }
        let attachments = download_attachments(&text);
        out.push(Page { id, parent_id: parent, title, url, edited_at, text: Some(text), attachments });
    }
    Ok(Crawl { pages: out, cut: None })
}

const DRIVE_FOLDER: &str = "application/vnd.google-apps.folder";
const DRIVE_DOC: &str = "application/vnd.google-apps.document";

/// One file of a Google Drive listing or metadata answer. The connector names fields like the Drive API
/// (`name`, `webViewLink`, `modifiedTime`) or with its own words (`title`, `viewUrl`); both are read.
fn drive_file(v: &Value) -> Option<(String, String, String, String, String)> {
    let s = |keys: &[&str]| keys.iter().find_map(|k| v[*k].as_str()).unwrap_or("").to_string();
    let id = s(&["id", "fileId"]);
    (!id.is_empty()).then(|| (id, s(&["title", "name"]), s(&["mimeType"]), s(&["viewUrl", "webViewLink", "url"]), s(&["modifiedTime", "modifiedDate", "updatedTime"])))
}

fn drive_link(id: &str, mime: &str) -> String {
    if mime == DRIVE_FOLDER { format!("https://drive.google.com/drive/folders/{id}") } else { format!("https://docs.google.com/document/d/{id}/edit") }
}

/// Walks a Google Drive folder (or one Doc) with the app's own Drive MCP connection, the same way as a Notion tree:
/// folders are tree nodes, Docs are pages with their text read by `read_file_content`. Other file types are skipped.
pub fn crawl_gdrive(mcp: &mut McpSession, root_url: &str) -> Result<Crawl, McpError> {
    let cap = max_items();
    let root_id = crate::context_adapter::GoogleDriveAdapter::extract_file_id(root_url);
    let meta = mcp.call_tool("get_file_metadata", json!({ "fileId": root_id }))?;
    let (id, title, mime, view, modified) = drive_file(&meta).unwrap_or((root_id.clone(), String::new(), String::new(), String::new(), String::new()));
    let mime = if mime.is_empty() && root_url.contains("/folders/") { DRIVE_FOLDER.to_string() } else { mime };
    let mut out: Vec<Page> = Vec::new();
    let mut queue = std::collections::VecDeque::from([(id, title, mime, view, modified, None::<String>)]);
    let mut seen = BTreeSet::new();
    while let Some((id, title, mime, view, modified, parent)) = queue.pop_front() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if out.len() >= cap {
            return Ok(Crawl { pages: out, cut: Some((cap, cap + 1 + queue.len())) });
        }
        let url = if view.starts_with("https://") { view } else { drive_link(&id, &mime) };
        let text = if mime == DRIVE_FOLDER {
            let mut names = Vec::new();
            let mut token: Option<String> = None;
            loop {
                let mut args = json!({ "query": format!("'{id}' in parents and trashed = false"), "pageSize": 100 });
                if let Some(t) = &token {
                    args["pageToken"] = json!(t);
                }
                let v = mcp.call_tool("search_files", args)?;
                for f in v["files"].as_array().or(v["results"].as_array()).into_iter().flatten().filter_map(drive_file) {
                    if f.2 == DRIVE_FOLDER || f.2 == DRIVE_DOC {
                        names.push(f.1.clone());
                        queue.push_back((f.0, f.1, f.2, f.3, f.4, Some(id.clone())));
                    }
                }
                token = v["nextPageToken"].as_str().filter(|t| !t.is_empty()).map(String::from);
                if token.is_none() {
                    break;
                }
            }
            format!("# {title}\n\nGoogle Drive folder. It holds: {}.", if names.is_empty() { "nothing yet".into() } else { names.join(", ") })
        } else {
            let v = mcp.call_tool("read_file_content", json!({ "fileId": id }))?;
            ["content", "text", "markdown", "fileContent"].iter().find_map(|k| v[*k].as_str()).map(String::from).or_else(|| v.as_str().map(String::from)).unwrap_or_else(|| v.to_string())
        };
        let attachments = download_attachments(&text);
        out.push(Page { id, parent_id: parent, title, url, edited_at: modified, text: Some(text), attachments });
    }
    Ok(Crawl { pages: out, cut: None })
}

pub(crate) fn status_error(obj: &Value, fallback_connector: &str) -> Option<MapError> {
    let status = obj["status"].as_str().unwrap_or("error");
    let connector = obj["connectorName"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback_connector).to_string();
    let reason = obj["reason"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("The agent couldn't read it.").to_string();
    match status {
        "ok" => None,
        "no_connector" => Some(MapError::NoConnector(connector)),
        "auth_required" => Some(MapError::NeedsSignIn(connector)),
        _ => Some(MapError::Failed(reason)),
    }
}

pub(crate) fn job_error(o: AgentJobOutcome, connector: &str) -> Result<Value, MapError> {
    match o {
        AgentJobOutcome::Output(v) => Ok(v),
        AgentJobOutcome::NoConnectorProof => Err(MapError::NoConnector(connector.into())),
        AgentJobOutcome::ApprovalNeeded => Err(MapError::Failed("The helper thread is waiting for an approval in T3 Code.".into())),
        AgentJobOutcome::Failed(r) => Err(MapError::Failed(r)),
        AgentJobOutcome::Cancelled => Err(MapError::Failed("Stopped.".into())),
    }
}

pub struct JobRunner<'a> {
    pub t3: &'a T3,
    pub target: &'a AgentTarget,
    /// The model ladder to climb when a result fails; empty runs `target` alone.
    pub rungs: &'a [AgentTarget],
    pub cancel: &'a AtomicBool,
    pub started: Arc<AtomicUsize>,
    pub threads: Arc<Mutex<Vec<String>>>,
}

impl JobRunner<'_> {
    pub(crate) fn run(&self, title: &str, prompt: &str, schema: &Value, secs: u64, require_connector: bool, images: &[(String, Vec<u8>)]) -> Result<AgentJobOutcome, MapError> {
        let key = format!("collabcore:map:{}", uuid::Uuid::new_v4());
        let job = AgentJob { title, prompt, schema, deadline: Duration::from_secs(secs), require_connector, request_key: &key, images };
        let started = self.started.clone();
        let threads = self.threads.clone();
        let rungs = if self.rungs.is_empty() { std::slice::from_ref(self.target) } else { self.rungs };
        t3::run_agent_job_laddered(self.t3, rungs, &job, self.cancel, &mut |id| {
            started.fetch_add(1, Ordering::Relaxed);
            threads.lock().unwrap().push(id.to_string());
        }, &t3::result_failed)
        .map(|(out, _)| out)
        .map_err(|e| MapError::Failed(format!("{e:?}")))
    }
}

/// No direct connection: the agent lists the tree with its own connector.
pub fn list_tree_via_agent(r: &JobRunner, source: MapSource, url: &str) -> Result<(String, Crawl), MapError> {
    let cap = max_items();
    let (prompt, schema) = job_parts(LIST_TREE_MD);
    let prompt = prompt.replace("{{SOURCE}}", job_source(source)).replace("{{URL}}", url).replace("{{MAX_ITEMS}}", &cap.to_string());
    let connector = source_word(source);
    let obj = job_error(r.run(&format!("List map: {connector}"), &prompt, &schema, 300, true, &[])?, connector)?;
    if let Some(e) = status_error(&obj, connector) {
        return Err(e);
    }
    let all: Vec<Page> = obj["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    Some(Page {
                        id: i["id"].as_str().filter(|s| !s.is_empty())?.to_string(),
                        parent_id: i["parentId"].as_str().map(String::from),
                        title: i["title"].as_str().unwrap_or("").to_string(),
                        url: i["url"].as_str().unwrap_or("").to_string(),
                        edited_at: i["editedAt"].as_str().unwrap_or("").to_string(),
                        text: None,
                        attachments: vec![],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // The agent stops at the cap and sets `truncated`; it may also send more than asked.
    let seen = all.len();
    let cut = (seen > cap || (obj["truncated"].as_bool() == Some(true) && seen >= cap)).then(|| (cap, seen.max(cap + 1)));
    let pages = all.into_iter().take(cap).collect();
    Ok((obj["title"].as_str().unwrap_or("").to_string(), Crawl { pages, cut }))
}

/// What the read-items job says about one page.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub summary: String,
    pub contracts: Vec<String>,
    pub raw_text: Option<String>,
    pub duplicate_of: Option<String>,
    /// Pages the agent named as near-duplicates of this one.
    pub hints: Vec<String>,
    pub attachments: Vec<AttachmentReading>,
}

/// What the read-items job read in one image or PDF.
#[derive(Clone, Debug, Default)]
pub struct AttachmentReading {
    pub url: String,
    pub kind: String,
    pub text: String,
    pub summary: String,
}

pub(crate) fn clean_contracts(v: &Value) -> Vec<String> {
    let mut set: BTreeSet<String> = BTreeSet::new();
    for s in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let s = cut(s, MAX_CONTRACT);
        if !s.is_empty() {
            set.insert(s);
        }
    }
    set.into_iter().take(MAX_CONTRACTS).collect()
}

/// Summaries and contract names from the read-items job, a few batches in parallel.
/// Returns the readings it got and the first error, if any batch failed.
fn test_failing_reads() -> BTreeSet<String> {
    #[cfg(feature = "automation")]
    if let Some(text) = std::env::var("COLLABCORE_TEST_FAIL_READ").ok().and_then(|f| std::fs::read_to_string(f).ok()) {
        return text.split_whitespace().map(String::from).collect();
    }
    BTreeSet::new()
}

pub fn read_items(r: &JobRunner, source: MapSource, pages: &[Page]) -> (HashMap<String, Reading>, Option<MapError>) {
    let (prompt, schema) = job_parts(READ_ITEMS_MD);
    let connector = source_word(source);
    // Test build only: page ids listed in the file `COLLABCORE_TEST_FAIL_READ` fail their read, like a failed helper thread.
    let failing = test_failing_reads();
    let kept: Vec<Page> = pages.iter().filter(|p| !failing.contains(&p.id)).cloned().collect();
    let test_err = (kept.len() < pages.len()).then(|| MapError::Failed("A helper thread could not read a page (test build).".into()));
    let pages = &kept[..];
    // At most BATCH pages and MAX_ATTACHMENTS attached files per job.
    let mut batches: Vec<&[Page]> = Vec::new();
    let mut start = 0;
    while start < pages.len() {
        let (mut end, mut files) = (start, 0);
        while end < pages.len() && end - start < BATCH && (end == start || files + pages[end].attachments.len() <= MAX_ATTACHMENTS) {
            files += pages[end].attachments.len();
            end += 1;
        }
        batches.push(&pages[start..end]);
        start = end;
    }
    let next = AtomicUsize::new(0);
    let results: Mutex<(HashMap<String, Reading>, Option<MapError>)> = Mutex::new((HashMap::new(), test_err));
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL.min(batches.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(batch) = batches.get(i) else { break };
                    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
                    let items: Vec<Value> = batch
                        .iter()
                        .map(|p| {
                            let mut v = json!({ "id": p.id, "title": p.title, "url": p.url, "text": p.text.as_ref().map(|t| cut(t, INLINE_TEXT)) });
                            if !p.attachments.is_empty() {
                                let list: Vec<Value> = p
                                    .attachments
                                    .iter()
                                    .map(|a| {
                                        let ext = match a.mime.as_str() { "application/pdf" => "pdf", "image/jpeg" => "jpg", "image/gif" => "gif", _ => "png" };
                                        files.push((format!("file-{}.{ext}", files.len() + 1), a.bytes.clone()));
                                        json!({ "file": files.len(), "kind": a.kind, "name": a.name, "url": a.source })
                                    })
                                    .collect();
                                v["attachments"] = json!(list);
                            }
                            v
                        })
                        .collect();
                    let need_connector = batch.iter().any(|p| p.text.is_none());
                    let text = prompt
                        .replace("{{SOURCE}}", job_source(source))
                        .replace("{{MAX_TEXT_CHARS}}", "20000")
                        .replace("{{ITEMS_JSON}}", &serde_json::to_string_pretty(&items).unwrap_or_default());
                    let title = format!("Summarise map: {connector} {}/{}", i + 1, batches.len());
                    // A failed run climbs the model ladder inside `run` (at most 3 runs).
                    let res = r.run(&title, &text, &schema, 300, need_connector, &files).and_then(|o| job_error(o, connector));
                    let mut out = results.lock().unwrap();
                    let obj = match res {
                        Ok(obj) => obj,
                        Err(e) => {
                            out.1.get_or_insert(e);
                            continue;
                        }
                    };
                    let ids: BTreeSet<&str> = batch.iter().map(|p| p.id.as_str()).collect();
                    for it in obj["items"].as_array().into_iter().flatten() {
                        let Some(id) = it["id"].as_str().filter(|id| ids.contains(id)) else { continue };
                        if it["status"].as_str() != Some("ok") {
                            if let Some(e) = status_error(it, connector) {
                                out.1.get_or_insert(e);
                            }
                            continue;
                        }
                        let hints = it["duplicateHints"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|h| h["otherId"].as_str())
                            .filter(|o| *o != id && ids.contains(o))
                            .map(String::from)
                            .collect::<Vec<_>>();
                        out.0.insert(
                            id.to_string(),
                            Reading {
                                summary: cut(it["summary"].as_str().unwrap_or(""), MAX_SUMMARY),
                                contracts: clean_contracts(&it["contracts"]),
                                raw_text: it["rawText"].as_str().map(String::from),
                                duplicate_of: None,
                                hints,
                                attachments: it["attachments"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .take(MAX_ATTACHMENTS)
                                    .map(|a| AttachmentReading {
                                        url: a["url"].as_str().unwrap_or("").to_string(),
                                        kind: a["kind"].as_str().unwrap_or("image").to_string(),
                                        text: cut(a["text"].as_str().unwrap_or(""), 4000),
                                        summary: cut(a["summary"].as_str().unwrap_or(""), MAX_SUMMARY),
                                    })
                                    .filter(|a| !a.text.is_empty() || !a.summary.is_empty())
                                    .collect(),
                            },
                        );
                    }
                }
            });
        }
    });
    let (mut readings, err) = results.into_inner().unwrap();
    // Keep a near-duplicate hint only when both pages name each other (rule 8 of the job).
    let hints: HashMap<String, Vec<String>> = readings.iter().map(|(k, r)| (k.clone(), r.hints.clone())).collect();
    for (id, r) in readings.iter_mut() {
        r.duplicate_of = r.hints.iter().find(|o| hints.get(*o).is_some_and(|h| h.contains(id))).cloned();
    }
    (readings, err)
}

fn words(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("<page"))
        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Plain-code near-duplicate check on raw text: at least 25 words, and 85% of the words shared.
fn plain_duplicate(page: &Page, all: &[Page]) -> Option<String> {
    let a = words(page.text.as_deref()?);
    if a.len() < 25 {
        return None;
    }
    all.iter().filter(|o| o.id != page.id).find_map(|o| {
        let b = words(o.text.as_deref()?);
        let shared = a.intersection(&b).count() as f64;
        (b.len() >= 25 && shared / a.union(&b).count() as f64 >= 0.85).then(|| o.id.clone())
    })
}

/// Pages that are new or have a new edit time, and ids that are gone. An attachment goes with its page:
/// it is dropped when the page is gone or changed (a changed page's attachments are read again).
pub fn diff(old: Option<&ContextMap>, pages: &[Page]) -> (Vec<Page>, Vec<String>) {
    let Some(old) = old else { return (pages.to_vec(), vec![]) };
    let changed: Vec<Page> = pages.iter().filter(|p| old.items.get(&p.id).is_none_or(|i| i.edited_at != p.edited_at)).cloned().collect();
    let live: BTreeSet<&str> = pages.iter().map(|p| p.id.as_str()).collect();
    let redo: BTreeSet<&str> = changed.iter().map(|p| p.id.as_str()).collect();
    let removed = old
        .items
        .values()
        .filter(|i| match (i.kind, i.parent_id.as_deref()) {
            (MapItemKind::Attachment, Some(parent)) => !live.contains(parent) || redo.contains(parent),
            _ => !live.contains(i.id.as_str()),
        })
        .map(|i| i.id.clone())
        .collect();
    (changed, removed)
}

/// Map item id of a page's attachment: stable for the same file link on the same page.
fn attachment_id(page_id: &str, url: &str, n: usize) -> String {
    format!("{page_id}-att-{}", &store::sha256_hex(format!("{url}#{n}").as_bytes())[..12])
}

pub(crate) fn safe_url(u: &str) -> String {
    if u.starts_with("https://") && u.len() <= MAX_URL && !u.chars().any(|c| c.is_whitespace() || c.is_control()) { u.to_string() } else { String::new() }
}

pub struct IngestJob {
    pub map_id: String,
    pub url: String,
    pub source: MapSource,
    pub existing: Option<ContextMap>,
    /// The app's own MCP connection, when it has one for this source.
    pub direct: Option<McpSession>,
    pub t3: Arc<T3>,
    pub target: AgentTarget,
    pub rungs: Vec<AgentTarget>,
    pub me: String,
    pub data_dir: PathBuf,
    pub stored: bool,
    pub started: Arc<AtomicUsize>,
    pub threads: Arc<Mutex<Vec<String>>>,
}

pub struct IngestResult {
    pub title: String,
    pub upsert: Vec<MapItem>,
    pub remove: Vec<String>,
    /// (content id, raw bytes) to upload on a Stored board.
    pub raws: Vec<(String, Vec<u8>)>,
    pub auth: Option<SourceAuthState>,
    pub error: Option<String>,
    pub pages: usize,
    /// Source version to store with the items (Figma file version), when every changed item was read.
    pub version: Option<String>,
    /// The source version did not move: nothing was read and nothing is sent.
    pub unchanged: bool,
    /// (pages kept, pages seen) when the read stopped at the item cap.
    pub cut: Option<(usize, usize)>,
    /// Items kept as they were because their page changed and could not be read again.
    pub stale: Vec<String>,
}

/// Crawl, compare, summarise what changed, and build the items to send. Blocking; run it off the UI thread.
pub fn run_ingest(mut job: IngestJob) -> Result<IngestResult, (MapError, Option<SourceAuthState>)> {
    let cancel = AtomicBool::new(false);
    let runner = JobRunner { t3: &job.t3, target: &job.target, rungs: &job.rungs, cancel: &cancel, started: job.started.clone(), threads: job.threads.clone() };
    let connector = source_word(job.source);
    let mut auth = None;
    let (title, Crawl { pages, cut: cut_at }) = if let Some(mcp) = job.direct.as_mut() {
        let res = if job.source == MapSource::Gdoc { crawl_gdrive(mcp, &job.url) } else { crawl_notion(mcp, &job.url) };
        if mcp.auth_updated {
            auth = Some(mcp.auth.clone());
        }
        match res {
            Ok(c) => (c.pages.first().map(|p| p.title.clone()).unwrap_or_default(), c),
            Err(McpError::NeedsAuth) => return Err((MapError::NeedsSignIn(connector.into()), auth)),
            Err(e) => return Err((MapError::Failed(format!("Couldn't read {connector}: {e}")), auth)),
        }
    } else {
        list_tree_via_agent(&runner, job.source, &job.url).map_err(|e| (e, None))?
    };
    if pages.is_empty() {
        return Err((MapError::Failed("The link has no pages.".into()), auth));
    }
    let (mut changed, mut remove) = diff(job.existing.as_ref(), &pages);
    // Siblings share a batch, so the agent can compare near-duplicate pages.
    changed.sort_by(|a, b| (a.parent_id.as_deref(), a.title.to_lowercase()).cmp(&(b.parent_id.as_deref(), b.title.to_lowercase())));
    let (readings, err) = if changed.is_empty() { (HashMap::new(), None) } else { read_items(&runner, job.source, &changed) };
    let now = t3::now_iso();
    let mut upsert = Vec::new();
    let mut raws = Vec::new();
    for p in &changed {
        let Some(r) = readings.get(&p.id) else { continue };
        let raw = p.text.clone().or_else(|| r.raw_text.clone());
        let (cid, hash) = match &raw {
            Some(text) => {
                let _ = store::write_context_text(&job.data_dir, &cache_key(&job.map_id, &p.id), text);
                let cid = content_id(&job.map_id, &p.id);
                if job.stored {
                    raws.push((cid.clone(), text.clone().into_bytes()));
                }
                (job.stored.then_some(cid), Some(store::sha256_hex(text.as_bytes())))
            }
            None => (None, None),
        };
        let summary = if r.summary.is_empty() {
            raw.as_deref().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('<'))).map(|l| cut(l, MAX_SUMMARY)).unwrap_or_default()
        } else {
            r.summary.clone()
        };
        upsert.push(MapItem {
            id: p.id.clone(),
            parent_id: p.parent_id.clone(),
            title: cut(&p.title, MAX_TITLE),
            url: safe_url(&p.url),
            kind: MapItemKind::Page,
            summary,
            edited_at: cut(&p.edited_at, 200),
            contracts: r.contracts.clone(),
            content_id: cid,
            hash,
            duplicate_of: r.duplicate_of.clone().or_else(|| plain_duplicate(p, &pages)),
            ingested: Ingested { by: job.me.clone(), model: cut(&job.target.model, 100), at: now.clone() },
            changed: None,
            node_content_id: None,
            node_hash: None,
        });
        // Each image or PDF the agent read becomes its own item under the page: searchable text, summary, link, provenance.
        for (n, a) in r.attachments.iter().enumerate() {
            let file = p.attachments.iter().find(|f| !a.url.is_empty() && f.source == a.url).or_else(|| p.attachments.get(n));
            let source = file.map(|f| f.source.clone()).unwrap_or_else(|| a.url.clone());
            let id = attachment_id(&p.id, &source, n);
            let kind_word = if a.kind == "pdf" || file.is_some_and(|f| f.kind == "pdf") { "PDF" } else { "Image" };
            let name = file.map(|f| f.name.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| kind_word.to_string());
            let text = format!("{kind_word} \"{name}\" on the page \"{}\".\n\n{}", p.title, a.text);
            let _ = store::write_context_text(&job.data_dir, &cache_key(&job.map_id, &id), &text);
            let cid = content_id(&job.map_id, &id);
            if job.stored {
                raws.push((cid.clone(), text.clone().into_bytes()));
            }
            let link = safe_url(&source);
            upsert.push(MapItem {
                id,
                parent_id: Some(p.id.clone()),
                title: cut(&format!("{kind_word}: {name}"), MAX_TITLE),
                url: if link.is_empty() { safe_url(&p.url) } else { link },
                kind: MapItemKind::Attachment,
                summary: if a.summary.is_empty() { cut(&a.text, MAX_SUMMARY) } else { a.summary.clone() },
                edited_at: cut(&p.edited_at, 200),
                contracts: vec![],
                content_id: job.stored.then_some(cid),
                hash: Some(store::sha256_hex(text.as_bytes())),
                duplicate_of: None,
                changed: None,
                node_content_id: None,
                node_hash: None,
                ingested: Ingested { by: job.me.clone(), model: cut(&job.target.model, 100), at: now.clone() },
            });
        }
    }
    // A re-read attachment keeps its id: send it as an update, not as a removal.
    let sent: BTreeSet<&str> = upsert.iter().map(|i| i.id.as_str()).collect();
    remove.retain(|id| !sent.contains(id.as_str()));
    // A changed page whose read failed keeps its old item and its old attachments; both are marked stale until a read works.
    let failed: BTreeSet<&str> = changed.iter().filter(|p| !readings.contains_key(&p.id)).map(|p| p.id.as_str()).collect();
    let stale: Vec<String> = job
        .existing
        .as_ref()
        .map(|m| m.items.values().filter(|i| failed.contains(i.id.as_str()) || (i.kind == MapItemKind::Attachment && i.parent_id.as_deref().is_some_and(|p| failed.contains(p)))).map(|i| i.id.clone()).collect())
        .unwrap_or_default();
    remove.retain(|id| !stale.contains(id));
    Ok(IngestResult { title: cut(&title, MAX_TITLE), upsert, remove, raws, auth, error: err.map(|e| e.plain()), pages: pages.len(), version: None, unchanged: false, cut: cut_at, stale })
}

/// Uploads raw copies once the room has the items that name them (it answers 404 until then).
pub fn upload_raws(transport: Arc<dyn ContentTransport>, raws: Vec<(String, Vec<u8>)>, done: Arc<AtomicUsize>, errors: Arc<Mutex<Vec<String>>>) {
    for (cid, bytes) in raws {
        let mut last = Ok(());
        for _ in 0..20 {
            last = transport.publish(&cid, &bytes);
            if last.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        match last {
            Ok(()) => {
                done.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => errors.lock().unwrap().push(e),
        }
    }
}

/// Sources in scope for a card: its own and its ancestors', nearest first, no repeats.
pub fn scope_sources(board: &Board, card_id: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = board.cards.get(card_id).and_then(ThreadCard::from_json);
    while let Some(card) = cur {
        if !seen.insert(card.id.clone()) {
            break;
        }
        for s in &card.scope.sources {
            if !out.contains(s) {
                out.push(s.clone());
            }
        }
        cur = card.parent_id.as_deref().and_then(|p| board.cards.get(p)).and_then(ThreadCard::from_json);
    }
    out
}

/// The map items that a list of sources covers, in tree order per map.
pub fn items_in<'a>(board: &'a Board, sources: &[String]) -> Vec<(&'a ContextMap, &'a MapItem)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for s in sources {
        let (map_id, item) = match s.split_once('/') {
            Some((m, i)) => (m, Some(i)),
            None => (s.as_str(), None),
        };
        let Some(map) = board.maps.get(map_id) else { continue };
        for (_, it) in tree_rows(map) {
            if item.is_none_or(|i| i == it.id) && seen.insert((map.id.clone(), it.id.clone())) {
                out.push((map, it));
            }
        }
    }
    out
}

/// Items in tree order with their depth. Siblings by title.
pub fn tree_rows(map: &ContextMap) -> Vec<(usize, &MapItem)> {
    let mut kids: BTreeMap<Option<&str>, Vec<&MapItem>> = BTreeMap::new();
    for it in map.items.values() {
        let parent = it.parent_id.as_deref().filter(|p| map.items.contains_key(*p));
        kids.entry(parent).or_default().push(it);
    }
    for v in kids.values_mut() {
        v.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.id.cmp(&b.id)));
    }
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &MapItem)> = kids.get(&None).into_iter().flatten().rev().map(|i| (0, *i)).collect();
    while let Some((d, it)) = stack.pop() {
        out.push((d, it));
        for k in kids.get(&Some(it.id.as_str())).into_iter().flatten().rev() {
            stack.push((d + 1, *k));
        }
    }
    out
}

/// Lines for a launch message: the pages in the card's scope, capped, and how to get a full page.
pub fn launch_lines(board: &Board, card_id: &str) -> Vec<String> {
    let items = items_in(board, &scope_sources(board, card_id));
    if items.is_empty() {
        return vec![];
    }
    let mut lines = vec!["Context pages in scope:".to_string()];
    for (map, it) in items.iter().take(LAUNCH_PAGES) {
        let summary: String = it.summary.chars().take(240).collect();
        let link = if it.url.is_empty() { String::new() } else { format!(" {}", it.url) };
        lines.push(format!("- {} [{}/{}]: {summary}{link}", it.title, map.id, it.id));
    }
    if items.len() > LAUNCH_PAGES {
        lines.push(format!("(The list is cut: {} more pages are in scope. Call list_context to see all.)", items.len() - LAUNCH_PAGES));
    }
    lines.push("To read a full page, call the CollabCore tool get_page with the id in brackets. Without that tool, open the link with your own connector.".into());
    lines
}

/// Cards whose scope uses this map or one of its pages.
pub fn cards_using(board: &Board, map_id: &str) -> Vec<ThreadCard> {
    let prefix = format!("{map_id}/");
    let mut cards: Vec<ThreadCard> = board
        .cards
        .values()
        .filter_map(ThreadCard::from_json)
        .filter(|c| c.scope.sources.iter().any(|s| s == map_id || s.starts_with(&prefix)))
        .collect();
    cards.sort_by(|a, b| a.title.cmp(&b.title));
    cards
}

/// The raw text of a page: the local copy, else the content store (checked against the hash).
pub fn page_text(data_dir: &Path, transport: Option<&Arc<dyn ContentTransport>>, map: &ContextMap, item: &MapItem) -> Option<String> {
    if let Some(t) = store::read_context_text(data_dir, &cache_key(&map.id, &item.id)) {
        return Some(t);
    }
    let (cid, hash, tr) = (item.content_id.as_ref()?, item.hash.as_ref()?, transport?);
    let req = FetchRequest {
        item_id: cid.clone(),
        owner_id: map.by.clone(),
        owner_name: String::new(),
        expected_size: 0,
        expected_hash: hash.clone(),
        max_bytes: 4 * 1024 * 1024,
    };
    let bytes = tr.fetch_raw(&req).ok()?;
    if &store::sha256_hex(&bytes) != hash {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let _ = store::write_context_text(data_dir, &cache_key(&map.id, &item.id), &text);
    Some(text)
}

impl CollabCore {
    pub fn map_model(&self) -> Option<Model> {
        self.maps.model.clone().or_else(|| cheapest(&self.models))
    }

    pub fn open_map_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.maps.form_open = !self.maps.form_open;
        self.maps.model_open = false;
        if self.maps.form_open {
            // A new form starts empty, not with the last map's link.
            self.inputs.map_url.update(cx, |s, cx| {
                s.set_value(String::new(), window, cx);
                s.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub fn pick_map_model(&mut self, m: Model, cx: &mut Context<Self>) {
        self.maps.model = Some(m);
        self.maps.model_open = false;
        cx.notify();
    }

    pub fn build_map(&mut self, cx: &mut Context<Self>) {
        let url = self.inputs.map_url.read(cx).value().trim().to_string();
        let Some(source) = source_of(&url).filter(|_| url.starts_with("https://")) else {
            return self.toast("Paste a Notion page, Google Drive folder or doc, or Figma file link", cx);
        };
        let Some(model) = self.map_model() else {
            return self.toast("Connect T3 Code first: summaries run on your own agent", cx);
        };
        let map_id = uuid::Uuid::new_v4().to_string();
        self.maps.models.insert(map_id.clone(), model.clone());
        let _ = store::write(&self.cfg.data_dir, "map-models.json", &self.maps.models);
        self.maps.form_open = false;
        self.start_ingest(map_id, url, source, None, model, cx);
    }

    pub fn refresh_map(&mut self, map_id: String, cx: &mut Context<Self>) {
        let Some(map) = self.board.as_ref().and_then(|b| b.maps.get(&map_id)).cloned() else { return };
        if map.by != self.my_id() || self.maps.busy.contains_key(&map_id) || map.source == MapSource::File {
            return;
        }
        let Some(model) = self.maps.models.get(&map_id).cloned().or_else(|| self.map_model()) else {
            return self.toast("Connect T3 Code first: summaries run on your own agent", cx);
        };
        let (url, source) = (map.url.clone(), map.source);
        self.start_ingest(map_id, url, source, Some(map), model, cx);
    }

    pub(crate) fn start_ingest(&mut self, map_id: String, url: String, source: MapSource, existing: Option<ContextMap>, model: Model, cx: &mut Context<Self>) {
        let adapter = match source {
            MapSource::Notion => Some(adapter_for(ContextSource::Notion)),
            MapSource::Gdoc => Some(adapter_for(ContextSource::GoogleDrive)),
            MapSource::Figma => Some(adapter_for(ContextSource::Figma)),
            _ => None,
        };
        let auth_key = adapter.as_ref().map(|a| a.key()).unwrap_or("notion");
        let direct = adapter.and_then(|a| match a.mcp_support() {
            McpSupport::Supported { endpoint, .. } => self.context_auth.get(a.key()).cloned().map(|auth| McpSession::new(endpoint, auth)),
            _ => None,
        });
        let stored = self.board.as_ref().is_some_and(|b| b.sharing_mode == SharingMode::Stored);
        let target = AgentTarget {
            provider_instance_id: model.instance_id.clone(),
            model: model.model.clone(),
            project_id: self.board.as_ref().and_then(|b| b.project.as_ref()).map(|p| p.id.clone()),
            display_name: t3::agent_display_name(&model.instance_id),
            ..Default::default()
        };
        let rungs = t3::ladder(&self.models, &target);
        let job = IngestJob {
            rungs,
            map_id: map_id.clone(),
            url: url.clone(),
            source,
            existing: existing.clone(),
            direct,
            t3: self.t3.clone(),
            target,
            me: self.my_id().to_string(),
            data_dir: self.cfg.data_dir.clone(),
            stored,
            started: self.maps.jobs_started.clone(),
            threads: self.maps.job_threads.clone(),
        };
        self.maps.errors.remove(&map_id);
        self.maps.busy.insert(map_id.clone(), if existing.is_some() { "Refreshing…".into() } else { "Building the map. This can take a few minutes.".into() });
        cx.notify();
        let task = cx.background_executor().spawn(async move { if source == MapSource::Figma { crate::figma::run_figma_ingest(job) } else { run_ingest(job) } });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.maps.busy.remove(&map_id);
                let auth = match &res {
                    Ok(r) => r.auth.clone(),
                    Err((_, a)) => a.clone(),
                };
                if let Some(auth) = auth {
                    s.context_auth.insert(auth_key.into(), auth);
                    let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                }
                match res {
                    Err((e, _)) => {
                        s.maps.errors.insert(map_id.clone(), e.plain());
                        s.paste_map_done(&map_id, Some(&e), cx);
                    }
                    Ok(r) => {
                        s.send_map_result(&map_id, &url, source, existing.is_none(), r, cx);
                        s.paste_map_done(&map_id, None, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send_map_result(&mut self, map_id: &str, url: &str, source: MapSource, is_new: bool, r: IngestResult, cx: &mut Context<Self>) {
        self.maps.crawled.insert(map_id.into(), r.pages);
        if r.stale.is_empty() {
            self.maps.stale.remove(map_id);
        } else {
            self.maps.stale.insert(map_id.into(), r.stale.iter().cloned().collect());
        }
        if r.cut.is_some() || self.maps.cut.contains_key(map_id) {
            match r.cut {
                Some(c) => self.maps.cut.insert(map_id.into(), c),
                None => self.maps.cut.remove(map_id),
            };
            let _ = store::write(&self.cfg.data_dir, "map-cut.json", &self.maps.cut);
        }
        if let Some(e) = &r.error {
            self.maps.errors.insert(map_id.into(), format!("Some pages were not summarised: {e} Refresh to try them again."));
        }
        if is_new {
            let map = ContextMap {
                id: map_id.into(),
                by: self.my_id().into(),
                source,
                title: if r.title.is_empty() { url.chars().take(MAX_TITLE).collect() } else { r.title.clone() },
                url: safe_url(url),
                refreshed_at: None,
                version: None,
                canonical_of: None,
                items: BTreeMap::new(),
            };
            if !self.send(Op::MapPut { map }, cx) {
                return;
            }
        }
        let version_moved = r.version.is_some() && self.board.as_ref().and_then(|b| b.maps.get(map_id)).and_then(|m| m.version.clone()) != r.version;
        if r.unchanged || (r.upsert.is_empty() && r.remove.is_empty() && !version_moved) {
            self.maps.checked.insert(map_id.into(), t3::now_iso());
            return;
        }
        self.maps.checked.remove(map_id);
        let now = t3::now_iso();
        let chunks: Vec<&[MapItem]> = if r.upsert.is_empty() { vec![&[]] } else { r.upsert.chunks(CHUNK).collect() };
        let last = chunks.len() - 1;
        for (i, chunk) in chunks.into_iter().enumerate() {
            let remove = if i == last { r.remove.clone() } else { vec![] };
            let version = if i == last { r.version.clone().map(Some) } else { None };
            self.send(Op::MapItems { map_id: map_id.into(), upsert: chunk.to_vec(), remove, refreshed_at: Some(Some(now.clone())), version }, cx);
            self.maps.item_ops += 1;
        }
        for id in &r.remove {
            store::remove_context_text(&self.cfg.data_dir, &cache_key(map_id, id));
        }
        if let (Some(tr), false) = (self.transport.clone(), r.raws.is_empty()) {
            let (done, errors) = (self.maps.uploads.clone(), self.maps.upload_errors.clone());
            cx.background_executor().spawn(async move { upload_raws(tr, r.raws, done, errors) }).detach();
        }
    }

    /// Board owner: mark this map as the main copy over another map.
    pub fn mark_canonical(&mut self, map_id: String, other: Option<String>, cx: &mut Context<Self>) {
        if !self.is_board_owner() {
            return;
        }
        let Some(mut map) = self.board.as_ref().and_then(|b| b.maps.get(&map_id)).cloned() else { return };
        map.items.clear();
        map.canonical_of = other;
        self.send(Op::MapPut { map }, cx);
    }

    pub fn delete_map(&mut self, map_id: String, cx: &mut Context<Self>) {
        let Some(map) = self.board.as_ref().and_then(|b| b.maps.get(&map_id)) else { return };
        if map.by != self.my_id() && !self.is_board_owner() {
            return;
        }
        for id in map.items.keys() {
            store::remove_context_text(&self.cfg.data_dir, &cache_key(&map_id, id));
        }
        self.send(Op::MapDel { id: map_id }, cx);
    }

    pub fn open_map_item(&mut self, map_id: String, item_id: String, cx: &mut Context<Self>) {
        let key = Some((map_id, item_id));
        self.maps.open_item = if self.maps.open_item == key { None } else { key };
        cx.notify();
    }

    /// Adds or removes a map or "mapId/itemId" in a card's scope.
    pub fn toggle_scope(&mut self, card_id: String, source: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&card_id) else { return };
        if !self.can_plan(&card) {
            return;
        }
        let mut scope = card.scope.clone();
        if let Some(i) = scope.sources.iter().position(|s| s == &source) {
            scope.sources.remove(i);
        } else {
            scope.sources.push(source);
        }
        self.patch(&card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn toggle_scope_pages(&mut self, map_id: String, cx: &mut Context<Self>) {
        self.maps.scope_pages = if self.maps.scope_pages.as_deref() == Some(map_id.as_str()) { None } else { Some(map_id) };
        cx.notify();
    }

    /// Sends a page's text into the selected card's own thread. Driver only.
    pub fn send_page_to_thread(&mut self, map_id: String, item_id: String, cx: &mut Context<Self>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        let Some(thread) = card.t3.as_ref().map(|t| t.thread_id.clone()) else { return };
        if !self.drives(&card) || self.maps.sending_page {
            return;
        }
        let Some((map, item)) = self.board.as_ref().and_then(|b| b.maps.get(&map_id)).and_then(|m| m.items.get(&item_id).map(|i| (m.clone(), i.clone()))) else {
            return;
        };
        self.maps.sending_page = true;
        cx.notify();
        let (t3, dir, tr) = (self.t3.clone(), self.cfg.data_dir.clone(), self.transport.clone());
        let task = cx.background_executor().spawn(async move {
            let text = page_text(&dir, tr.as_ref(), &map, &item);
            let body = match text {
                Some(t) => format!("Context page \"{}\" ({}):\n\n{}", item.title, item.url, t.chars().take(30_000).collect::<String>()),
                None => format!("Read the context page \"{}\" with your own connector: {}", item.title, item.url),
            };
            t3::send_message(&t3, &thread, &body, &format!("collabcore:page:{}", uuid::Uuid::new_v4()))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.maps.sending_page = false;
                match res {
                    Ok(()) => s.toast("Sent the page to the thread", cx),
                    Err(e) => s.toast(format!("Couldn't send the page: {e:?}"), cx),
                }
            });
        })
        .detach();
    }

    /// Registers this app's read-only MCP server for the board's project in T3 Code (or removes it).
    pub fn register_pull_server(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(pull) = self.maps.pull.as_ref() else { return };
        let Some(project) = self.board.as_ref().and_then(|b| b.project.clone()) else {
            return self.toast("Pick the board's T3 Code project first", cx);
        };
        let server = if on { json!({ "url": pull.url(), "headers": { "Authorization": format!("Bearer {}", pull.token) } }) } else { Value::Null };
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move {
            t3.call("t3_mcp_server_update", json!({ "projectId": project.id, "name": "collabcore", "server": server }))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(_) => {
                    s.maps.registered = on;
                    s.toast(if on { "This project's threads can now read this board" } else { "Threads no longer read this board" }, cx);
                }
                Err(e) => s.toast(format!("T3 Code said no: {e}"), cx),
            });
        })
        .detach();
    }

    /// Gives the pull server the latest board.
    pub fn sync_pull(&self) {
        if let Some(p) = &self.maps.pull {
            let mut d = p.data.lock().unwrap();
            d.board = self.board.clone();
            d.transport = self.transport.clone();
            d.me = self.my_id().to_string();
            d.online = if self.live { self.online.clone() } else { vec![] };
            d.hashes = self.fetched_hashes.clone();
            d.files = self.local_files.clone();
        }
    }

    pub fn maps_state(&self) -> Value {
        let board_maps: Vec<Value> = self
            .board
            .as_ref()
            .map(|b| {
                b.maps
                    .values()
                    .map(|m| {
                        json!({
                            "id": m.id, "by": m.by, "title": m.title, "url": m.url, "source": source_word(m.source),
                            "refreshedAt": m.refreshed_at, "canonicalOf": m.canonical_of, "ownerNote": self.map_owner_note(m),
                            "usedBy": cards_using(b, &m.id).iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
                            "items": tree_rows(m).iter().map(|(d, i)| json!({
                                "id": i.id, "parentId": i.parent_id, "depth": d, "title": i.title, "url": i.url, "summary": i.summary,
                                "editedAt": i.edited_at, "contracts": i.contracts, "contentId": i.content_id, "hash": i.hash,
                                "duplicateOf": i.duplicate_of, "ingested": i.ingested, "kind": i.kind, "changed": i.changed, "nodeContentId": i.node_content_id,
                                "hasLocalText": store::read_context_text(&self.cfg.data_dir, &cache_key(&m.id, &i.id)).is_some(),
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "maps": board_maps,
            "formOpen": self.maps.form_open,
            "model": self.map_model().map(|m| format!("{}/{}", m.instance_id, m.model)),
            "busy": self.maps.busy,
            "errors": self.maps.errors,
            "checked": self.maps.checked,
            "crawled": self.maps.crawled,
            "openItem": self.maps.open_item,
            "jobsStarted": self.maps.jobs_started.load(Ordering::Relaxed),
            "jobThreads": *self.maps.job_threads.lock().unwrap(),
            "itemOps": self.maps.item_ops,
            "uploads": self.maps.uploads.load(Ordering::Relaxed),
            "uploadErrors": *self.maps.upload_errors.lock().unwrap(),
            "pullServer": self.maps.pull.as_ref().map(|p| json!({ "url": p.url(), "token": p.token })),
            "pullCalls": self.maps.pull.as_ref().map(|p| p.data.lock().unwrap().calls.clone()).unwrap_or_default(),
            "cut": self.maps.cut,
            "stale": self.maps.stale,
            "registered": self.maps.registered,
        })
    }
}
