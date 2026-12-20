// Paste a link on the map: CollabCore tells what it is, reads it the cheapest way that works, and files it
// under its source. Step 1 is an MCP read (the app's own connection, or the user's agent and its connector;
// a plain public page is one HTTP GET with no model). Step 2 is a sign-in, for sources CollabCore can sign in
// to itself. Step 3 reads the one page from the user's signed-in Chrome, after they say yes, or keeps the link.
use crate::app::{AgentFetchPlan, BoardView, CollabCore};
use crate::board::{ContextScope, ContextSource, ContextVia, default_title_for_url, is_https_url};
use crate::context_adapter::{AdapterError, MAX_STORED_TEXT_CHARS, McpSupport, NormalizedContext, adapter_for, cap_text};
use crate::mcp::McpSession;
use crate::store;
use crate::t3;
use crate::ui::{Kind, LINE, MUTED, PANEL, TEXT, WARN, button, c, link, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

actions!(collabcore, [PasteLink]);

/// Where a pasted link stands. Each step is one status line under the paste bar.
#[derive(Clone, Debug, PartialEq)]
pub enum PasteStep {
    /// Step 1 (or a retry after sign-in, or Chrome) is running; the text says how.
    Reading(String),
    /// Step 2: the source isn't connected and CollabCore can sign in to it.
    SignIn,
    /// The sign-in sheet is open.
    SigningIn,
    /// Step 3: nothing could read it.
    Chrome,
    /// Step 3, after "Read it from Chrome": the consent question.
    Consent,
    /// Chrome couldn't read it; the text says why and how to fix it.
    ChromeFailed(String),
    /// Filed (or refused); the text says where and how.
    Done(String),
}

impl PasteStep {
    fn key(&self) -> &'static str {
        match self {
            Self::Reading(_) => "reading",
            Self::SignIn => "sign-in",
            Self::SigningIn => "signing-in",
            Self::Chrome => "chrome",
            Self::Consent => "consent",
            Self::ChromeFailed(_) => "chrome-failed",
            Self::Done(_) => "done",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PasteFlow {
    pub url: String,
    pub source: ContextSource,
    pub scope: ContextScope,
    pub step: PasteStep,
    /// Why the last step didn't read it, shown before the next step's question.
    pub why: Option<String>,
}

#[derive(Default)]
pub struct PasteUi {
    pub flow: Option<PasteFlow>,
    /// Bumped on every paste so a late reply from an older paste is dropped.
    pub seq: u64,
    pub clear_input: bool,
    /// In automation (COLLABCORE_NO_CLIPBOARD), the clipboard Cmd+V reads instead of the real one.
    pub test_clipboard: Option<String>,
}

/// The drawer group a source files under.
pub fn group_of(source: ContextSource) -> &'static str {
    match source {
        ContextSource::Link => "Links",
        s => s.label(),
    }
}

impl CollabCore {
    /// The paste bar's Enter and "Add".
    pub fn submit_paste(&mut self, cx: &mut Context<Self>) {
        let url = self.inputs.paste_url.read(cx).value().trim().to_string();
        self.start_paste(url, cx);
    }

    /// Cmd+V on the map with a link on the clipboard.
    pub fn paste_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.board.is_none() || !matches!(self.view, BoardView::Map) {
            return;
        }
        let text = if std::env::var_os("COLLABCORE_NO_CLIPBOARD").is_some() {
            self.paste.test_clipboard.clone()
        } else {
            cx.read_from_clipboard().and_then(|c| c.text())
        };
        if let Some(url) = text.map(|t| t.trim().to_string()).filter(|t| is_https_url(t)) {
            self.start_paste(url, cx);
        }
    }

    pub fn start_paste(&mut self, url: String, cx: &mut Context<Self>) {
        if !is_https_url(&url) {
            return self.toast("Paste an https:// link", cx);
        }
        // A selected thread gets the link; otherwise the board does.
        let scope = match self.selected.clone().filter(|id| self.card(id).is_some()) {
            Some(card_id) => ContextScope::Thread { card_id },
            None => ContextScope::Board,
        };
        if let Err(e) = self.validate_link_scope(&url, &scope) {
            return self.toast(e, cx);
        }
        let source = ContextSource::from_url(&url);
        self.paste.seq += 1;
        self.paste.clear_input = true;
        self.paste.flow = Some(PasteFlow { url, source, scope, step: PasteStep::Reading(String::new()), why: None });
        self.paste_read(cx);
    }

    fn set_paste_step(&mut self, step: PasteStep, why: Option<String>, cx: &mut Context<Self>) {
        if let Some(f) = self.paste.flow.as_mut() {
            f.step = step;
            if why.is_some() {
                f.why = why;
            }
        }
        cx.notify();
    }

    /// Step 1: read it with no sign-in and no Chrome.
    pub fn paste_read(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.paste.flow.clone() else { return };
        let seq = self.paste.seq;
        let adapter = adapter_for(flow.source);
        let display = adapter.display_name().to_string();
        let url = flow.url.clone();

        // A plain link: one GET with no cookies. No model, no tokens.
        if flow.source == ContextSource::Link {
            self.set_paste_step(PasteStep::Reading("Reading the page…".into()), None, cx);
            let task = cx.background_executor().spawn(async move { read_public_page(&url) });
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |s, cx| {
                    if s.paste.seq != seq {
                        return;
                    }
                    match res {
                        Ok((title, text)) => {
                            let doc = NormalizedContext { source: ContextSource::Link, url: flow.url.clone(), title, doc_kind: "page".into(), text: Some(text), fetched_at: Some(t3::now_iso()), via: ContextVia::Web };
                            s.paste_file(doc, "read without a model".into(), cx);
                        }
                        Err(why) => s.set_paste_step(PasteStep::Chrome, Some(why), cx),
                    }
                });
            })
            .detach();
            return;
        }

        // The app's own connection to the source.
        if self.is_source_connected(flow.source)
            && let McpSupport::Supported { endpoint, .. } = adapter.mcp_support()
            && let Some(auth) = self.context_auth.get(adapter.key()).cloned()
        {
            self.set_paste_step(PasteStep::Reading(format!("Reading with {display}…")), None, cx);
            let key = adapter.key().to_string();
            let task = cx.background_executor().spawn(async move {
                let mut session = McpSession::new(endpoint, auth);
                let res = adapter_for(ContextSource::from_url(&url)).fetch(&mut session, &url, None);
                (res, session.auth_updated.then_some(session.auth))
            });
            cx.spawn(async move |this, cx| {
                let (res, updated) = task.await;
                let _ = this.update(cx, |s, cx| {
                    if let Some(auth) = updated {
                        s.context_auth.insert(key.clone(), auth);
                        let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                    }
                    if s.paste.seq != seq {
                        return;
                    }
                    match res {
                        Ok(doc) => s.paste_file(doc, format!("read with {display}"), cx),
                        Err(AdapterError::NeedsAuth) => s.set_paste_step(PasteStep::SignIn, Some(format!("{display} asked to sign in again.")), cx),
                        Err(e) => s.set_paste_step(PasteStep::Chrome, Some(format!("{display} couldn't read it ({e}).")), cx),
                    }
                });
            })
            .detach();
            return;
        }

        // The user's agent and its connector for the source.
        if let Some(plan) = self.resolve_agent_fetch_plan(&flow.scope, true) {
            let agent = match &plan {
                AgentFetchPlan::CardThread { .. } => "your thread's agent".to_string(),
                AgentFetchPlan::ChosenModel(t) => t.display_name.clone(),
            };
            self.set_paste_step(PasteStep::Reading(format!("Asking {agent} to read it with its {display} connector…")), None, cx);
            let t3c = self.t3.clone();
            let models = self.models.clone();
            let key = format!("collabcore:paste:{}", uuid::Uuid::new_v4());
            let task = cx.background_executor().spawn(async move {
                let target = match plan {
                    AgentFetchPlan::CardThread { thread_id } => t3::thread_agent_target(&t3c, &thread_id)?,
                    AgentFetchPlan::ChosenModel(t) => t,
                };
                t3::fetch_context_via_agent(&t3c, &t3::ladder(&models, &target), &url, None, &key, &AtomicBool::new(false))
            });
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |s, cx| {
                    if s.paste.seq != seq {
                        return;
                    }
                    let why = match res {
                        Ok(t3::AgentFetchOutcome::Fetched { doc, agent_name, read_by, .. }) => {
                            let who = if read_by.is_empty() { agent_name } else { read_by };
                            return s.paste_file(doc, format!("read with {who}"), cx);
                        }
                        Ok(t3::AgentFetchOutcome::NoConnector { connector_name, agent_name }) => format!("{agent_name} has no {connector_name} connector turned on."),
                        Ok(t3::AgentFetchOutcome::AuthRequired { connector_name, agent_name }) => format!("{connector_name} in {agent_name} needs a sign-in."),
                        Ok(t3::AgentFetchOutcome::ApprovalNeeded { agent_name }) => format!("{agent_name} waited for an approval in T3 Code."),
                        Ok(t3::AgentFetchOutcome::Failed { agent_name, reason }) => format!("{agent_name} couldn't read it ({reason})."),
                        Ok(t3::AgentFetchOutcome::Cancelled) => return,
                        Err(e) => format!("Your agent couldn't read it ({e})."),
                    };
                    s.paste_after_mcp(Some(why), cx);
                });
            })
            .detach();
            return;
        }
        self.paste_after_mcp(None, cx);
    }

    /// After step 1: a sign-in when CollabCore can sign in to the source, otherwise Chrome.
    fn paste_after_mcp(&mut self, why: Option<String>, cx: &mut Context<Self>) {
        let Some(flow) = self.paste.flow.as_ref() else { return };
        let can_sign_in = matches!(adapter_for(flow.source).mcp_support(), McpSupport::Supported { .. });
        let step = if can_sign_in && !self.is_source_connected(flow.source) { PasteStep::SignIn } else { PasteStep::Chrome };
        self.set_paste_step(step, why, cx);
    }

    pub fn paste_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.paste.flow.as_ref().map(|f| f.source) else { return };
        self.set_paste_step(PasteStep::SigningIn, None, cx);
        self.connect_context_source(source, crate::app::ContextMenuTarget::Board, window, cx);
    }

    /// True while a pasted link waits on this source's sign-in.
    pub fn paste_owns_connect(&self, source: ContextSource) -> bool {
        self.paste.flow.as_ref().is_some_and(|f| f.source == source && f.step == PasteStep::SigningIn)
    }

    pub fn paste_sign_in_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.set_paste_step(PasteStep::Chrome, Some(why), cx);
    }

    pub fn paste_sign_in_cancelled(&mut self, cx: &mut Context<Self>) {
        if self.paste.flow.as_ref().is_some_and(|f| f.step == PasteStep::SigningIn) {
            self.set_paste_step(PasteStep::SignIn, None, cx);
        }
    }

    pub fn paste_skip_sign_in(&mut self, cx: &mut Context<Self>) {
        self.set_paste_step(PasteStep::Chrome, None, cx);
    }

    /// "Read it from Chrome": ask first.
    pub fn paste_chrome(&mut self, cx: &mut Context<Self>) {
        self.set_paste_step(PasteStep::Consent, None, cx);
    }

    /// "Use Chrome": open the page in a background tab of the user's Chrome, copy its text, close the tab.
    pub fn paste_use_chrome(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.paste.flow.clone() else { return };
        let seq = self.paste.seq;
        self.set_paste_step(PasteStep::Reading("Reading it from Chrome…".into()), None, cx);
        let url = flow.url.clone();
        let task = cx.background_executor().spawn(async move { read_from_chrome(&url) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.paste.seq != seq {
                    return;
                }
                match res {
                    Ok((title, text)) => {
                        let adapter = adapter_for(flow.source);
                        let title = if title.trim().is_empty() { default_title_for_url(&flow.url) } else { crate::context_adapter::cap_title(title.trim()) };
                        let doc = NormalizedContext { source: flow.source, url: flow.url.clone(), title, doc_kind: adapter.infer_doc_kind(&flow.url), text: Some(text), fetched_at: Some(t3::now_iso()), via: ContextVia::Browser };
                        s.paste_file(doc, "read from Chrome".into(), cx);
                    }
                    Err(why) => s.set_paste_step(PasteStep::ChromeFailed(why), None, cx),
                }
            });
        })
        .detach();
    }

    /// "Keep as link": the URL alone, no text.
    pub fn paste_keep(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.paste.flow.clone() else { return };
        let doc = adapter_for(flow.source).normalize_link(&flow.url, None);
        self.paste_file(doc, "kept as a link".into(), cx);
    }

    pub fn paste_dismiss(&mut self, cx: &mut Context<Self>) {
        self.paste.seq += 1;
        self.paste.flow = None;
        cx.notify();
    }

    fn paste_file(&mut self, doc: NormalizedContext, how: String, cx: &mut Context<Self>) {
        let Some(flow) = self.paste.flow.clone() else { return };
        let line = match self.attach_normalized_context(doc, flow.scope.clone(), cx) {
            Ok(_) => format!("Filed under {} · {how}", group_of(flow.source)),
            Err(e) => e,
        };
        self.set_paste_step(PasteStep::Done(line), None, cx);
    }

    pub fn paste_state(&self) -> serde_json::Value {
        match &self.paste.flow {
            None => serde_json::Value::Null,
            Some(f) => serde_json::json!({
                "url": f.url,
                "source": group_of(f.source),
                "step": f.step.key(),
                "line": self.paste_line(f),
                "why": f.why,
            }),
        }
    }

    fn paste_line(&self, f: &PasteFlow) -> String {
        let display = adapter_for(f.source).display_name();
        match &f.step {
            PasteStep::Reading(t) => t.clone(),
            PasteStep::SignIn => format!("{display} isn't connected."),
            PasteStep::SigningIn => format!("Signing in to {display}…"),
            PasteStep::Chrome => "No connection could read this.".into(),
            PasteStep::Consent => "Can I use your Chrome to read this one page? I open it in a background tab, copy its text, and close it.".into(),
            PasteStep::ChromeFailed(why) => why.clone(),
            PasteStep::Done(t) => t.clone(),
        }
    }

    /// The paste bar at the bottom of the map, with the status line of the link in flight above it.
    pub fn render_paste_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if std::mem::take(&mut self.paste.clear_input) {
            self.inputs.paste_url.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let status = self.paste.flow.clone().map(|f| {
            let line = self.paste_line(&f);
            let warn = matches!(f.step, PasteStep::ChromeFailed(_));
            let why = f.why.clone().filter(|_| matches!(f.step, PasteStep::SignIn | PasteStep::Chrome));
            let actions: Vec<AnyElement> = match f.step {
                PasteStep::SignIn => vec![
                    button("paste-sign-in", "Sign in", Kind::Primary, false, cx.listener(|s, _, window, cx| s.paste_sign_in(window, cx))),
                    button("paste-skip-sign-in", "Can't sign in", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.paste_skip_sign_in(cx))),
                ],
                PasteStep::Chrome => vec![
                    button("paste-chrome", "Read it from Chrome", Kind::Primary, false, cx.listener(|s, _, _, cx| s.paste_chrome(cx))),
                    button("paste-keep", "Keep as link", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.paste_keep(cx))),
                ],
                PasteStep::Consent => vec![
                    button("paste-use-chrome", "Use Chrome", Kind::Primary, false, cx.listener(|s, _, _, cx| s.paste_use_chrome(cx))),
                    button("paste-keep", "Keep as link", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.paste_keep(cx))),
                ],
                PasteStep::ChromeFailed(_) => vec![
                    button("paste-use-chrome", "Try again", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.paste_use_chrome(cx))),
                    button("paste-keep", "Keep as link", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.paste_keep(cx))),
                ],
                PasteStep::Done(_) => vec![link("paste-dismiss", "Close", cx.listener(|s, _, _, cx| s.paste_dismiss(cx))).into_any_element()],
                PasteStep::Reading(_) | PasteStep::SigningIn => vec![],
            };
            div()
                .id("paste-status")
                .max_w(px(620.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(12.))
                .py(px(9.))
                .rounded(px(9.))
                .bg(c(PANEL))
                .border_1()
                .border_color(c(LINE))
                .shadow_lg()
                .child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(f.url.clone()))
                .when_some(why, |d, w| d.child(div().text_size(px(12.)).text_color(c(MUTED)).child(w)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().id("paste-line").flex_1().min_w_0().text_color(c(if warn { WARN } else { TEXT })).child(line).test_support())
                        .children(actions),
                )
                .test_support()
        });
        div()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .children(status)
            .child(
                div()
                    .id("tools")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(6.))
                    .rounded(px(10.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .shadow_lg()
                    .child(div().w(px(340.)).child(text_input("paste-url", &self.inputs.paste_url)))
                    .child(button("paste-add", "Add", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.submit_paste(cx))))
                    .child(button("new-thread", "New thread", Kind::Primary, false, cx.listener(|s, _, window, cx| {
                        let parent = s.selected.clone();
                        s.open_dialog(parent, window, cx)
                    }))),
            )
            .child(link("board-ctx-add", "Other ways to add", cx.listener(|s, _, _, cx| s.toggle_context_menu(crate::app::ContextMenuTarget::Board, false, cx))))
            .into_any_element()
    }
}

/// The address the plain GET goes to. In automation, COLLABCORE_TEST_FETCH_ORIGIN stands in for every https host
/// (the path is kept), so the e2e can serve "public" and "private" pages from a local server.
fn fetch_address(url: &str) -> String {
    #[cfg(feature = "automation")]
    if let Ok(origin) = std::env::var("COLLABCORE_TEST_FETCH_ORIGIN") {
        let rest = url.strip_prefix("https://").unwrap_or(url);
        let path = rest.find('/').map(|i| &rest[i..]).unwrap_or("/");
        return format!("{}{path}", origin.trim_end_matches('/'));
    }
    url.to_string()
}

/// Reads a public page with one GET and no cookies. Err says why it couldn't (sign-in, too little text, ...).
pub fn read_public_page(url: &str) -> Result<(String, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(crate::t3::system_tls()).timeout_global(Some(Duration::from_secs(15))).max_redirects(5).build().into();
    let res = agent.get(&fetch_address(url)).header("User-Agent", "CollabCore").header("Accept", "text/html, text/plain").call();
    let mut res = match res {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(401 | 403)) => return Err("The page needs a sign-in.".into()),
        Err(ureq::Error::StatusCode(code)) => return Err(format!("The page answered HTTP {code}.")),
        Err(e) => return Err(format!("Couldn't reach the page ({e}).")),
    };
    let landed = ureq::ResponseExt::get_uri(&res).path().to_ascii_lowercase();
    if ["login", "signin", "sign-in", "sign_in", "auth"].iter().any(|w| landed.contains(w)) {
        return Err("The page sent us to a sign-in.".into());
    }
    let kind = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !kind.is_empty() && !kind.contains("html") && !kind.contains("text/plain") {
        return Err("The link isn't a web page.".into());
    }
    let body = res.body_mut().with_config().limit(3_000_000).read_to_string().map_err(|e| format!("Couldn't read the page ({e})."))?;
    let (title, text) = if kind.contains("text/plain") { (None, body.trim().to_string()) } else { html_text(&body) };
    if text.chars().count() < 500 {
        return Err("The page showed too little text without a sign-in.".into());
    }
    let title = title.filter(|t| !t.is_empty()).map(|t| crate::context_adapter::cap_title(&t)).unwrap_or_else(|| default_title_for_url(url));
    Ok((title, cap_text(&text, MAX_STORED_TEXT_CHARS)))
}

/// The page title and readable text of an HTML document: scripts, styles and tags out, block ends as new lines.
fn html_text(html: &str) -> (Option<String>, String) {
    let lower = html.to_ascii_lowercase();
    let title = lower.find("<title").and_then(|a| {
        let start = a + lower[a..].find('>')? + 1;
        let end = start + lower[start..].find("</title")?;
        Some(decode(html[start..end].trim()))
    });
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    let bytes = lower.as_bytes();
    while i < html.len() {
        if bytes[i] == b'<' {
            let skip_to = ["script", "style", "noscript", "svg", "head", "template"].iter().find_map(|tag| {
                let open = format!("<{tag}");
                (lower[i..].starts_with(&open) && lower.as_bytes().get(i + open.len()).is_some_and(|b| !b.is_ascii_alphanumeric()))
                    .then(|| lower[i..].find(&format!("</{tag}")).map(|e| i + e))
                    .flatten()
            });
            let from = skip_to.unwrap_or(i);
            let Some(close) = lower[from..].find('>') else { break };
            let tag = lower.get(i..(from + close).min(i + 12)).unwrap_or("");
            if ["<br", "</p", "</div", "</li", "</h1", "</h2", "</h3", "</h4", "</tr", "</section", "</article", "<hr"].iter().any(|t| tag.starts_with(t)) {
                out.push('\n');
            } else {
                out.push(' ');
            }
            i = from + close + 1;
        } else {
            let next = lower[i..].find('<').map(|n| i + n).unwrap_or(html.len());
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    let text = decode(&out)
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (title, text)
}

fn decode(s: &str) -> String {
    s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&")
}

/// The AppleScript run by osascript. The URL is `item 1 of argv`, never part of the script text.
const CHROME_SCRIPT: [&str; 18] = [
    "on run argv",
    "set u to item 1 of argv",
    "tell application \"Google Chrome\"",
    "if (count of windows) is 0 then make new window",
    "set w to front window",
    "set keep to active tab index of w",
    "set t to make new tab at end of tabs of w with properties {URL:u}",
    "set active tab index of w to keep",
    "repeat 80 times",
    "if not (loading of t) then exit repeat",
    "delay 0.25",
    "end repeat",
    "set r to execute t javascript \"document.title + String.fromCharCode(10) + document.body.innerText\"",
    "close t",
    "return r",
    "end tell",
    "end run",
    "",
];

fn osascript() -> String {
    #[cfg(feature = "automation")]
    if let Ok(p) = std::env::var("COLLABCORE_OSASCRIPT") {
        return p;
    }
    "/usr/bin/osascript".into()
}

/// Reads one page from the user's signed-in Chrome: a background tab, its text, then the tab is closed.
pub fn read_from_chrome(url: &str) -> Result<(String, String), String> {
    let mut cmd = std::process::Command::new(osascript());
    for line in CHROME_SCRIPT.iter().filter(|l| !l.is_empty()) {
        cmd.arg("-e").arg(line);
    }
    cmd.arg(url);
    let out = cmd.output().map_err(|e| format!("Couldn't start AppleScript ({e})."))?;
    if !out.status.success() {
        return Err(chrome_error(&String::from_utf8_lossy(&out.stderr)));
    }
    let raw = String::from_utf8_lossy(&out.stdout).to_string();
    let (title, text) = raw.split_once('\n').unwrap_or(("", raw.as_str()));
    let text = text.trim();
    if text.is_empty() {
        return Err("Chrome showed no text on this page. Keep the link instead.".into());
    }
    Ok((title.trim().to_string(), cap_text(text, MAX_STORED_TEXT_CHARS)))
}

fn chrome_error(err: &str) -> String {
    if err.contains("-1743") {
        "macOS blocked CollabCore from using Chrome. Open System Settings › Privacy & Security › Automation, turn on Google Chrome under CollabCore, then click Try again.".into()
    } else if err.contains("JavaScript through AppleScript") || err.contains("JavaScript from Apple Events") {
        "In Chrome, choose View › Developer › Allow JavaScript from Apple Events, then click Try again.".into()
    } else if err.contains("-1728") || err.contains("-10814") || err.contains("-2700") && err.contains("Google Chrome") {
        "Google Chrome isn't installed. Keep the link instead.".into()
    } else {
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("unknown error").trim();
        format!("Chrome couldn't read the page ({}).", first.chars().take(160).collect::<String>())
    }
}
