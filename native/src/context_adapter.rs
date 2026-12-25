// Context adapters: one interface, one normalized document shape, and one implementation per source
// (Notion, Google Drive, Figma, Slack, GitHub, generic link).
// MCP first: each adapter connects to its source's remote MCP server when supported and falls back
// cleanly to a normalized link item when remote MCP is unavailable or a fetch fails.
use crate::board::{ContextSource, ContextVia, MAX_TITLE, default_title_for_url};
use crate::mcp::{McpError, McpSession, urldecode};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_STORED_TEXT_CHARS: usize = 16_000;
pub const MAX_AGENT_TEXT_CHARS: usize = 6_000;

/// Every source, for the state that the tests read.
#[cfg(feature = "automation")]
pub const ALL_SOURCES: [ContextSource; 7] = [
    ContextSource::Notion,
    ContextSource::GoogleDrive,
    ContextSource::Figma,
    ContextSource::Slack,
    ContextSource::Github,
    ContextSource::Linear,
    ContextSource::Link,
];

/// Normalized context document produced by every adapter (MCP-backed or link-only).
/// Only metadata (source, url, title, doc_kind, via, fetched_at) is synced to the room;
/// `text` stays strictly local on the owner's machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedContext {
    pub source: ContextSource,
    pub url: String,
    pub title: String,
    pub doc_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
    pub via: ContextVia,
}

/// Pre-registered OAuth client IDs (public, non-secret).
/// Client secrets must never be shipped in the native binary; configure them as Cloudflare Worker
/// secrets (`OAUTH_GITHUB_CLIENT_SECRET`, `OAUTH_GOOGLE_DRIVE_CLIENT_SECRET`, `OAUTH_SLACK_CLIENT_SECRET`).
/// Populate each `Some("...")` once registered (or set the matching `COLLABCORE_MCP_*_CLIENT_ID` env var).
const GITHUB_OAUTH_CLIENT_ID: Option<&str> = None;
const GOOGLE_DRIVE_OAUTH_CLIENT_ID: Option<&str> = None;
const SLACK_OAUTH_CLIENT_ID: Option<&str> = None;

/// Fixed localhost callback port registered on the Slack app (`http://localhost:43821/callback`, PKCE enabled).
const SLACK_OAUTH_CALLBACK_PORT: u16 = 43821;

fn resolve_client_id(baked: Option<&str>, env_key: &str) -> Option<String> {
    std::env::var(env_key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| baked.map(str::trim).filter(|s| !s.is_empty()).map(String::from))
}

fn slack_callback_port() -> u16 {
    std::env::var("COLLABCORE_MCP_SLACK_CALLBACK_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(SLACK_OAUTH_CALLBACK_PORT)
}

/// Whether a source connects directly via remote MCP or routes through the card's T3 Code agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpSupport {
    Supported {
        endpoint: String,
        scopes: Vec<String>,
        oauth: crate::mcp::OAuthOptions,
    },
    /// Fetched through the card's agent in T3 Code using whatever connectors/MCPs the agent has enabled.
    AgentMcp,
}

#[derive(Debug, Clone)]
pub enum AdapterError {
    NeedsAuth,
    Unsupported(String),
    Failed(String),
}

impl From<McpError> for AdapterError {
    fn from(err: McpError) -> Self {
        match err {
            McpError::NeedsAuth => Self::NeedsAuth,
            McpError::NoDynamicRegistration | McpError::RegistrationRejected(_, _) => Self::Unsupported(err.to_string()),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsAuth => write!(f, "Sign in again to continue"),
            Self::Unsupported(m) | Self::Failed(m) => write!(f, "{m}"),
        }
    }
}

/// Single adapter interface used by the rest of CollabCore.
pub trait ContextAdapter: Send + Sync {
    #[allow(dead_code)]
    fn source(&self) -> ContextSource;
    fn key(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn mcp_support(&self) -> McpSupport;

    /// Always-available fallback: normalizes a pasted https:// URL using this source's URL rules.
    fn normalize_link(&self, url: &str, title: Option<&str>) -> NormalizedContext {
        let derived = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .unwrap_or_else(|| default_title_for_url(url));
        NormalizedContext {
            source: ContextSource::from_url(url),
            url: url.to_string(),
            title: cap_title(&derived),
            doc_kind: self.infer_doc_kind(url),
            text: None,
            fetched_at: None,
            via: ContextVia::Link,
        }
    }

    fn infer_doc_kind(&self, _url: &str) -> String {
        "link".into()
    }

    /// Fetches full normalized markdown content for an item ID or URL via remote MCP.
    fn fetch(&self, _mcp: &mut McpSession, _id_or_url: &str, _fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        Err(AdapterError::Unsupported(format!("{} is link-only right now", self.display_name())))
    }

    /// Checks whether a T3 agent's configured MCP server already covers this source.
    fn matches_t3_server(&self, _server_name: &str, _server_url: Option<&str>) -> bool {
        false
    }
}

/// Returns the single adapter implementation for a source.
pub fn adapter_for(source: ContextSource) -> Box<dyn ContextAdapter> {
    match source {
        ContextSource::Notion => Box::new(NotionAdapter),
        ContextSource::GoogleDrive => Box::new(GoogleDriveAdapter),
        ContextSource::Figma => Box::new(FigmaAdapter),
        ContextSource::Slack => Box::new(SlackAdapter),
        ContextSource::Github => Box::new(GitHubAdapter),
        ContextSource::Linear => Box::new(LinearAdapter),
        ContextSource::Link => Box::new(LinkAdapter),
    }
}

pub fn cap_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push_str("\n\n[Truncated]");
    out
}

pub fn cap_title(title: &str) -> String {
    let clean = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = if clean.is_empty() { "Untitled".to_string() } else { clean };
    clean.chars().take(MAX_TITLE).collect()
}

pub fn sanitize_doc_kind(raw: &str, default: &str) -> String {
    let k: String = raw
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let k = k.trim_matches('-').to_string();
    if k.is_empty() || !k.as_bytes()[0].is_ascii_alphabetic() {
        default.to_string()
    } else {
        k.chars().take(32).collect()
    }
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Concise single-line plain preview of locally cached context text for display on a card.
pub fn text_preview(text: &str) -> Option<String> {
    let mut heading: Option<String> = None;
    let mut parts: Vec<String> = Vec::new();
    let mut in_fence = false;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.chars().all(|c| matches!(c, '-' | '_' | '*' | '=' | '|' | ' ')) {
            continue;
        }
        let is_h1 = trimmed.starts_with("# ") && !trimmed.starts_with("##");
        let cleaned: String = trimmed
            .trim_start_matches('#')
            .trim_start_matches(['-', '*', '>', ' '])
            .chars()
            .filter(|c| !matches!(c, '*' | '`' | '_'))
            .collect();
        let line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        if is_h1 && heading.is_none() && parts.is_empty() {
            heading = Some(line);
            continue;
        }
        parts.push(line);
        if parts.iter().map(|p| p.len()).sum::<usize>() >= 220 {
            break;
        }
    }
    if parts.is_empty() {
        if let Some(h) = heading {
            parts.push(h);
        } else {
            return None;
        }
    }
    let joined = parts.join(" · ");
    let count = joined.chars().count();
    if count <= 180 {
        Some(joined)
    } else {
        let mut s: String = joined.chars().take(179).collect();
        s.push('…');
        Some(s)
    }
}

fn env_url(var: &str) -> Option<String> {
    std::env::var(var).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn url_path(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let path_q = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
    path_q.split(['?', '#']).next().unwrap_or("")
}

fn url_query_param(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1.split('#').next().unwrap_or("");
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(urldecode(v));
            }
        }
    }
    None
}

fn str_field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s);
        }
    }
    None
}

fn value_to_markdown(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(s) = str_field(v, &["text", "markdown", "content", "fileContent", "body"]) {
        return s.to_string();
    }
    serde_json::to_string_pretty(v).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 1. Notion — Official remote MCP (https://mcp.notion.com/mcp, OAuth + DCR)
// ---------------------------------------------------------------------------
pub struct NotionAdapter;

impl ContextAdapter for NotionAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Notion
    }
    fn key(&self) -> &'static str {
        "notion"
    }
    fn display_name(&self) -> &'static str {
        "Notion"
    }
    fn mcp_support(&self) -> McpSupport {
        let endpoint = env_url("COLLABCORE_MCP_NOTION_URL").unwrap_or_else(|| "https://mcp.notion.com/mcp".into());
        // Notion official docs: omit scope in OAuth request (default workspace access).
        McpSupport::Supported {
            endpoint,
            scopes: vec![],
            oauth: crate::mcp::OAuthOptions::default(),
        }
    }

    fn infer_doc_kind(&self, url: &str) -> String {
        if url_query_param(url, "v").is_some() {
            "database".into()
        } else {
            "page".into()
        }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        let tool = if mcp.has_tool("fetch") && !mcp.has_tool("notion-fetch") { "fetch" } else { "notion-fetch" };
        let val = mcp.call_tool(tool, json!({ "id": id_or_url }))?;
        let url = str_field(&val, &["url", "uri"])
            .filter(|u| u.starts_with("https://"))
            .map(String::from)
            .unwrap_or_else(|| {
                if id_or_url.starts_with("https://") {
                    id_or_url.to_string()
                } else {
                    format!("https://www.notion.so/{}", id_or_url.replace('-', ""))
                }
            });
        let title = str_field(&val, &["title", "name"])
            .or(fallback_title.filter(|t| !t.trim().is_empty()))
            .map(cap_title)
            .unwrap_or_else(|| default_title_for_url(&url));
        let doc_kind = str_field(&val, &["type", "docKind", "kind"])
            .map(|k| sanitize_doc_kind(k, "page"))
            .unwrap_or_else(|| self.infer_doc_kind(&url));
        let body = value_to_markdown(&val);
        Ok(NormalizedContext {
            source: ContextSource::from_url(&url),
            url,
            title,
            doc_kind,
            text: Some(cap_text(&body, MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("notion") || server_url.is_some_and(|u| u.to_lowercase().contains("notion"))
    }
}

// ---------------------------------------------------------------------------
// 2. Google Drive — Official remote MCP exists at drivemcp.googleapis.com,
//    but Google does not support RFC 7591 DCR (requires pre-registered GCP app).
// ---------------------------------------------------------------------------
pub struct GoogleDriveAdapter;

impl GoogleDriveAdapter {
    pub(crate) fn extract_file_id(id_or_url: &str) -> String {
        if !id_or_url.starts_with("http") {
            return id_or_url.to_string();
        }
        let segs: Vec<&str> = url_path(id_or_url).split('/').filter(|s| !s.is_empty()).collect();
        for w in segs.windows(2) {
            if w[0] == "d" || w[0] == "folders" {
                return w[1].to_string();
            }
        }
        url_query_param(id_or_url, "id").unwrap_or_else(|| id_or_url.to_string())
    }
}

impl ContextAdapter for GoogleDriveAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::GoogleDrive
    }
    fn key(&self) -> &'static str {
        "google-drive"
    }
    fn display_name(&self) -> &'static str {
        "Google Drive"
    }
    fn mcp_support(&self) -> McpSupport {
        let client_id = resolve_client_id(GOOGLE_DRIVE_OAUTH_CLIENT_ID, "COLLABCORE_MCP_GOOGLE_DRIVE_CLIENT_ID");
        let custom_url = env_url("COLLABCORE_MCP_GOOGLE_DRIVE_URL");
        if client_id.is_some() || custom_url.is_some() {
            let endpoint = custom_url.unwrap_or_else(|| "https://drivemcp.googleapis.com/mcp/v1".into());
            let oauth = if client_id.is_some() {
                crate::mcp::OAuthOptions {
                    client_id,
                    redirect: crate::mcp::OAuthRedirect::LoopbackAnyPort,
                    send_resource: false,
                    token_proxy_source: Some("google-drive"),
                    extra_auth_params: vec![("access_type", "offline")],
                }
            } else {
                crate::mcp::OAuthOptions::default()
            };
            McpSupport::Supported {
                endpoint,
                scopes: vec!["https://www.googleapis.com/auth/drive.readonly".into()],
                oauth,
            }
        } else {
            McpSupport::AgentMcp
        }
    }

    fn infer_doc_kind(&self, url: &str) -> String {
        let path = url_path(url);
        if path.starts_with("document/") {
            "doc".into()
        } else if path.starts_with("spreadsheets/") {
            "sheet".into()
        } else if path.starts_with("presentation/") {
            "slides".into()
        } else if path.contains("folders/") {
            "folder".into()
        } else {
            "file".into()
        }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        let file_id = Self::extract_file_id(id_or_url);
        let val = mcp
            .call_tool("read_file_content", json!({ "fileId": file_id }))
            .or_else(|_| mcp.call_tool("get_file_metadata", json!({ "fileId": file_id })))?;
        let url = str_field(&val, &["viewUrl", "url"])
            .filter(|u| u.starts_with("https://"))
            .map(String::from)
            .unwrap_or_else(|| {
                if id_or_url.starts_with("https://") {
                    id_or_url.to_string()
                } else {
                    format!("https://drive.google.com/file/d/{file_id}/view")
                }
            });
        let title = str_field(&val, &["title", "name"])
            .or(fallback_title.filter(|t| !t.trim().is_empty()))
            .map(cap_title)
            .unwrap_or_else(|| default_title_for_url(&url));
        let doc_kind = self.infer_doc_kind(&url);
        let body = value_to_markdown(&val);
        Ok(NormalizedContext {
            source: ContextSource::from_url(&url),
            url,
            title,
            doc_kind,
            text: Some(cap_text(&body, MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("drive")
            || n.contains("google-docs")
            || server_url.is_some_and(|u| u.to_lowercase().contains("drivemcp.googleapis.com") || u.to_lowercase().contains("docsmcp.googleapis.com"))
    }
}

// ---------------------------------------------------------------------------
// 3. Figma — Official remote MCP (https://mcp.figma.com/mcp) restricts DCR
//    to Figma MCP Catalog partners (HTTP 403) and is link-only (no search tool).
// ---------------------------------------------------------------------------
pub struct FigmaAdapter;

impl FigmaAdapter {
    fn parse_figma_url(url: &str) -> (Option<String>, Option<String>, bool) {
        let segs: Vec<&str> = url_path(url).split('/').filter(|s| !s.is_empty()).collect();
        let is_board = segs.first().copied() == Some("board");
        let file_key = if segs.len() >= 4 && segs[2] == "branch" {
            Some(segs[3].to_string())
        } else if segs.len() >= 2 && matches!(segs[0], "design" | "file" | "board" | "slides" | "make") {
            Some(segs[1].to_string())
        } else {
            None
        };
        let node_id = url_query_param(url, "node-id").map(|n| n.replace('-', ":"));
        (file_key, node_id, is_board)
    }
}

impl ContextAdapter for FigmaAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Figma
    }
    fn key(&self) -> &'static str {
        "figma"
    }
    fn display_name(&self) -> &'static str {
        "Figma"
    }
    fn mcp_support(&self) -> McpSupport {
        if let Some(endpoint) = env_url("COLLABCORE_MCP_FIGMA_URL") {
            McpSupport::Supported {
                endpoint,
                scopes: vec!["mcp:connect".into()],
                oauth: crate::mcp::OAuthOptions::default(),
            }
        } else {
            McpSupport::AgentMcp
        }
    }

    fn infer_doc_kind(&self, url: &str) -> String {
        let seg = url_path(url).split('/').next().unwrap_or("");
        match seg {
            "board" => "board".into(),
            "slides" => "slides".into(),
            _ => "design".into(),
        }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        let (file_key, node_id, is_board) = Self::parse_figma_url(id_or_url);
        let file_key = file_key.unwrap_or_else(|| id_or_url.to_string());
        let mut args = json!({ "fileKey": file_key });
        if let Some(nid) = &node_id {
            args["nodeId"] = json!(nid);
        }
        let tool = if is_board && mcp.has_tool("get_figjam") {
            "get_figjam"
        } else if node_id.is_some() && mcp.has_tool("get_design_context") {
            "get_design_context"
        } else if mcp.has_tool("get_metadata") {
            "get_metadata"
        } else {
            "get_design_context"
        };
        let val = mcp.call_tool(tool, args)?;
        let url = if id_or_url.starts_with("https://") {
            id_or_url.to_string()
        } else {
            format!("https://www.figma.com/design/{file_key}")
        };
        let title = str_field(&val, &["title", "name"])
            .or(fallback_title.filter(|t| !t.trim().is_empty()))
            .map(cap_title)
            .unwrap_or_else(|| default_title_for_url(&url));
        let body = value_to_markdown(&val);
        let doc_kind = self.infer_doc_kind(&url);
        let source = ContextSource::from_url(&url);
        Ok(NormalizedContext {
            source,
            url,
            title,
            doc_kind,
            text: Some(cap_text(&body, MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("figma") || server_url.is_some_and(|u| u.to_lowercase().contains("figma"))
    }
}

// ---------------------------------------------------------------------------
// Linear — Official remote MCP (https://mcp.linear.app/mcp), OAuth with dynamic client registration.
//    The decision ledger reads its issues (`list_issues`) to find tickets that disagree with the design.
// ---------------------------------------------------------------------------
pub struct LinearAdapter;

impl ContextAdapter for LinearAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Linear
    }
    fn key(&self) -> &'static str {
        "linear"
    }
    fn display_name(&self) -> &'static str {
        "Linear"
    }
    fn mcp_support(&self) -> McpSupport {
        McpSupport::Supported {
            endpoint: env_url("COLLABCORE_MCP_LINEAR_URL").unwrap_or_else(|| "https://mcp.linear.app/mcp".into()),
            scopes: vec![],
            oauth: crate::mcp::OAuthOptions::default(),
        }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        // "https://linear.app/<workspace>/issue/ENG-123/<slug>" -> "ENG-123".
        let segs: Vec<&str> = url_path(id_or_url).split('/').filter(|s| !s.is_empty()).collect();
        let id = segs.iter().position(|s| *s == "issue").and_then(|i| segs.get(i + 1)).map(|s| s.to_string()).unwrap_or_else(|| id_or_url.to_string());
        let val = mcp.call_tool("get_issue", json!({ "id": id }))?;
        let url = if id_or_url.starts_with("https://") { id_or_url.to_string() } else { format!("https://linear.app/issue/{id}") };
        let title = str_field(&val, &["title", "name"]).or(fallback_title.filter(|t| !t.trim().is_empty())).map(cap_title).unwrap_or_else(|| default_title_for_url(&url));
        Ok(NormalizedContext {
            source: ContextSource::Linear,
            url,
            title,
            doc_kind: "issue".into(),
            text: Some(cap_text(&value_to_markdown(&val), MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("linear") || server_url.is_some_and(|u| u.to_lowercase().contains("linear.app"))
    }
}

// ---------------------------------------------------------------------------
// 4. Slack — Official remote MCP (https://mcp.slack.com/mcp) does not support
//    DCR and prohibits unlisted apps (requires approved Marketplace app).
// ---------------------------------------------------------------------------
pub struct SlackAdapter;

impl SlackAdapter {
    fn parse_slack_url(url: &str) -> (Option<String>, Option<String>) {
        let segs: Vec<&str> = url_path(url).split('/').filter(|s| !s.is_empty()).collect();
        let channel = segs.windows(2).find(|w| w[0] == "archives").map(|w| w[1].to_string());
        let thread_ts = url_query_param(url, "thread_ts").or_else(|| {
            segs.iter()
                .find(|s| s.starts_with('p') && s.len() > 7 && s[1..].chars().all(|c| c.is_ascii_digit()))
                .map(|p| {
                    let digits = &p[1..];
                    let split = digits.len() - 6;
                    format!("{}.{}", &digits[..split], &digits[split..])
                })
        });
        (channel, thread_ts)
    }
}

impl ContextAdapter for SlackAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Slack
    }
    fn key(&self) -> &'static str {
        "slack"
    }
    fn display_name(&self) -> &'static str {
        "Slack"
    }
    fn mcp_support(&self) -> McpSupport {
        let client_id = resolve_client_id(SLACK_OAUTH_CLIENT_ID, "COLLABCORE_MCP_SLACK_CLIENT_ID");
        let custom_url = env_url("COLLABCORE_MCP_SLACK_URL");
        if client_id.is_some() || custom_url.is_some() {
            let endpoint = custom_url.unwrap_or_else(|| "https://mcp.slack.com/mcp".into());
            let oauth = if client_id.is_some() {
                crate::mcp::OAuthOptions {
                    client_id,
                    redirect: crate::mcp::OAuthRedirect::FixedLoopback {
                        host: "localhost",
                        port: slack_callback_port(),
                    },
                    send_resource: false,
                    token_proxy_source: Some("slack"),
                    extra_auth_params: vec![],
                }
            } else {
                crate::mcp::OAuthOptions::default()
            };
            McpSupport::Supported {
                endpoint,
                scopes: vec![
                    "search:read.public".into(),
                    "search:read.private".into(),
                    "search:read.mpim".into(),
                    "search:read.im".into(),
                    "channels:history".into(),
                    "channels:read".into(),
                    "groups:history".into(),
                    "groups:read".into(),
                    "im:history".into(),
                    "im:read".into(),
                    "mpim:history".into(),
                    "mpim:read".into(),
                    "users:read".into(),
                ],
                oauth,
            }
        } else {
            McpSupport::AgentMcp
        }
    }

    fn infer_doc_kind(&self, url: &str) -> String {
        let (_, ts) = Self::parse_slack_url(url);
        if ts.is_some() { "thread".into() } else { "channel".into() }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        let (channel, ts) = Self::parse_slack_url(id_or_url);
        let ch = channel.unwrap_or_else(|| id_or_url.to_string());
        let val = if let Some(thread_ts) = ts {
            mcp.call_tool("slack_read_thread", json!({ "channel_id": ch, "message_ts": thread_ts }))?
        } else {
            mcp.call_tool("slack_read_channel", json!({ "channel_id": ch, "limit": 30 }))?
        };
        let url = str_field(&val, &["permalink", "url"])
            .filter(|u| u.starts_with("https://"))
            .map(String::from)
            .unwrap_or_else(|| {
                if id_or_url.starts_with("https://") {
                    id_or_url.to_string()
                } else {
                    format!("https://slack.com/app_redirect?channel={ch}")
                }
            });
        let title = str_field(&val, &["title", "name"])
            .or(fallback_title.filter(|t| !t.trim().is_empty()))
            .map(cap_title)
            .unwrap_or_else(|| default_title_for_url(&url));
        let body = value_to_markdown(&val);
        let doc_kind = self.infer_doc_kind(&url);
        let source = ContextSource::from_url(&url);
        Ok(NormalizedContext {
            source,
            url,
            title,
            doc_kind,
            text: Some(cap_text(&body, MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("slack") || server_url.is_some_and(|u| u.to_lowercase().contains("slack"))
    }
}

// ---------------------------------------------------------------------------
// 5. GitHub — Official remote MCP (https://api.githubcopilot.com/mcp/) does
//    not support DCR (requires a pre-registered GitHub App or PAT).
// ---------------------------------------------------------------------------
pub struct GitHubAdapter;

impl GitHubAdapter {
    fn parse_github_url(url: &str) -> Option<(&str, &str, Vec<&str>)> {
        let segs: Vec<&str> = url_path(url).split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() < 2 {
            return None;
        }
        Some((segs[0], segs[1], segs[2..].to_vec()))
    }
}

impl ContextAdapter for GitHubAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Github
    }
    fn key(&self) -> &'static str {
        "github"
    }
    fn display_name(&self) -> &'static str {
        "GitHub"
    }
    fn mcp_support(&self) -> McpSupport {
        let client_id = resolve_client_id(GITHUB_OAUTH_CLIENT_ID, "COLLABCORE_MCP_GITHUB_CLIENT_ID");
        let custom_url = env_url("COLLABCORE_MCP_GITHUB_URL");
        if client_id.is_some() || custom_url.is_some() {
            let endpoint = custom_url.unwrap_or_else(|| "https://api.githubcopilot.com/mcp/readonly".into());
            let (scopes, oauth) = if client_id.is_some() {
                (
                    vec!["offline_access".into()],
                    crate::mcp::OAuthOptions {
                        client_id,
                        redirect: crate::mcp::OAuthRedirect::LoopbackAnyPort,
                        send_resource: false,
                        token_proxy_source: Some("github"),
                        extra_auth_params: vec![],
                    },
                )
            } else {
                (vec![], crate::mcp::OAuthOptions::default())
            };
            McpSupport::Supported {
                endpoint,
                scopes,
                oauth,
            }
        } else {
            McpSupport::AgentMcp
        }
    }

    fn infer_doc_kind(&self, url: &str) -> String {
        let Some((_, _, rest)) = Self::parse_github_url(url) else {
            return "link".into();
        };
        match rest.first().copied() {
            Some("issues") => "issue".into(),
            Some("pull") => "pr".into(),
            Some("blob") | Some("tree") => "file".into(),
            _ => "repo".into(),
        }
    }

    fn fetch(&self, mcp: &mut McpSession, id_or_url: &str, fallback_title: Option<&str>) -> Result<NormalizedContext, AdapterError> {
        let Some((owner, repo, rest)) = Self::parse_github_url(id_or_url) else {
            return Err(AdapterError::Failed("Not a recognized GitHub URL".into()));
        };
        let (val, doc_kind) = match rest.as_slice() {
            ["issues", num, ..] => {
                let n: u64 = num.parse().map_err(|_| AdapterError::Failed("Invalid issue number".into()))?;
                (mcp.call_tool("issue_read", json!({ "method": "get", "owner": owner, "repo": repo, "issue_number": n }))?, "issue")
            }
            ["pull", num, ..] => {
                let n: u64 = num.parse().map_err(|_| AdapterError::Failed("Invalid PR number".into()))?;
                (mcp.call_tool("pull_request_read", json!({ "method": "get", "owner": owner, "repo": repo, "pullNumber": n }))?, "pr")
            }
            ["blob" | "tree", git_ref, path @ ..] if !path.is_empty() => {
                let p = path.join("/");
                let is_sha = git_ref.len() == 40 && git_ref.chars().all(|c| c.is_ascii_hexdigit());
                let args = if is_sha {
                    json!({ "owner": owner, "repo": repo, "path": p, "sha": git_ref })
                } else {
                    json!({ "owner": owner, "repo": repo, "path": p, "ref": git_ref })
                };
                (mcp.call_tool("get_file_contents", args)?, "file")
            }
            _ => (mcp.call_tool("get_file_contents", json!({ "owner": owner, "repo": repo, "path": "README.md" }))?, "repo"),
        };
        let title = str_field(&val, &["title", "name"])
            .or(fallback_title.filter(|t| !t.trim().is_empty()))
            .map(cap_title)
            .unwrap_or_else(|| default_title_for_url(id_or_url));
        let body = value_to_markdown(&val);
        Ok(NormalizedContext {
            source: ContextSource::from_url(id_or_url),
            url: id_or_url.to_string(),
            title,
            doc_kind: doc_kind.into(),
            text: Some(cap_text(&body, MAX_STORED_TEXT_CHARS)),
            fetched_at: Some(now_iso()),
            via: ContextVia::Mcp,
        })
    }

    fn matches_t3_server(&self, server_name: &str, server_url: Option<&str>) -> bool {
        let n = server_name.to_lowercase();
        n.contains("github") || server_url.is_some_and(|u| u.to_lowercase().contains("github"))
    }
}

// ---------------------------------------------------------------------------
// 6. Generic Link — Always link-only fallback adapter.
// ---------------------------------------------------------------------------
pub struct LinkAdapter;

impl ContextAdapter for LinkAdapter {
    fn source(&self) -> ContextSource {
        ContextSource::Link
    }
    fn key(&self) -> &'static str {
        "link"
    }
    fn display_name(&self) -> &'static str {
        "Link"
    }
    fn mcp_support(&self) -> McpSupport {
        McpSupport::AgentMcp
    }
}
