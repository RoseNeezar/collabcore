// Paste a link: CollabCore tells what it is, reads it the first way that works, and files it. A connected MCP source is
// first, then the agent's own connector, then the person's Chrome, with no question in between. A Figma design goes to the
// screen map, everything else to the sources. When nothing can read it, the link itself is kept and one action can fix it.
use crate::app::{AgentFetchPlan, BoardView, CollabCore, ContextMenuTarget};
use crate::board::{ContextItem, ContextMap, ContextScope, ContextSource, ContextVia, Ingested, MapItem, MapItemKind, MapSource, Op, SharingMode, ThreadCard, apply_op, default_title_for_url, is_https_url};
use crate::chrome::{self, ChromeError, ChromePage, Reader};
use crate::context_adapter::{MAX_STORED_TEXT_CHARS, McpSupport, NormalizedContext, adapter_for, cap_text, cap_title};
use crate::figma;
use crate::maps::{MapError, content_id, safe_url, upload_raws};
use crate::t3;
use crate::ui::{Kind, LINE, MUTED, PANEL, TEXT, WARN, button, c, link, text_input};
use futures::StreamExt;
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

actions!(collabcore, [PasteLink]);

/// Where a pasted link stands.
#[derive(Clone, Debug, PartialEq)]
pub enum PasteStep {
    /// The text says which app reads it.
    Reading(String),
    /// The sign-in sheet of a source is open. Closing it goes back to the step inside.
    Connecting(Box<PasteStep>),
    /// The page wants a sign-in in Chrome: the site's name. "Open in Chrome", then "Try again".
    NeedsSignIn(String),
    /// Claude in Chrome is not added to Chrome. "Add Claude in Chrome", then "Try again".
    AddExtension,
    /// Nothing could read it: the text says why.
    Failed(String),
    /// Filed: the text says where and how.
    Done(String),
}

impl PasteStep {
    fn key(&self) -> &'static str {
        match self {
            Self::Reading(_) => "reading",
            Self::Connecting(_) => "connecting",
            Self::NeedsSignIn(_) => "needs-sign-in",
            Self::AddExtension => "add-extension",
            Self::Failed(_) => "failed",
            Self::Done(_) => "done",
        }
    }

    pub fn line(&self) -> String {
        match self {
            Self::Reading(t) | Self::Failed(t) | Self::Done(t) => t.clone(),
            Self::Connecting(_) => "Finish the sign-in to connect.".into(),
            Self::NeedsSignIn(site) => format!("Sign in to {site} in Chrome, then try again. The link is kept."),
            Self::AddExtension => "Add Claude in Chrome to read this page. The link is kept.".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PasteFlow {
    pub url: String,
    pub source: ContextSource,
    pub scope: ContextScope,
    pub step: PasteStep,
    /// The item this link fills: an older one with the same link, or the bare link kept when nothing could read it.
    pub item: Option<String>,
    /// A source to connect so the next read is faster. Never blocks.
    pub offer: Option<ContextSource>,
    id: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct PasteUi {
    /// The newest pasted link. An older one that still runs finishes and files itself quietly.
    pub flow: Option<PasteFlow>,
    seq: u64,
    pub clear_input: bool,
    /// Sources the agent has no working connector for, since the app started: the next link goes straight to Chrome.
    no_connector: Vec<ContextSource>,
    /// Screen maps that a pasted Figma link builds or refreshes now.
    maps: Vec<(String, PasteFlow)>,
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

/// The file key of a Figma design. FigJam boards and slides have no screens: they are sources.
fn design_key(url: &str) -> Option<String> {
    let design = ["figma.com/design/", "figma.com/file/", "figma.com/proto/"].iter().any(|k| url.contains(k));
    figma::file_key(url).filter(|_| design && ContextSource::from_url(url) == ContextSource::Figma)
}

impl CollabCore {
    /// The paste bar's Enter and "Add".
    pub fn submit_paste(&mut self, cx: &mut Context<Self>) {
        let url = self.inputs.paste_url.read(cx).value().to_string();
        self.paste_link(url, self.selected.clone(), cx);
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
        if let Some(url) = text.filter(|t| is_https_url(t.trim())) {
            self.paste_link(url, self.selected.clone(), cx);
        }
    }

    /// Reads a link and files it on a thread, or on the project when there is no thread.
    pub fn paste_link(&mut self, url: String, target_card: Option<String>, cx: &mut Context<Self>) {
        let url = url.trim().to_string();
        if !is_https_url(&url) {
            return self.toast("Paste an https:// link", cx);
        }
        if !chrome::is_public_url(&url) {
            return self.toast("That link only works on your own network, so agents can't read it", cx);
        }
        let scope = match target_card.filter(|id| self.card(id).is_some()) {
            Some(card_id) => ContextScope::Thread { card_id },
            None => ContextScope::Board,
        };
        let same = |c: &&ContextItem| *c.scope() == scope && matches!(c, ContextItem::Link { url: u, .. } if u.trim_end_matches('/') == url.trim_end_matches('/'));
        let old = self.board.as_ref().and_then(|b| b.contexts.values().find(same)).map(|c| (c.id().to_string(), c.added_by().to_string()));
        match old {
            Some((id, by)) if by == self.my_id() => return self.paste_again(id, url, scope, cx),
            Some((_, by)) => return self.toast(format!("{} already added that link", self.name_of(&by)), cx),
            None => {}
        }
        if let Err(e) = self.validate_link_scope(&url, &scope) {
            return self.toast(e, cx);
        }
        self.paste_start(None, url, scope, cx);
    }

    /// The same link again: read it and update the item that is there.
    pub(crate) fn paste_again(&mut self, item_id: String, url: String, scope: ContextScope, cx: &mut Context<Self>) {
        self.paste_start(Some(item_id), url, scope, cx);
    }

    fn paste_start(&mut self, item: Option<String>, url: String, scope: ContextScope, cx: &mut Context<Self>) {
        self.paste.seq += 1;
        self.paste.clear_input = true;
        let source = ContextSource::from_url(&url);
        let flow = PasteFlow { url, source, scope, step: PasteStep::Reading("Reading the page…".into()), item, offer: None, id: self.paste.seq, cancel: Default::default() };
        self.refreshing_context.extend(flow.item.clone());
        self.paste.flow = Some(flow.clone());
        cx.notify();
        if design_key(&flow.url).is_some() { self.paste_design(flow, cx) } else { self.paste_read(flow, cx) }
    }

    /// Shows a step, when this link is still the newest one.
    fn paste_step(&mut self, flow: &PasteFlow, step: PasteStep, cx: &mut Context<Self>) {
        if !matches!(step, PasteStep::Reading(_))
            && let Some(id) = &flow.item
        {
            self.refreshing_context.remove(id);
        }
        if let Some(f) = self.paste.flow.as_mut().filter(|f| f.id == flow.id) {
            *f = PasteFlow { step, ..flow.clone() };
        }
        cx.notify();
    }

    /// First a read with no Chrome: the source's own connection, a public page, or the agent's connector. Then Chrome.
    fn paste_read(&mut self, flow: PasteFlow, cx: &mut Context<Self>) {
        let name = flow.source.label();
        let direct = self.direct_read(&flow.url, flow.source, None);
        let plan = Some(flow.source).filter(|s| direct.is_none() && *s != ContextSource::Link && !self.paste.no_connector.contains(s)).and_then(|_| self.resolve_agent_fetch_plan(&flow.scope, true));
        if direct.is_some() && flow.source != ContextSource::Link {
            self.paste_step(&flow, PasteStep::Reading(format!("Reading with {name}…")), cx);
        }
        if plan.is_some() {
            self.paste_step(&flow, PasteStep::Reading(format!("Asking your agent to read it with {name}…")), cx);
        }
        let (t3c, models, url, cancel) = (self.t3.clone(), self.models.clone(), flow.url.clone(), flow.cancel.clone());
        cx.spawn(async move |this, cx| {
            if let Some(read) = direct {
                let (res, auth) = cx.background_executor().spawn(async move { read() }).await;
                let filed = this.update(cx, |s, cx| {
                    s.keep_auth(auth);
                    let doc = res.ok()?;
                    let how = if flow.source == ContextSource::Link { "Read as a public page.".into() } else { format!("Read with {name}.") };
                    s.paste_file(&flow, doc, &how, cx);
                    Some(())
                });
                if !matches!(filed, Ok(None)) {
                    return;
                }
            }
            if let Some(plan) = plan {
                let task = cx.background_executor().spawn(async move {
                    let target = match plan {
                        AgentFetchPlan::CardThread { thread_id } => t3::thread_agent_target(&t3c, &thread_id)?,
                        AgentFetchPlan::ChosenModel(t) => t,
                    };
                    let key = format!("collabcore:paste:{}", uuid::Uuid::new_v4());
                    t3::fetch_context_via_agent(&t3c, &t3::ladder(&models, &target), &url, None, &key, &cancel)
                });
                let res = task.await;
                let filed = this.update(cx, |s, cx| {
                    match res {
                        Ok(t3::AgentFetchOutcome::Fetched { doc, agent_name, read_by, .. }) => {
                            let who = if read_by.is_empty() { agent_name } else { read_by };
                            s.paste_file(&flow, doc, &format!("Read with {who}."), cx);
                            return true;
                        }
                        Ok(t3::AgentFetchOutcome::NoConnector { .. } | t3::AgentFetchOutcome::AuthRequired { .. }) => s.paste.no_connector.push(flow.source),
                        _ => {}
                    }
                    false
                });
                if !matches!(filed, Ok(false)) {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| s.paste_chrome(flow, None, cx));
        })
        .detach();
    }

    /// Reads the page in the person's Chrome. A Figma design gives a picture for the screen map with this id.
    fn paste_chrome(&mut self, mut flow: PasteFlow, map_id: Option<String>, cx: &mut Context<Self>) {
        if flow.cancel.load(Ordering::Relaxed) {
            return;
        }
        flow.offer = Some(flow.source).filter(|s| matches!(adapter_for(*s).mcp_support(), McpSupport::Supported { .. }));
        self.paste_step(&flow, PasteStep::Reading("Reading in your Chrome…".into()), cx);
        let (url, models, cancel, picture) = (flow.url.clone(), self.models.clone(), flow.cancel.clone(), map_id.is_some());
        let (tx, mut readers) = futures::channel::mpsc::unbounded::<Reader>();
        let task = cx.background_executor().spawn(async move {
            chrome::read(&url, picture, &models, &cancel, &move |r| {
                let _ = tx.unbounded_send(r);
            })
        });
        cx.spawn(async move |this, cx| {
            let mut by = Reader::Claude;
            while let Some(r) = readers.next().await {
                by = r;
                let _ = this.update(cx, |s, cx| s.paste_step(&flow, PasteStep::Reading(format!("Reading in your Chrome with {}…", r.name())), cx));
            }
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                let step = match res {
                    Ok(page) => {
                        // Codex only looks, so it can't close the tab that was opened for it.
                        let open = if by == Reader::Codex { " Its tab is still open." } else { "" };
                        let how = format!("Read from your Chrome with {}.{open}", by.name());
                        return match map_id {
                            Some(id) => s.paste_picture(&flow, id, page, cx),
                            None => {
                                let title = if page.title.trim().is_empty() { default_title_for_url(&flow.url) } else { cap_title(page.title.trim()) };
                                let doc = NormalizedContext {
                                    source: flow.source,
                                    url: flow.url.clone(),
                                    title,
                                    doc_kind: adapter_for(flow.source).infer_doc_kind(&flow.url),
                                    text: Some(cap_text(&page.text, MAX_STORED_TEXT_CHARS)),
                                    fetched_at: Some(t3::now_iso()),
                                    via: ContextVia::Browser,
                                };
                                s.paste_file(&flow, doc, &how, cx)
                            }
                        };
                    }
                    Err(ChromeError::Cancelled) => return,
                    Err(ChromeError::NeedsSignIn(site)) => PasteStep::NeedsSignIn(site),
                    Err(ChromeError::ExtensionMissing) => PasteStep::AddExtension,
                    Err(ChromeError::Failed(why)) => PasteStep::Failed(format!("{why} The link is kept.")),
                };
                // The link is worth keeping without its text: Try again fills the same item.
                if flow.item.is_none() {
                    match s.attach_normalized_context(adapter_for(flow.source).normalize_link(&flow.url, None), flow.scope.clone(), cx) {
                        Ok(id) => flow.item = Some(id),
                        Err(e) => return s.paste_step(&flow, PasteStep::Failed(e), cx),
                    }
                }
                s.paste_step(&flow, step, cx);
            });
        })
        .detach();
    }

    /// Files what was read: into the item this link already has, or as a new one.
    fn paste_file(&mut self, flow: &PasteFlow, doc: NormalizedContext, how: &str, cx: &mut Context<Self>) {
        if flow.cancel.load(Ordering::Relaxed) {
            return;
        }
        let mut flow = flow.clone();
        let step = match &flow.item {
            Some(id) => {
                let changed = self.put_content(id, doc, false, cx);
                PasteStep::Done(format!("{} {how}", if changed { "Updated." } else { "Nothing new." }))
            }
            None => match self.attach_normalized_context(doc, flow.scope.clone(), cx) {
                Ok(id) => {
                    flow.item = Some(id);
                    PasteStep::Done(format!("Added to {}. {how}", self.paste_place(&flow.scope)))
                }
                Err(e) => PasteStep::Failed(e),
            },
        };
        self.paste_step(&flow, step, cx);
    }

    fn paste_place(&self, scope: &ContextScope) -> String {
        match scope {
            ContextScope::Thread { card_id } => self.card(card_id).map_or("the thread".into(), |c| c.title),
            ContextScope::Board => "the project".into(),
        }
    }

    // ---------- Figma designs ----------

    /// A design goes to the screen map. The same file again refreshes its map.
    fn paste_design(&mut self, flow: PasteFlow, cx: &mut Context<Self>) {
        let key = design_key(&flow.url);
        let old = self.board.as_ref().and_then(|b| b.maps.values().find(|m| m.by == self.my_id() && m.source == MapSource::Figma && figma::file_key(&m.url) == key)).cloned();
        let map_id = old.as_ref().map_or_else(|| uuid::Uuid::new_v4().to_string(), |m| m.id.clone());
        if self.maps.busy.contains_key(&map_id) {
            return self.paste_step(&flow, PasteStep::Done("Already reading this design.".into()), cx);
        }
        let connector = self.is_source_connected(ContextSource::Figma) || !self.paste.no_connector.contains(&ContextSource::Figma);
        let Some(model) = self.map_model().filter(|_| connector) else { return self.paste_chrome(flow, Some(map_id), cx) };
        self.paste_step(&flow, PasteStep::Reading("Reading the screens from Figma…".into()), cx);
        self.paste.maps.push((map_id.clone(), flow.clone()));
        let url = old.as_ref().map_or(flow.url, |m| m.url.clone());
        self.start_ingest(map_id, url, MapSource::Figma, old, model, cx);
    }

    /// A map finished. One that a pasted link started tells so there, or gets its picture from Chrome.
    pub(crate) fn paste_map_done(&mut self, map_id: &str, error: Option<&MapError>, cx: &mut Context<Self>) {
        let Some(at) = self.paste.maps.iter().position(|(id, _)| id == map_id) else { return };
        let (_, flow) = self.paste.maps.remove(at);
        let Some(error) = error else {
            self.design_filed(&flow, map_id, cx);
            return self.paste_step(&flow, PasteStep::Done("Added to the screen map. Read with Figma.".into()), cx);
        };
        if matches!(error, MapError::NoConnector(_) | MapError::NeedsSignIn(_)) {
            self.paste.no_connector.push(ContextSource::Figma);
        }
        self.paste_chrome(flow, Some(map_id.to_string()), cx);
    }

    /// The design is on the map now: its thread uses it, and the bare link that stood in for it goes away.
    fn design_filed(&mut self, flow: &PasteFlow, map_id: &str, cx: &mut Context<Self>) {
        self.maps.errors.remove(map_id);
        if let ContextScope::Thread { card_id } = &flow.scope
            && self.card(card_id).is_some_and(|c| !c.scope.sources.iter().any(|s| s == map_id))
        {
            self.toggle_scope(card_id.clone(), map_id.to_string(), cx);
        }
        if let Some(id) = flow.item.clone() {
            self.remove_context(id, cx);
        }
    }

    /// The visible part of a design as one screen. A later read with a connector replaces it with the real screens.
    fn paste_picture(&mut self, flow: &PasteFlow, map_id: String, page: ChromePage, cx: &mut Context<Self>) {
        if flow.cancel.load(Ordering::Relaxed) {
            return;
        }
        let (Some(png), Some(board)) = (page.picture, self.board.as_ref()) else { return };
        let (me, now) = (self.my_id().to_string(), t3::now_iso());
        let title = cap_title(page.title.trim_end_matches(" – Figma").trim());
        let title = if title.is_empty() { default_title_for_url(&flow.url) } else { title };
        let node = flow.url.split_once("node-id=").map_or("file", |(_, n)| n.split(['&', '#']).next().unwrap_or("file"));
        let frame_id = format!("chrome-{}", node.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(60).collect::<String>());
        let content = (board.sharing_mode == SharingMode::Stored).then(|| content_id(&map_id, &frame_id));
        let is_new = !board.maps.contains_key(&map_id);
        let hash = figma::save_image(&self.cfg.data_dir, &map_id, &frame_id, &png);
        let item = MapItem {
            id: frame_id.clone(),
            parent_id: None,
            title: title.clone(),
            url: safe_url(&flow.url),
            kind: MapItemKind::Frame,
            summary: "Picture of the design, read from Chrome.".into(),
            edited_at: now.clone(),
            contracts: vec![],
            content_id: content.clone(),
            hash: Some(hash),
            duplicate_of: None,
            ingested: Ingested { by: me.clone(), model: "Chrome".into(), at: now.clone() },
            changed: None,
            node_content_id: None,
            node_hash: None,
        };
        let map = ContextMap { id: map_id.clone(), by: me, source: MapSource::Figma, title, url: safe_url(&flow.url), refreshed_at: None, version: None, canonical_of: None, items: Default::default() };
        let items = Op::MapItems { map_id: map_id.clone(), upsert: vec![item], remove: vec![], refreshed_at: Some(Some(now)), version: None };
        for op in is_new.then_some(Op::MapPut { map }).into_iter().chain([items]) {
            if self.send(op.clone(), cx)
                && let Some(b) = self.board.as_mut()
            {
                apply_op(b, &op);
            }
        }
        if let (Some(id), Some(tr)) = (content, self.transport.clone()) {
            let (done, errors) = (self.maps.uploads.clone(), self.maps.upload_errors.clone());
            cx.background_executor().spawn(async move { upload_raws(tr, vec![(id, png)], done, errors) }).detach();
        }
        self.design_filed(flow, &map_id, cx);
        self.paste_step(flow, PasteStep::Done("Added a picture of the design to the screen map.".into()), cx);
    }

    // ---------- the person's actions ----------

    /// Try again, for the same item.
    pub fn paste_retry(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.paste.flow.clone() {
            self.paste_start(f.item, f.url, f.scope, cx);
        }
    }

    /// Stops the read in progress, or closes the line of a finished one.
    pub fn paste_dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.paste.flow.take() {
            if matches!(f.step, PasteStep::Reading(_)) {
                f.cancel.store(true, Ordering::Relaxed);
                self.refreshing_context.retain(|id| Some(id) != f.item.as_ref());
            }
            cx.notify();
        }
    }

    /// "Open in Chrome" and "Add Claude in Chrome": the page to sign in to, or the extension's store page.
    pub fn paste_open_chrome(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.paste.flow else { return };
        let url = if f.step == PasteStep::AddExtension { chrome::EXTENSION_URL.to_string() } else { f.url.clone() };
        self.last_open_url = Some(url.clone());
        let task = cx.background_executor().spawn(async move { chrome::open_in_chrome(&url, false) });
        cx.spawn(async move |this, cx| {
            if let Err(ChromeError::Failed(why)) = task.await {
                let _ = this.update(cx, |s, cx| s.toast(why, cx));
            }
        })
        .detach();
    }

    /// The quiet offer: connect the source, then read the link with it.
    pub fn paste_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.paste.flow.as_mut() else { return };
        let Some(source) = f.offer else { return };
        f.step = PasteStep::Connecting(Box::new(f.step.clone()));
        self.connect_context_source(source, ContextMenuTarget::Board, window, cx);
    }

    /// True while a pasted link waits on this source's sign-in.
    pub fn paste_owns_connect(&self, source: ContextSource) -> bool {
        self.paste.flow.as_ref().is_some_and(|f| f.source == source && matches!(f.step, PasteStep::Connecting(_)))
    }

    pub fn paste_sign_in_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.paste_sign_in_cancelled(cx);
        self.toast(why, cx);
    }

    pub fn paste_sign_in_cancelled(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.paste.flow.as_mut()
            && let PasteStep::Connecting(before) = f.step.clone()
        {
            f.step = *before;
            cx.notify();
        }
    }

    /// A file dropped on the project goes to its thread: the selected one, else my main one. The room keeps files on threads only.
    pub fn drop_context_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let mine = |c: &ThreadCard| c.owner_id == self.my_id();
        let main = || self.threads_on_board().into_iter().find(|c| mine(c) && c.parent_id.is_none()).map(|c| c.id);
        let Some(card_id) = self.selected.clone().or_else(main) else {
            return self.toast("Add a thread first, then drop the file.", cx);
        };
        if let Err(e) = self.add_context_file_from_path(&card_id, &path, cx) {
            self.toast(e, cx);
        }
    }

    pub fn paste_state(&self) -> serde_json::Value {
        match &self.paste.flow {
            None => serde_json::Value::Null,
            Some(f) => serde_json::json!({
                "url": f.url,
                "source": group_of(f.source),
                "step": f.step.key(),
                "line": f.step.line(),
                "item": f.item,
                "offer": f.offer.map(|s| s.label()),
            }),
        }
    }

    /// The paste bar at the bottom of the map, with the status line of the link in flight above it.
    pub fn render_paste_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if std::mem::take(&mut self.paste.clear_input) {
            self.inputs.paste_url.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let status = self.paste.flow.clone().map(|f| {
            let warn = matches!(f.step, PasteStep::Failed(_));
            let retry = |cx: &mut Context<Self>| button("paste-retry", "Try again", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.paste_retry(cx)));
            let open = |label: &str, cx: &mut Context<Self>| button("paste-open-chrome", label.to_string(), Kind::Primary, false, cx.listener(|s, _, _, cx| s.paste_open_chrome(cx)));
            let mut actions: Vec<AnyElement> = match f.step {
                PasteStep::NeedsSignIn(_) => vec![open("Open in Chrome", cx), retry(cx)],
                PasteStep::AddExtension => vec![open("Add Claude in Chrome", cx), retry(cx)],
                PasteStep::Failed(_) => vec![retry(cx)],
                PasteStep::Reading(_) | PasteStep::Connecting(_) | PasteStep::Done(_) => vec![],
            };
            let offer = f.offer.filter(|_| !matches!(f.step, PasteStep::Connecting(_)));
            if !matches!(f.step, PasteStep::Connecting(_)) {
                let label = if matches!(f.step, PasteStep::Reading(_)) { "Cancel" } else { "Close" };
                actions.push(link("paste-dismiss", label, cx.listener(|s, _, _, cx| s.paste_dismiss(cx))).into_any_element());
            }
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
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().id("paste-line").flex_1().min_w_0().text_color(c(if warn { WARN } else { TEXT })).child(f.step.line()).test_support())
                        .children(actions),
                )
                .when_some(offer, |d, s| d.child(div().flex().child(button("paste-connect", format!("Connect {} for faster reads", s.label()), Kind::Ghost, false, cx.listener(|s, _, window, cx| s.paste_connect(window, cx))))))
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
    let title = title.filter(|t| !t.is_empty()).map(|t| cap_title(&t)).unwrap_or_else(|| default_title_for_url(url));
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
