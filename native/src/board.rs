// Port of src/shared/board.ts. The room runs the TS version, so field names and semantics must match it.
use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

pub type Json = Map<String, Value>;

pub const MAX_BOARD_NAME: usize = 200;
pub const MAX_TITLE: usize = 200;
pub const MAX_GOAL: usize = 2000;
pub const MAX_NOTE: usize = 500;
pub const MAX_REASON: usize = 500;
pub const MAX_PRS: usize = 50;
pub const MAX_URL: usize = 2048;
pub const MAX_THREAD_CONTEXT: usize = 20;
pub const MAX_BOARD_CONTEXT: usize = 50;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_SHARED_TEXT_BYTES: u64 = 64 * 1024;
pub const PROTOCOL_VERSION: u32 = 3;
pub const NOTICE_CAP: usize = 2000;
/// Spec, summary and notice text cap (MAX_TEXT in the room).
pub const MAX_TEXT: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DirectLookup {
    #[default]
    Default,
    Custom { server: String },
    None,
}

impl DirectLookup {
    pub fn short_label(&self) -> String {
        match self {
            Self::Default => "Default lookup server".into(),
            Self::Custom { server } => server.clone(),
            Self::None => "Same network only".into(),
        }
    }
}

/// Validates `host:port` (or `[ipv6]:port`) for custom Direct lookup servers, matching the room service validator.
pub fn is_valid_host_port(v: &str) -> bool {
    if v.len() < 3 || v.len() > 255 {
        return false;
    }
    if v.contains("://")
        || v.chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '\\' | '@'))
    {
        return false;
    }
    let (host, port_str) = if v.starts_with('[') {
        let Some((h, p)) = v.strip_prefix('[').and_then(|rest| rest.split_once("]:")) else {
            return false;
        };
        if h.is_empty() || !h.contains(':') || !h.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
            return false;
        }
        (h, p)
    } else {
        let Some((h, p)) = v.rsplit_once(':') else {
            return false;
        };
        if h.contains(':') || h.is_empty() || h.len() > 253 || h.starts_with('.') || h.ends_with('.') || h.contains("..") {
            return false;
        }
        if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return false;
        }
        if h.split('.').any(|label| label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-')) {
            return false;
        }
        (h, p)
    };
    let _ = host;
    if port_str.is_empty() || port_str.len() > 5 || port_str.starts_with('0') || !port_str.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    port_str.parse::<u16>().is_ok_and(|p| p >= 1)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SharingMode {
    #[default]
    None,
    Direct,
    Stored,
}

impl SharingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Not shared",
            Self::Direct => "Direct between teammates",
            Self::Stored => "Stored, encrypted",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::None => "Links and titles only. Files and page text stay on each person's machine.",
            Self::Direct => "Files go straight between machines while you're both online. Board text stays in the room.",
            Self::Stored => "Encrypted on your machine before saving so teammates can get it anytime.",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Direct => "direct",
            Self::Stored => "stored",
        }
    }
}

pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    if rest.is_empty() || url.len() > MAX_URL || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

pub fn is_https_url(url: &str) -> bool {
    url_host(url).is_some()
}

pub fn default_title_for_url(url: &str) -> String {
    let Some(host) = url_host(url) else {
        return String::new();
    };
    let after_scheme = url.strip_prefix("https://").unwrap_or(url);
    let path_and_more = after_scheme.split_once('/').map(|(_, p)| p).unwrap_or("");
    let path = path_and_more.split(['?', '#']).next().unwrap_or("");
    let raw_seg = path.split('/').rev().find(|s| !s.is_empty()).unwrap_or("");
    let decoded = raw_seg.replace("%20", " ").replace('+', " ");
    let mut cleaned = decoded.trim().to_string();
    // Strip Notion's trailing 32-hex page id (e.g. "Checkout-spec-0123456789abcdef...")
    if let Some((prefix, tail)) = cleaned.rsplit_once('-') {
        if tail.len() == 32 && tail.chars().all(|c| c.is_ascii_hexdigit()) && !prefix.is_empty() {
            cleaned = prefix.to_string();
        }
    }
    let candidate = cleaned.replace(['-', '_'], " ");
    let candidate = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
    let use_host = candidate.is_empty()
        || (candidate.len() >= 20 && candidate.chars().all(|c| c.is_ascii_hexdigit()));
    let title = if use_host {
        host.strip_prefix("www.").unwrap_or(&host).to_string()
    } else {
        candidate
    };
    title.chars().take(MAX_TITLE).collect()
}

pub fn human_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        let kb = bytes as f64 / KB as f64;
        if kb < 10.0 {
            format!("{kb:.1} KB")
        } else {
            format!("{:.0} KB", kb)
        }
    } else {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    }
}

fn deserialize_lossy_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let items: Vec<Value> = Vec::deserialize(d)?;
    Ok(items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

fn deserialize_lossy_map<'de, D, T>(d: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let entries: Map<String, Value> = Map::deserialize(d)?;
    Ok(entries.into_iter().filter_map(|(k, v)| serde_json::from_value(v).ok().map(|val| (k, val))).collect())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(default, rename = "accountId", skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardExpiry {
    pub last_activity_at: u64,
    pub warn_at: u64,
    pub expires_at: u64,
    pub warning: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Review {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub title: Option<String>,
    pub state: PrState,
    pub review: Option<Review>,
    /// Changed file paths. Absent on old data.
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Run {
    Idle,
    Running,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Latest {
    pub text: String,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFacts {
    pub run: Run,
    pub pending_requests: u64,
    #[serde(default, deserialize_with = "deserialize_lossy_vec")]
    pub pull_requests: Vec<PullRequest>,
    pub latest: Option<Latest>,
    pub seen_at: String,
    /// Files the branch changed against its base, read with plain local git (cap 300).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct T3Ref {
    pub environment_id: String,
    pub thread_id: String,
    /// The shared spec version the thread has. None: not tracked (attached or old data).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAs {
    Done,
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Closed {
    #[serde(rename = "as")]
    pub as_: CloseAs,
    pub reason: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    pub by: String,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spec {
    pub text: String,
    pub version: u64,
    pub by: String,
    pub at: String,
}

/// `sources` hold a map id or "mapId/itemId".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CardScope {
    #[serde(default)]
    pub regions: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub endpoints: Vec<String>,
}

/// Typed view of a card whose `kind` is "thread". Cards are stored as raw JSON so other kinds round-trip untouched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCard {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub updated_at: String,
    pub owner_id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub goal: String,
    pub t3: Option<T3Ref>,
    pub facts: Option<ThreadFacts>,
    pub closed: Option<Closed>,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub spec: Option<Spec>,
    #[serde(default)]
    pub scope: CardScope,
}

impl ThreadCard {
    /// Who builds it: the assignee when set, else the creator.
    pub fn driver(&self) -> &str {
        self.assignee_id.as_deref().unwrap_or(&self.owner_id)
    }

    pub fn from_json(card: &Json) -> Option<ThreadCard> {
        if card.get("kind").and_then(Value::as_str) != Some("thread") {
            return None;
        }
        serde_json::from_value(Value::Object(card.clone())).ok()
    }

    pub fn to_json(&self) -> Json {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Json::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// One member asking another to look at a thread, or anyone when `to` is None. Asks on the board are always open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    pub id: String,
    pub card_id: String,
    pub from: String,
    pub to: Option<String>,
    pub note: String,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AskOutcome {
    Accepted,
    Dismissed,
    Withdrawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextSource {
    Notion,
    GoogleDrive,
    Figma,
    Slack,
    Github,
    Linear,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextVia {
    Mcp,
    Link,
    /// Read from the user's signed-in Chrome (one tab, opened and closed by CollabCore).
    Browser,
    /// A public page read with a plain HTTP GET (no cookies, no model).
    Web,
}

impl ContextVia {
    /// True when CollabCore holds the page's text, not only its URL.
    pub fn has_text(via: Option<Self>) -> bool {
        matches!(via, Some(Self::Mcp | Self::Browser | Self::Web))
    }
}

impl ContextSource {
    pub fn from_url(url: &str) -> Self {
        let Some(host) = url_host(url) else {
            return Self::Link;
        };
        if host == "notion.so" || host.ends_with(".notion.so") || host == "notion.site" || host.ends_with(".notion.site") {
            Self::Notion
        } else if matches!(
            host.as_str(),
            "drive.google.com" | "docs.google.com" | "sheets.google.com" | "slides.google.com" | "forms.google.com"
        ) {
            Self::GoogleDrive
        } else if host == "figma.com" || host.ends_with(".figma.com") {
            Self::Figma
        } else if host == "slack.com" || host.ends_with(".slack.com") {
            Self::Slack
        } else if host == "github.com" || host.ends_with(".github.com") || host == "gist.github.com" {
            Self::Github
        } else if host == "linear.app" {
            Self::Linear
        } else {
            Self::Link
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Notion => "Notion",
            Self::GoogleDrive => "Google Drive",
            Self::Figma => "Figma",
            Self::Slack => "Slack",
            Self::Github => "GitHub",
            Self::Linear => "Linear",
            Self::Link => "Link",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Notion => "N",
            Self::GoogleDrive => "D",
            Self::Figma => "F",
            Self::Slack => "S",
            Self::Github => "G",
            Self::Linear => "Li",
            Self::Link => "L",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ContextScope {
    Board,
    Thread {
        #[serde(rename = "cardId")]
        card_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ContextItem {
    Link {
        id: String,
        url: String,
        title: String,
        source: ContextSource,
        #[serde(rename = "docKind", default, skip_serializing_if = "Option::is_none")]
        doc_kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<ContextVia>,
        #[serde(rename = "fetchedAt", default, skip_serializing_if = "Option::is_none")]
        fetched_at: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shared: bool,
        #[serde(rename = "sharedSize", default, skip_serializing_if = "Option::is_none")]
        shared_size: Option<u64>,
        #[serde(rename = "sharedHash", default, skip_serializing_if = "Option::is_none")]
        shared_hash: Option<String>,
        #[serde(rename = "addedBy")]
        added_by: String,
        at: String,
        scope: ContextScope,
    },
    File {
        id: String,
        name: String,
        size: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shared: bool,
        #[serde(rename = "sharedSize", default, skip_serializing_if = "Option::is_none")]
        shared_size: Option<u64>,
        #[serde(rename = "sharedHash", default, skip_serializing_if = "Option::is_none")]
        shared_hash: Option<String>,
        #[serde(rename = "addedBy")]
        added_by: String,
        at: String,
        scope: ContextScope,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextLinkPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(rename = "docKind", skip_serializing_if = "Option::is_none")]
    pub doc_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<ContextVia>,
    #[serde(rename = "fetchedAt", skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
}

impl ContextItem {
    pub fn id(&self) -> &str {
        match self {
            Self::Link { id, .. } | Self::File { id, .. } => id,
        }
    }

    pub fn is_shared(&self) -> bool {
        match self {
            Self::Link { shared, .. } | Self::File { shared, .. } => *shared,
        }
    }

    pub fn shared_size(&self) -> Option<u64> {
        match self {
            Self::Link { shared_size, .. } | Self::File { shared_size, .. } => *shared_size,
        }
    }

    pub fn shared_hash(&self) -> Option<&str> {
        match self {
            Self::Link { shared_hash, .. } | Self::File { shared_hash, .. } => shared_hash.as_deref(),
        }
    }

    pub fn is_file(&self) -> bool {
        matches!(self, Self::File { .. })
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Link { title, .. } => title,
            Self::File { name, .. } => name,
        }
    }

    pub fn added_by(&self) -> &str {
        match self {
            Self::Link { added_by, .. } | Self::File { added_by, .. } => added_by,
        }
    }

    pub fn at(&self) -> &str {
        match self {
            Self::Link { at, .. } | Self::File { at, .. } => at,
        }
    }

    pub fn scope(&self) -> &ContextScope {
        match self {
            Self::Link { scope, .. } | Self::File { scope, .. } => scope,
        }
    }

    pub fn is_board(&self) -> bool {
        matches!(self.scope(), ContextScope::Board)
    }

    pub fn thread_card_id(&self) -> Option<&str> {
        match self.scope() {
            ContextScope::Thread { card_id } => Some(card_id.as_str()),
            ContextScope::Board => None,
        }
    }

    pub fn badge(&self) -> String {
        match self {
            Self::Link { source, .. } => source.badge().to_string(),
            Self::File { name, .. } => name
                .rsplit_once('.')
                .and_then(|(_, ext)| ext.chars().find(|c| c.is_ascii_alphanumeric()))
                .map(|c| c.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| "F".to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum HistoryEvent {
    Created,
    Linked,
    Closed {
        #[serde(rename = "as")]
        as_: CloseAs,
    },
    Reopened,
    Goal,
    Asked {
        to: Option<String>,
    },
    Answered {
        #[serde(rename = "as")]
        as_: AskOutcome,
        from: String,
        to: Option<String>,
    },
    Pr {
        number: u64,
        state: PrState,
    },
    #[serde(rename = "context-added")]
    ContextAdded {
        label: String,
    },
    #[serde(rename = "context-removed")]
    ContextRemoved {
        label: String,
    },
}

/// Written only by the room, oldest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: u64,
    pub at: String,
    pub by: String,
    pub card_id: String,
    pub event: HistoryEvent,
}

pub const HISTORY_CAP: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardProject {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ingested {
    pub by: String,
    pub model: String,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MapItemKind {
    Page,
    Frame,
    Attachment,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapItem {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub url: String,
    pub kind: MapItemKind,
    pub summary: String,
    pub edited_at: String,
    #[serde(default)]
    pub contracts: Vec<String>,
    pub content_id: Option<String>,
    pub hash: Option<String>,
    pub duplicate_of: Option<String>,
    pub ingested: Ingested,
    /// Frames: bounds [x, y, w, h] (fractions of the frame) of the nodes that changed in this edit. None: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<Vec<[f64; 4]>>,
    /// Frames on a Stored board: content id and sha-256 of the frame's node data, so any member can read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_content_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_hash: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MapSource {
    Notion,
    Gdoc,
    Figma,
    File,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMap {
    pub id: String,
    pub by: String,
    pub source: MapSource,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub refreshed_at: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub canonical_of: Option<String>,
    /// Sent only on a map's first `map.put`; the room refuses items on an existing map.
    #[serde(default, deserialize_with = "deserialize_lossy_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, MapItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    pub id: String,
    pub map_id: String,
    pub frame_id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub label: String,
    pub card_id: Option<String>,
    #[serde(default)]
    pub endpoints: Vec<String>,
    pub by: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoticeKind {
    HeadsUp,
    MustReview,
    Report,
    Bounce,
    Reversed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeState {
    New,
    Pulled,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeFrom {
    pub source: String,
    pub item_id: Option<String>,
    pub decision_id: Option<String>,
    pub card_id: Option<String>,
    #[serde(default)]
    pub prs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub id: String,
    pub to: String,
    pub kind: NoticeKind,
    pub text: String,
    pub from: NoticeFrom,
    pub state: NoticeState,
    /// A member id, or "room".
    pub by: String,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Region,
    Page,
    Contract,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProposalTarget {
    pub kind: TargetKind,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalState {
    Bounced,
    #[default]
    Open,
    Approved,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub by: String,
    pub text: String,
    pub at: String,
}

/// In `proposal.add` a client leaves state, check, added, removed and replies to the room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub from: Option<String>,
    pub to: String,
    pub by: String,
    pub change: String,
    pub reason: String,
    pub target: ProposalTarget,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub state: ProposalState,
    #[serde(default)]
    pub check: Option<String>,
    #[serde(default)]
    pub replies: Vec<Reply>,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecisionOutcome {
    Approved,
    Rejected,
    Logged,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionTarget {
    pub kind: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub id: String,
    pub proposal_id: Option<String>,
    pub ledger_id: Option<String>,
    pub by: String,
    pub text: String,
    pub why: String,
    pub outcome: DecisionOutcome,
    pub target: Option<DecisionTarget>,
    #[serde(default)]
    pub possibly_reversed_by: Option<String>,
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProofSource {
    Figma,
    Notion,
    Email,
    File,
    Manual,
    Linear,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProofAttachment {
    pub url: String,
    pub text: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proof {
    pub quote: String,
    pub author: String,
    pub at: String,
    pub url: String,
    pub source: ProofSource,
    pub attachment: Option<ProofAttachment>,
    pub frame_id: Option<String>,
    pub crop: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerAnswer {
    #[serde(flatten)]
    pub proof: Proof,
    pub why: String,
    /// false shows as "possibly answered".
    pub sure: bool,
    /// The part of the ask still open when this answers only part of it, else "".
    #[serde(default)]
    pub left: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LedgerState {
    Open,
    Answered,
    Superseded,
    Confirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LedgerFlag {
    Orphaned,
    Conflict,
    Mismatch,
    Ambiguous,
    NoOwner,
    Duplicate,
    Reversed,
    Partial,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerItem {
    pub id: String,
    pub ask: Proof,
    pub state: LedgerState,
    #[serde(default)]
    pub flags: Vec<LedgerFlag>,
    #[serde(default)]
    pub candidates: Vec<String>,
    pub owner_id: Option<String>,
    /// The member who owned it and left the board; the lead holds it until it gets a new owner.
    #[serde(default)]
    pub owner_left: Option<String>,
    pub raised_by: String,
    pub answer: Option<LedgerAnswer>,
    pub region_id: Option<String>,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default)]
    pub closed_in_source: bool,
    pub decision_id: Option<String>,
    pub ingested: Ingested,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: String,
    pub name: String,
    #[serde(default, rename = "sharingMode")]
    pub sharing_mode: SharingMode,
    #[serde(default, rename = "directLookup", skip_serializing_if = "Option::is_none")]
    pub direct_lookup: Option<DirectLookup>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub members: BTreeMap<String, Member>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub cards: BTreeMap<String, Json>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub wires: BTreeMap<String, Wire>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub asks: BTreeMap<String, Ask>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub contexts: BTreeMap<String, ContextItem>,
    #[serde(default, deserialize_with = "deserialize_lossy_vec")]
    pub history: Vec<HistoryEntry>,
    /// Set by the room only.
    #[serde(default, rename = "ownerId")]
    pub owner_id: Option<String>,
    /// The T3 Code project of this board.
    #[serde(default)]
    pub project: Option<BoardProject>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub maps: BTreeMap<String, ContextMap>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub regions: BTreeMap<String, Region>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub notices: BTreeMap<String, Notice>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub proposals: BTreeMap<String, Proposal>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub decisions: BTreeMap<String, Decision>,
    #[serde(default, deserialize_with = "deserialize_lossy_map")]
    pub ledger: BTreeMap<String, LedgerItem>,
    /// Members who left the board. Their records stay so their names still show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
}

impl Board {
    /// Board-level shared context items, oldest first.
    pub fn board_contexts(&self) -> Vec<&ContextItem> {
        let mut items: Vec<&ContextItem> = self.contexts.values().filter(|c| c.is_board()).collect();
        items.sort_by(|a, b| a.at().cmp(b.at()).then_with(|| a.id().cmp(b.id())));
        items
    }

    /// Applicable context for a thread: thread's own items + board-level shared items, thread items first then shared.
    pub fn contexts_for_thread(&self, card_id: &str) -> Vec<&ContextItem> {
        let mut items: Vec<&ContextItem> = self
            .contexts
            .values()
            .filter(|c| c.is_board() || c.thread_card_id() == Some(card_id))
            .collect();
        items.sort_by(|a, b| a.is_board().cmp(&b.is_board()).then_with(|| a.at().cmp(b.at())).then_with(|| a.id().cmp(b.id())));
        items
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    #[serde(rename = "board.rename")]
    BoardRename { name: String },
    #[serde(rename = "board.sharing")]
    BoardSharing {
        mode: SharingMode,
        #[serde(default, rename = "directLookup", skip_serializing_if = "Option::is_none")]
        direct_lookup: Option<DirectLookup>,
    },
    #[serde(rename = "member.put")]
    MemberPut { member: Member },
    /// A member leaves the board; their open ledger items go to the lead.
    #[serde(rename = "member.leave")]
    MemberLeave { id: String },
    #[serde(rename = "card.add")]
    CardAdd { card: Json },
    #[serde(rename = "card.patch")]
    CardPatch { id: String, patch: Json },
    #[serde(rename = "card.del")]
    CardDel { id: String },
    #[serde(rename = "wire.add")]
    WireAdd { wire: Wire },
    #[serde(rename = "wire.del")]
    WireDel { id: String },
    #[serde(rename = "ask.add")]
    AskAdd { ask: Ask },
    #[serde(rename = "ask.resolve")]
    AskResolve {
        id: String,
        #[serde(rename = "as")]
        as_: AskOutcome,
    },
    #[serde(rename = "context.add")]
    ContextAdd { item: ContextItem },
    #[serde(rename = "context.patch")]
    ContextPatch { id: String, patch: ContextLinkPatch },
    #[serde(rename = "context.share")]
    ContextShare {
        id: String,
        shared: bool,
        #[serde(rename = "sharedSize", default, skip_serializing_if = "Option::is_none")]
        shared_size: Option<u64>,
        #[serde(rename = "sharedHash", default, skip_serializing_if = "Option::is_none")]
        shared_hash: Option<String>,
    },
    #[serde(rename = "context.del")]
    ContextDel { id: String },
    #[serde(rename = "board.project")]
    BoardProject { project: Option<BoardProject> },
    #[serde(rename = "board.owner")]
    BoardOwner { to: String },
    /// Board owner only: the room forgets which install holds this member id. Board state does not change.
    #[serde(rename = "member.reset")]
    MemberReset { id: String },
    #[serde(rename = "map.put")]
    MapPut { map: ContextMap },
    #[serde(rename = "map.items")]
    MapItems {
        #[serde(rename = "mapId")]
        map_id: String,
        #[serde(deserialize_with = "deserialize_lossy_vec")]
        upsert: Vec<MapItem>,
        remove: Vec<String>,
        /// None: keep the stored value. Some(None): clear it.
        #[serde(rename = "refreshedAt", default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        refreshed_at: Option<Option<String>>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        version: Option<Option<String>>,
    },
    #[serde(rename = "map.del")]
    MapDel { id: String },
    #[serde(rename = "region.put")]
    RegionPut { region: Region },
    #[serde(rename = "region.del")]
    RegionDel { id: String },
    #[serde(rename = "notice.add")]
    NoticeAdd { notice: Notice },
    #[serde(rename = "notice.state")]
    NoticeState { id: String, state: NoticeState },
    #[serde(rename = "proposal.add")]
    ProposalAdd { proposal: Proposal },
    /// A client sends id and text; the room adds by and at.
    #[serde(rename = "proposal.reply")]
    ProposalReply {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
    },
    #[serde(rename = "proposal.resolve")]
    ProposalResolve { id: String, outcome: ProposalState, why: String },
    #[serde(rename = "decision.add")]
    DecisionAdd { decision: Decision },
    #[serde(rename = "ledger.put")]
    LedgerPut {
        #[serde(deserialize_with = "deserialize_lossy_vec")]
        items: Vec<LedgerItem>,
        remove: Vec<String>,
    },
    #[serde(rename = "ledger.confirm")]
    LedgerConfirm { id: String, accept: bool },
    #[serde(rename = "ledger.owner")]
    LedgerOwner {
        id: String,
        #[serde(rename = "ownerId")]
        owner_id: Option<String>,
    },
    /// An op from a newer room. Applying it changes nothing.
    #[serde(other)]
    Unknown,
}

/// Tells a present key (even `null`) from an absent one: absent stays None through `default`.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PeerSignal {
    Offer { sdp: String },
    Answer { sdp: String },
    Candidate { candidate: String },
    Reject { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ClientMessage {
    Hello {
        member: Member,
        #[serde(rename = "protocolVersion")]
        protocol_version: u32,
        /// This install's member secret. With sign-in off the room binds the member id to its hash on first hello.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<String>,
    },
    Op { op: Op },
    Signal {
        to: String,
        #[serde(rename = "transferId")]
        transfer_id: String,
        #[serde(rename = "itemId")]
        item_id: String,
        signal: PeerSignal,
    },
    Touch,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ServerMessage {
    Snapshot {
        board: Board,
        online: Vec<String>,
        #[serde(default)]
        expiry: Option<BoardExpiry>,
    },
    Op { op: Op, by: String },
    Presence { online: Vec<String> },
    History { entry: HistoryEntry },
    Pong,
    Signal {
        from: String,
        #[serde(rename = "transferId")]
        transfer_id: String,
        #[serde(rename = "itemId")]
        item_id: String,
        signal: PeerSignal,
    },
    Expiry { expiry: BoardExpiry },
    Error {
        code: String,
        message: String,
        #[serde(default)]
        limit: Option<u64>,
        #[serde(default)]
        used: Option<u64>,
    },
    /// Sent to the sender only, when the room refuses an op.
    Refused {
        op: String,
        #[serde(default)]
        id: Option<String>,
        reason: String,
    },
    /// A message from a newer room. Ignored.
    #[serde(other)]
    Unknown,
}

fn valid_parent(board: &Board, card_id: &str, parent_id: Option<&str>) -> bool {
    let Some(pid) = parent_id else { return true };
    if pid == card_id {
        return false;
    }
    if board.cards.get(pid).and_then(|c| c.get("kind")).and_then(Value::as_str) != Some("thread") {
        return false;
    }
    let mut seen = HashSet::new();
    seen.insert(card_id);
    let mut cur = Some(pid);
    while let Some(id) = cur {
        if !seen.insert(id) {
            return false;
        }
        cur = board
            .cards
            .get(id)
            .filter(|c| c.get("kind").and_then(Value::as_str) == Some("thread"))
            .and_then(|c| c.get("parentId"))
            .and_then(Value::as_str);
    }
    true
}

/// The one place board state changes, mirroring applyOp in board.ts.
/// A must-review notice nobody pulled yet: the card may not be marked done, and the notice may not be skipped (board.ts).
pub fn must_review_waits(board: &Board, card_id: &str) -> bool {
    board.notices.values().any(|n| n.to == card_id && n.kind == NoticeKind::MustReview && n.state == NoticeState::New)
}

pub fn apply_op(board: &mut Board, op: &Op) {
    match op {
        Op::BoardRename { name } => board.name = name.clone(),
        Op::BoardSharing { mode, direct_lookup } => {
            if board.sharing_mode == SharingMode::None && matches!(mode, SharingMode::Direct | SharingMode::Stored) {
                board.sharing_mode = *mode;
                if *mode == SharingMode::Direct {
                    board.direct_lookup = direct_lookup.clone();
                }
            }
        }
        Op::MemberPut { member } => {
            board.members.insert(member.id.clone(), member.clone());
            board.left.retain(|l| *l != member.id);
        }
        Op::MemberLeave { id } => {
            if !board.members.contains_key(id) || board.owner_id.as_deref() == Some(id.as_str()) || board.left.contains(id) {
                return;
            }
            let lead = board.owner_id.clone();
            for item in board.ledger.values_mut() {
                let open = item.state == LedgerState::Open || (item.state == LedgerState::Answered && item.answer.as_ref().is_some_and(|a| !a.sure));
                if item.owner_id.as_deref() == Some(id.as_str()) && open {
                    item.owner_id = lead.clone();
                    item.owner_left = Some(id.clone());
                }
            }
            board.left.push(id.clone());
        }
        Op::CardAdd { card } => {
            if let Some(id) = card.get("id").and_then(Value::as_str) {
                if board.cards.contains_key(id) {
                    return;
                }
                if card.get("kind").and_then(Value::as_str) == Some("thread") {
                    let pid = card.get("parentId").and_then(Value::as_str);
                    if !valid_parent(board, id, pid) {
                        return;
                    }
                }
                board.cards.insert(id.to_string(), card.clone());
            }
        }
        Op::CardPatch { id, patch } => {
            let is_thread = board.cards.get(id).and_then(|c| c.get("kind")).and_then(Value::as_str) == Some("thread");
            if is_thread && patch.contains_key("parentId") {
                let pid = patch.get("parentId").and_then(Value::as_str);
                if !valid_parent(board, id, pid) {
                    return;
                }
            }
            let done = patch.get("closed").and_then(|c| c.get("as")).and_then(Value::as_str) == Some("done");
            if is_thread && done && must_review_waits(board, id) {
                return;
            }
            let Some(card) = board.cards.get_mut(id) else { return };
            let (card_id, kind) = (card.get("id").cloned(), card.get("kind").cloned());
            for (k, v) in patch {
                card.insert(k.clone(), v.clone());
            }
            card.insert("id".into(), card_id.unwrap_or(Value::Null));
            card.insert("kind".into(), kind.unwrap_or(Value::Null));
        }
        Op::CardDel { id } => {
            board.cards.remove(id);
            board.wires.retain(|_, w| &w.from != id && &w.to != id);
            for c in board.cards.values_mut() {
                let is_child = c.get("kind").and_then(Value::as_str) == Some("thread")
                    && c.get("parentId").and_then(Value::as_str) == Some(id.as_str());
                if is_child {
                    c.insert("parentId".into(), Value::Null);
                }
            }
            board.asks.retain(|_, a| &a.card_id != id);
            board.contexts.retain(|_, c| c.thread_card_id() != Some(id.as_str()));
        }
        Op::WireAdd { wire } => {
            if wire.from != wire.to
                && board.cards.contains_key(&wire.from)
                && board.cards.contains_key(&wire.to)
                && !board.wires.contains_key(&wire.id)
                && !board.wires.values().any(|w| w.from == wire.from && w.to == wire.to)
            {
                board.wires.insert(wire.id.clone(), wire.clone());
            }
        }
        Op::WireDel { id } => {
            board.wires.remove(id);
        }
        Op::AskAdd { ask } => {
            let card = board.cards.get(&ask.card_id);
            let open_thread = card.and_then(|c| c.get("kind")).and_then(Value::as_str) == Some("thread")
                && card.and_then(|c| c.get("closed")).is_none_or(Value::is_null);
            if open_thread && !board.asks.contains_key(&ask.id) {
                board.asks.insert(ask.id.clone(), ask.clone());
            }
        }
        Op::AskResolve { id, .. } => {
            board.asks.remove(id);
        }
        Op::ContextAdd { item } => {
            if board.contexts.contains_key(item.id()) {
                return;
            }
            match item.scope() {
                ContextScope::Thread { card_id } => {
                    let is_thread = board.cards.get(card_id).and_then(|c| c.get("kind")).and_then(Value::as_str) == Some("thread");
                    if !is_thread {
                        return;
                    }
                }
                ContextScope::Board => {
                    if matches!(item, ContextItem::File { .. }) {
                        return;
                    }
                }
            }
            board.contexts.insert(item.id().to_string(), item.clone());
        }
        Op::ContextPatch { id, patch } => {
            if let Some(ContextItem::Link { title, doc_kind, via, fetched_at, .. }) = board.contexts.get_mut(id) {
                if let Some(t) = &patch.title {
                    *title = t.clone();
                }
                if let Some(k) = &patch.doc_kind {
                    *doc_kind = Some(k.clone());
                }
                if let Some(v) = patch.via {
                    *via = Some(v);
                }
                if let Some(f) = &patch.fetched_at {
                    *fetched_at = Some(f.clone());
                }
            }
        }
        Op::ContextShare { id, shared, shared_size, shared_hash } => {
            if board.sharing_mode == SharingMode::None {
                return;
            }
            if let Some(item) = board.contexts.get_mut(id) {
                let (s, sz, sh) = match item {
                    ContextItem::Link { shared, shared_size, shared_hash, .. }
                    | ContextItem::File { shared, shared_size, shared_hash, .. } => (shared, shared_size, shared_hash),
                };
                if *shared {
                    if let (Some(size), Some(hash)) = (shared_size, shared_hash) {
                        *s = true;
                        *sz = Some(*size);
                        *sh = Some(hash.clone());
                    }
                } else {
                    *s = false;
                    *sz = None;
                    *sh = None;
                }
            }
        }
        Op::ContextDel { id } => {
            board.contexts.remove(id);
        }
        Op::BoardProject { project } => board.project = project.clone(),
        Op::BoardOwner { to } => {
            if board.members.contains_key(to) {
                board.owner_id = Some(to.clone());
            }
        }
        Op::MemberReset { .. } => {}
        Op::MapPut { map } => {
            let mut map = map.clone();
            if let Some(prev) = board.maps.get(&map.id) {
                map.items = prev.items.clone();
            }
            board.maps.insert(map.id.clone(), map);
        }
        Op::MapItems { map_id, upsert, remove, refreshed_at, version } => {
            let Some(map) = board.maps.get_mut(map_id) else { return };
            for id in remove {
                map.items.remove(id);
            }
            for item in upsert {
                map.items.insert(item.id.clone(), item.clone());
            }
            if let Some(r) = refreshed_at {
                map.refreshed_at = r.clone();
            }
            if let Some(v) = version {
                map.version = v.clone();
            }
        }
        Op::MapDel { id } => {
            board.maps.remove(id);
        }
        Op::RegionPut { region } => {
            board.regions.insert(region.id.clone(), region.clone());
        }
        Op::RegionDel { id } => {
            board.regions.remove(id);
        }
        Op::NoticeAdd { notice } => {
            if board.notices.contains_key(&notice.id) {
                return;
            }
            board.notices.insert(notice.id.clone(), notice.clone());
            let over = board.notices.len().saturating_sub(NOTICE_CAP);
            if over > 0 {
                let mut old: Vec<(String, String)> =
                    board.notices.values().filter(|n| n.state != NoticeState::New).map(|n| (n.at.clone(), n.id.clone())).collect();
                old.sort();
                for (_, id) in old.into_iter().take(over) {
                    board.notices.remove(&id);
                }
            }
        }
        Op::NoticeState { id, state } => {
            if let Some(n) = board.notices.get_mut(id).filter(|n| !(*state == NoticeState::Skipped && n.kind == NoticeKind::MustReview)) {
                n.state = *state;
            }
        }
        Op::ProposalAdd { proposal } => {
            if !board.proposals.contains_key(&proposal.id) {
                board.proposals.insert(proposal.id.clone(), proposal.clone());
            }
        }
        Op::ProposalReply { id, text, by, at } => {
            let (Some(p), Some(by), Some(at)) = (board.proposals.get_mut(id), by, at) else { return };
            p.replies.push(Reply { by: by.clone(), text: text.clone(), at: at.clone() });
        }
        Op::ProposalResolve { id, outcome, .. } => {
            if let Some(p) = board.proposals.get_mut(id).filter(|p| p.state == ProposalState::Open) {
                p.state = *outcome;
            }
        }
        Op::DecisionAdd { decision } => {
            board.decisions.insert(decision.id.clone(), decision.clone());
        }
        Op::LedgerPut { items, remove } => {
            for id in remove {
                board.ledger.remove(id);
            }
            for item in items {
                board.ledger.insert(item.id.clone(), item.clone());
            }
        }
        Op::LedgerConfirm { id, accept } => {
            let Some(item) = board.ledger.get_mut(id).filter(|l| l.answer.is_some()) else { return };
            if *accept {
                item.state = LedgerState::Confirmed;
            } else {
                item.answer = None;
                item.state = LedgerState::Open;
            }
        }
        Op::LedgerOwner { id, owner_id } => {
            if let Some(item) = board.ledger.get_mut(id) {
                item.owner_id = owner_id.clone();
                item.owner_left = None;
            }
        }
        Op::Unknown => {}
    }
}

/// Done and total over the direct children of a card that are not dropped.
pub fn rollup_of(board: &Board, card_id: &str) -> (usize, usize) {
    let kids: Vec<ThreadCard> = board
        .cards
        .values()
        .filter_map(ThreadCard::from_json)
        .filter(|c| c.parent_id.as_deref() == Some(card_id) && c.closed.as_ref().is_none_or(|x| x.as_ != CloseAs::Dropped))
        .collect();
    (kids.iter().filter(|c| c.closed.is_some()).count(), kids.len())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Collision {
    pub a: String,
    pub b: String,
    pub files: Vec<String>,
}

/// Pairs of open thread cards that change the same file: local `facts.files` plus the files of open pull requests. Cards in id order, files sorted.
pub fn collisions_of(board: &Board) -> Vec<Collision> {
    let open: Vec<(String, std::collections::BTreeSet<String>)> = board
        .cards
        .values()
        .filter_map(ThreadCard::from_json)
        .filter(|c| c.closed.is_none())
        .map(|c| {
            let local = c.facts.iter().flat_map(|f| f.files.iter().cloned());
            let files = c.facts.iter().flat_map(|f| &f.pull_requests).filter(|p| p.state == PrState::Open).flat_map(|p| p.files.iter().cloned()).chain(local).collect();
            (c.id, files)
        })
        .filter(|(_, f): &(String, std::collections::BTreeSet<String>)| !f.is_empty())
        .collect();
    let mut out = vec![];
    for (i, (a, fa)) in open.iter().enumerate() {
        for (b, fb) in &open[i + 1..] {
            let files: Vec<String> = fa.intersection(fb).cloned().collect();
            if !files.is_empty() {
                out.push(Collision { a: a.clone(), b: b.clone(), files });
            }
        }
    }
    out
}

/// Ledger items still open for a card: state open, or answered but not sure.
pub fn open_items_for<'a>(board: &'a Board, card_id: &str) -> Vec<&'a LedgerItem> {
    let regions = board.cards.get(card_id).and_then(ThreadCard::from_json).map(|c| c.scope.regions).unwrap_or_default();
    board
        .ledger
        .values()
        .filter(|l| l.state == LedgerState::Open || (l.state == LedgerState::Answered && l.answer.as_ref().is_some_and(|a| !a.sure)))
        .filter(|l| l.scope.iter().any(|c| c == card_id) || l.region_id.as_ref().is_some_and(|r| regions.contains(r)))
        .collect()
}

/// Appends a room-written entry, keeping only the newest HISTORY_CAP, mirroring addHistory in board.ts.
pub fn add_history(board: &mut Board, entry: HistoryEntry) {
    board.history.push(entry);
    let over = board.history.len().saturating_sub(HISTORY_CAP);
    board.history.drain(..over);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotStarted,
    Working,
    NeedsSomeone,
    InReview,
    ReadyToFinish,
    Idle,
    Done,
    Dropped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::NotStarted => "Not started",
            Status::Working => "Working",
            Status::NeedsSomeone => "Needs someone",
            Status::InReview => "In review",
            Status::ReadyToFinish => "Landing",
            Status::Idle => "Idle",
            Status::Done => "Done",
            Status::Dropped => "Dropped",
        }
    }
}

pub fn status_of(card: &ThreadCard) -> Status {
    if let Some(closed) = &card.closed {
        return match closed.as_ {
            CloseAs::Done => Status::Done,
            CloseAs::Dropped => Status::Dropped,
        };
    }
    let Some(f) = card.facts.as_ref().filter(|_| card.t3.is_some()) else { return Status::NotStarted };
    if f.run == Run::Waiting || f.pending_requests > 0 {
        return Status::NeedsSomeone;
    }
    if f.run == Run::Running {
        return Status::Working;
    }
    let prs: Vec<_> = f.pull_requests.iter().filter(|p| p.state != PrState::Closed).collect();
    if prs.iter().any(|p| p.state == PrState::Open) {
        return Status::InReview;
    }
    if !prs.is_empty() {
        return Status::ReadyToFinish;
    }
    Status::Idle
}

/// "2 of 3 PRs merged", or None when the thread has no PRs yet.
pub fn progress_of(card: &ThreadCard) -> Option<String> {
    let prs: Vec<_> = card.facts.iter().flat_map(|f| &f.pull_requests).filter(|p| p.state != PrState::Closed).collect();
    if prs.is_empty() {
        return None;
    }
    let merged = prs.iter().filter(|p| p.state == PrState::Merged).count();
    Some(format!("{merged} of {} PR{} merged", prs.len(), if prs.len() == 1 { "" } else { "s" }))
}

/// The link that opens a thread in the owner's desktop T3 Code.
pub fn thread_link(t3: &T3Ref) -> String {
    format!("t3code://threads/{}/{}", t3.environment_id, t3.thread_id)
}
