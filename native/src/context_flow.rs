//! Which context a thread gets, where each item comes from, and whether this machine's copy is the newest.

use crate::app::CollabCore;
use crate::board::{Board, ContextItem, ContextLinkPatch, ContextSource, ContextVia, Op, SharingMode, ThreadCard};
use crate::context_adapter::{MAX_AGENT_TEXT_CHARS, McpSupport, NormalizedContext, adapter_for, cap_text, text_preview};
use crate::mcp::McpSession;
use crate::store::{self, FetchedHashes, LocalFiles, SourceAuthState};
use crate::t3::{self, T3McpServer};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum ContextFrom {
    Own,
    /// A thread above this one: its card id.
    Parent(String),
    Project,
}

#[derive(Clone, Debug)]
pub struct ThreadContext<'a> {
    pub item: &'a ContextItem,
    pub from: ContextFrom,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Freshness {
    /// This machine holds the newest content.
    Latest,
    /// A newer copy is on its way.
    Syncing,
    /// This machine holds an older copy and its owner is offline: the owner's name.
    Behind(String),
    /// Nothing here yet and its owner is offline: the owner's name.
    Waiting(String),
    /// A link with no text.
    LinkOnly,
}

impl Freshness {
    pub fn word(&self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Syncing => "syncing",
            Self::Behind(_) => "behind",
            Self::Waiting(_) => "waiting",
            Self::LinkOnly => "link only",
        }
    }
}

/// The cards above this one, nearest first.
pub fn ancestors(board: &Board, card_id: &str) -> Vec<ThreadCard> {
    let card = |id: &str| board.cards.get(id).and_then(ThreadCard::from_json);
    let mut out: Vec<ThreadCard> = vec![];
    let mut next = card(card_id).and_then(|c| c.parent_id);
    while let Some(c) = next.as_deref().and_then(card) {
        if c.id == card_id || out.iter().any(|a| a.id == c.id) {
            break;
        }
        next = c.parent_id.clone();
        out.push(c);
    }
    out
}

/// Everything a thread gets: its own items, then its parents' (nearest first), then the project's. Oldest first in each.
pub fn for_card<'a>(board: &'a Board, card_id: &str) -> Vec<ThreadContext<'a>> {
    let of = |id: &str, from: ContextFrom| {
        let mut items: Vec<&ContextItem> = board.contexts.values().filter(|c| c.thread_card_id() == Some(id)).collect();
        items.sort_by(|a, b| a.at().cmp(b.at()).then_with(|| a.id().cmp(b.id())));
        items.into_iter().map(move |item| ThreadContext { item, from: from.clone() }).collect::<Vec<_>>()
    };
    let mut out = of(card_id, ContextFrom::Own);
    for a in ancestors(board, card_id) {
        out.extend(of(&a.id, ContextFrom::Parent(a.id.clone())));
    }
    out.extend(board.board_contexts().into_iter().map(|item| ThreadContext { item, from: ContextFrom::Project }));
    out
}

/// The cards below this one, at any depth.
pub fn descendants(board: &Board, card_id: &str) -> Vec<ThreadCard> {
    let below = |c: &ThreadCard| ancestors(board, &c.id).iter().any(|a| a.id == card_id);
    board.cards.values().filter_map(ThreadCard::from_json).filter(|c| c.id != card_id && below(c)).collect()
}

/// What this machine holds of the board's context.
#[derive(Clone, Copy)]
pub struct Copies<'a> {
    pub board: &'a Board,
    pub me: &'a str,
    pub online: &'a [String],
    /// Item id -> hash of the copy a teammate sent.
    pub hashes: &'a FetchedHashes,
    pub files: &'a LocalFiles,
    pub dir: &'a Path,
    /// Teammates' content comes from their machines, so they must be online.
    pub peer: bool,
}

impl Copies<'_> {
    pub fn text(&self, item: &ContextItem) -> Option<String> {
        (!item.is_file()).then(|| store::read_context_text(self.dir, item.id())).flatten().filter(|t| !t.trim().is_empty())
    }

    pub fn file(&self, item: &ContextItem) -> Option<&String> {
        self.files.get(item.id()).filter(|p| Path::new(p).is_file())
    }

    fn held(&self, item: &ContextItem) -> bool {
        self.file(item).is_some() || (!item.is_file() && std::fs::metadata(store::context_text_path(self.dir, item.id())).is_ok_and(|m| m.len() > 0))
    }

    pub fn freshness(&self, item: &ContextItem) -> Freshness {
        let (owner, held) = (item.added_by(), self.held(item));
        let name = || self.board.members.get(owner).map_or("Someone".to_string(), |m| m.name.clone());
        if owner == self.me {
            return match (held, item.is_file()) {
                (true, _) => Freshness::Latest,
                (false, true) => Freshness::Waiting(name()),
                (false, false) => Freshness::LinkOnly,
            };
        }
        let Some(hash) = item.shared_hash().filter(|_| item.is_shared()) else {
            return if item.is_file() { Freshness::Waiting(name()) } else { Freshness::LinkOnly };
        };
        // The owner announces new content by its hash, before the new read time: only the hash says what is newest.
        if held && self.hashes.get(item.id()).map(String::as_str) == Some(hash) {
            Freshness::Latest
        } else if !self.peer || self.online.iter().any(|id| id == owner) {
            Freshness::Syncing
        } else if held {
            Freshness::Behind(name())
        } else {
            Freshness::Waiting(name())
        }
    }

    /// When the content on this machine was read. For an old copy that is the time it got here, not the item's newer time.
    pub fn read_at(&self, item: &ContextItem) -> Option<String> {
        if !self.held(item) {
            return None;
        }
        if let (ContextItem::Link { fetched_at: Some(at), .. }, Freshness::Latest) = (item, self.freshness(item)) {
            return Some(at.clone());
        }
        let path = self.file(item).map(PathBuf::from).unwrap_or_else(|| store::context_text_path(self.dir, item.id()));
        let at = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        Some(chrono::DateTime::<chrono::Utc>::from(at).to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
    }

    /// One plain sentence for an agent when its copy is not the newest.
    pub fn warning(&self, item: &ContextItem) -> Option<String> {
        let copy = || self.read_at(item).map(|at| format!(" This copy is from {at}.")).unwrap_or_default();
        Some(match self.freshness(item) {
            Freshness::Latest => return None,
            Freshness::Syncing => format!("A newer version is on its way.{}", copy()),
            Freshness::Behind(who) => format!("{who} is offline and has a newer version.{}", copy()),
            Freshness::Waiting(who) if who == self.board.members.get(self.me).map_or("", |m| m.name.as_str()) => "The file is gone from this machine.".into(),
            Freshness::Waiting(who) => format!("Not copied yet: {who} is offline."),
            Freshness::LinkOnly => "Only the link is here, not its text.".into(),
        })
    }

    fn from_words(&self, from: &ContextFrom) -> String {
        match from {
            ContextFrom::Own => "this thread".into(),
            ContextFrom::Parent(id) => format!("the thread above, \"{}\"", self.board.cards.get(id).and_then(ThreadCard::from_json).map(|c| c.title).unwrap_or_default()),
            ContextFrom::Project => "the project".into(),
        }
    }

    /// The context part of a thread's first message.
    pub fn launch_lines(&self, card_id: &str, servers: &[T3McpServer]) -> Vec<String> {
        let items = for_card(self.board, card_id);
        let mut lines = vec![];
        if !items.is_empty() {
            lines.push("Context:".to_string());
        }
        for c in items {
            let entry = self.entry(c.item, servers);
            let (first, rest) = entry.split_once('\n').map_or((entry.as_str(), None), |(f, r)| (f, Some(r)));
            let note = self.warning(c.item).filter(|_| !matches!(self.freshness(c.item), Freshness::LinkOnly)).map(|w| format!(" {w}")).unwrap_or_default();
            lines.push(format!("{first} [from {}]{note}", self.from_words(&c.from)));
            lines.extend(rest.map(String::from));
        }
        lines.push(format!("Before new work, call the CollabCore tool list_context with cardId \"{card_id}\": it always has the newest copy of this thread's context."));
        lines
    }

    /// One item for an agent: its text when this machine has it, else the agent's own connector, else the bare link.
    pub fn entry(&self, item: &ContextItem, servers: &[T3McpServer]) -> String {
        match item {
            ContextItem::Link { title, url, source, doc_kind, .. } => {
                let label = source.label();
                if let Some(text) = self.text(item) {
                    let read = self.read_at(item).map(|at| format!(", read {at}")).unwrap_or_default();
                    return format!("- {title} ({label} {}{read}): {url}\n{}", doc_kind.as_deref().unwrap_or("item"), cap_text(&text, MAX_AGENT_TEXT_CHARS));
                }
                let adapter = adapter_for(*source);
                match servers.iter().find(|s| adapter.matches_t3_server(&s.name, s.url.as_deref())) {
                    Some(srv) => format!("- {title} ({label}) — you have the {label} MCP server (\"{}\"), read {url} with it", srv.name),
                    None => format!("- {title} ({label}): {url}"),
                }
            }
            ContextItem::File { name, .. } => match self.file(item) {
                Some(path) => format!("- {name} (local file: {path})"),
                None => format!("- {name} (local file unavailable)"),
            },
        }
    }

    /// One item for `list_context`.
    fn json(&self, item: &ContextItem, from: Value) -> Value {
        let (url, source) = match item {
            ContextItem::Link { url, source, .. } => (Some(url), source.label()),
            ContextItem::File { .. } => (None, "File"),
        };
        json!({
            "id": item.id(), "title": item.label(), "source": source, "url": url, "from": from, "addedBy": self.board.members.get(item.added_by()).map(|m| &m.name),
            "freshness": self.freshness(item).word(), "readAt": self.read_at(item), "note": self.warning(item),
        })
    }

    /// What a thread may read: its own, its parents' and the project's items, then what the threads below it added.
    /// With no thread, only the project's.
    fn visible(&self, card_id: Option<&str>) -> Vec<(&ContextItem, Value)> {
        let Some(card_id) = card_id else {
            return self.board.board_contexts().into_iter().map(|i| (i, json!({ "kind": "project" }))).collect();
        };
        let title = |id: &str| self.board.cards.get(id).and_then(ThreadCard::from_json).map(|c| c.title);
        let mut out: Vec<(&ContextItem, Value)> = for_card(self.board, card_id)
            .into_iter()
            .map(|c| {
                let from = match &c.from {
                    ContextFrom::Own => json!({ "kind": "this thread" }),
                    ContextFrom::Parent(id) => json!({ "kind": "parent thread", "cardId": id, "title": title(id) }),
                    ContextFrom::Project => json!({ "kind": "project" }),
                };
                (c.item, from)
            })
            .collect();
        for child in descendants(self.board, card_id) {
            let from = json!({ "kind": "child thread", "cardId": child.id, "title": child.title });
            out.extend(self.board.contexts.values().filter(|c| c.thread_card_id() == Some(child.id.as_str())).map(|c| (c, from.clone())));
        }
        out
    }

    pub fn list(&self, card_id: Option<&str>) -> Vec<Value> {
        self.visible(card_id).into_iter().map(|(item, from)| self.json(item, from)).collect()
    }

    /// The text or the file path of one item, when the thread may read it.
    pub fn get(&self, id: &str, card_id: Option<&str>) -> Result<Value, String> {
        let (item, from) = self.visible(card_id).into_iter().find(|(i, _)| i.id() == id).ok_or_else(|| match card_id {
            Some(c) => format!("Card {c} has no context item {id}."),
            None => format!("Item {id} belongs to a thread. Give your cardId too."),
        })?;
        let mut v = self.json(item, from);
        v["text"] = json!(self.text(item));
        v["path"] = json!(self.file(item));
        if let (ContextItem::Link { url, source, .. }, None) = (item, self.text(item)) {
            v["howToRead"] = json!(format!("CollabCore has no text of this page. Read {url} with your own {} connector.", source.label()));
        }
        Ok(v)
    }
}

/// How often the owner's app reads its own sources again.
const REREAD: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub struct FlowUi {
    /// Item id -> failed copies in a row.
    retries: HashMap<String, u32>,
    /// The board whose sources are read again on a timer, and which timer is the current one.
    reread: (String, u64),
}

impl FlowUi {
    /// A board opens: its sources are read again, also when it is the same board as before.
    pub fn board_opened(&mut self) {
        self.retries.clear();
        self.reread.0.clear();
    }

    /// The next failed copy of this item is the first one again.
    pub fn forget(&mut self, item_id: &str) {
        self.retries.remove(item_id);
    }
}

/// A finished direct read, and the source's sign-in when the read renewed it.
pub type DirectRead = (Result<NormalizedContext, String>, Option<(String, SourceAuthState)>);

impl CollabCore {
    pub fn copies(&self) -> Option<Copies<'_>> {
        Some(Copies {
            board: self.board.as_ref()?,
            me: self.my_id(),
            online: if self.live { &self.online } else { &[] },
            hashes: &self.fetched_hashes,
            files: &self.local_files,
            dir: &self.cfg.data_dir,
            peer: self.board.as_ref()?.sharing_mode == SharingMode::Direct,
        })
    }

    pub fn freshness(&self, item: &ContextItem) -> Freshness {
        self.copies().map_or(Freshness::LinkOnly, |c| c.freshness(item))
    }

    /// A copy from a teammate failed: try again by itself after 5 s, 10 s, 20 s, up to 5 minutes, while they are online.
    /// True for the first failure, so only that one is news.
    pub(crate) fn retry_copy(&mut self, item_id: String, cx: &mut Context<Self>) -> bool {
        let n = self.flow.retries.entry(item_id.clone()).or_default();
        *n += 1;
        let (attempt, wait) = (*n, Duration::from_secs((5 << (*n - 1).min(6)).min(300)));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                if s.flow.retries.get(&item_id) == Some(&attempt) {
                    s.context_fetch_errors.remove(&item_id);
                    s.auto_fetch_shared_context(cx);
                }
            });
        })
        .detach();
        attempt == 1
    }

    /// A read that needs no agent and no Chrome: the source's own connection, or a public page. None when there is none.
    pub(crate) fn direct_read(&self, url: &str, source: ContextSource, title: Option<String>) -> Option<Box<dyn FnOnce() -> DirectRead + Send>> {
        let url = url.to_string();
        if source == ContextSource::Link {
            return Some(Box::new(move || {
                let doc = crate::paste::read_public_page(&url).map(|(title, text)| NormalizedContext { source, url, title, doc_kind: "page".into(), text: Some(text), fetched_at: Some(t3::now_iso()), via: ContextVia::Web });
                (doc, None)
            }));
        }
        let adapter = adapter_for(source);
        let McpSupport::Supported { endpoint, .. } = adapter.mcp_support() else { return None };
        if !self.is_source_connected(source) {
            return None;
        }
        let auth = self.context_auth.get(adapter.key()).cloned()?;
        Some(Box::new(move || {
            let mut session = McpSession::new(endpoint, auth);
            let doc = adapter.fetch(&mut session, &url, title.as_deref()).map_err(|e| e.to_string());
            (doc, session.auth_updated.then(|| (adapter.key().to_string(), session.auth)))
        }))
    }

    pub(crate) fn keep_auth(&mut self, auth: Option<(String, SourceAuthState)>) {
        if let Some((key, auth)) = auth {
            self.context_auth.insert(key, auth);
            let _ = store::write(&self.cfg.data_dir, "context-auth.json", &self.context_auth);
        }
    }

    /// New content for one of my items. The same content is no news: it says so with false, and only a refresh that the
    /// person asked for (not `auto`) moves its read time.
    pub(crate) fn put_content(&mut self, item_id: &str, doc: NormalizedContext, auto: bool, cx: &mut Context<Self>) -> bool {
        let Some(item @ ContextItem::Link { title, via, scope, .. }) = &self.board.as_ref().and_then(|b| b.contexts.get(item_id)).cloned() else { return false };
        if item.added_by() != self.my_id() {
            return false;
        }
        let old = self.copies().and_then(|c| c.text(item));
        let text = doc.text.filter(|t| !t.trim().is_empty());
        // A share that failed last time counts as new too.
        let unshared = |t: &str| item.is_shared() && item.shared_hash() != Some(store::sha256_hex(t.as_bytes()).as_str());
        let new_text = text.filter(|t| old.as_deref() != Some(t) || unshared(t));
        if new_text.is_none() && *title == doc.title && (*via == Some(doc.via) || old.is_some()) {
            if !auto && old.is_some() {
                self.send(Op::ContextPatch { id: item_id.into(), patch: ContextLinkPatch { fetched_at: doc.fetched_at, ..Default::default() } }, cx);
            }
            return false;
        }
        if let Some(text) = &new_text {
            if let Err(e) = store::write_context_text(&self.cfg.data_dir, item_id, text) {
                self.toast(format!("Couldn't save the page on this machine: {e}"), cx);
                return false;
            }
            self.local_text_ids.insert(item_id.to_string());
            match text_preview(text) {
                Some(p) => self.local_text_previews.insert(item_id.to_string(), p),
                None => self.local_text_previews.remove(item_id),
            };
        }
        self.context_agent_notes.remove(item_id);
        self.mark_newly_added_context(item_id, scope);
        let patch = Op::ContextPatch { id: item_id.into(), patch: ContextLinkPatch { title: Some(doc.title), doc_kind: Some(doc.doc_kind), via: Some(doc.via), fetched_at: doc.fetched_at } };
        let direct = self.board.as_ref().is_some_and(|b| b.sharing_mode == SharingMode::Direct);
        let (Some(text), true, Some(transport)) = (new_text, item.is_shared() || direct, self.transport.clone()) else {
            return self.send(patch, cx);
        };
        let bytes = text.into_bytes();
        let share = Op::ContextShare { id: item_id.into(), shared: true, shared_size: Some(bytes.len() as u64), shared_hash: Some(store::sha256_hex(&bytes)) };
        // Teammates with an old copy must see the new hash before the new read time. With no old copy, the item must say
        // that it has text before anyone asks for it.
        let ops = if old.is_some() { [share, patch] } else { [patch, share] };
        let id = item_id.to_string();
        let task = cx.background_executor().spawn(async move { transport.publish(&id, &bytes) });
        cx.spawn(async move |this, cx| {
            let published = task.await;
            let _ = this.update(cx, |s, cx| match published {
                Ok(()) => ops.into_iter().for_each(|op| {
                    s.send(op, cx);
                }),
                Err(e) => s.toast(e, cx),
            });
        })
        .detach();
        true
    }

    /// Refresh on one of my links: its own connection when there is one, else the same steps as a new paste.
    pub fn refresh_context(&mut self, item_id: String, cx: &mut Context<Self>) {
        let Some(ContextItem::Link { url, title, source, added_by, scope, .. }) = self.board.as_ref().and_then(|b| b.contexts.get(&item_id)).cloned() else { return };
        if added_by != self.my_id() || self.refreshing_context.contains(&item_id) || self.agent_fetching_context.contains_key(&item_id) {
            return;
        }
        let read = (source != ContextSource::Link).then(|| self.direct_read(&url, source, Some(title))).flatten();
        let Some(read) = read else { return self.paste_again(item_id, url, scope, cx) };
        self.refreshing_context.insert(item_id.clone());
        cx.notify();
        let task = cx.background_executor().spawn(async move { read() });
        cx.spawn(async move |this, cx| {
            let (res, auth) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.refreshing_context.remove(&item_id);
                s.keep_auth(auth);
                match res {
                    Ok(doc) => {
                        s.put_content(&item_id, doc, false, cx);
                        s.toast(format!("Refreshed from {}", source.label()), cx);
                    }
                    Err(e) => s.toast(format!("Couldn't refresh from {}: {e}", source.label()), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The board is open: read my own sources again now and then every 30 minutes, one after the other.
    pub(crate) fn start_reread(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_ref().map(|r| r.id.clone()).filter(|r| *r != self.flow.reread.0) else { return };
        let turn = self.flow.reread.1 + 1;
        self.flow.reread = (room, turn);
        let every = REREAD;
        #[cfg(feature = "automation")]
        let every = std::env::var("COLLABCORE_TEST_REREAD_SECS").ok().and_then(|s| s.parse().ok()).map_or(every, Duration::from_secs);
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(ids) = this.update(cx, |s, _| (s.flow.reread.1 == turn).then(|| s.rereadable())) else { return };
                let Some(ids) = ids else { return };
                for id in ids {
                    let read = this.update(cx, |s, _| {
                        let Some(ContextItem::Link { url, title, source, .. }) = s.board.as_ref()?.contexts.get(&id) else { return None };
                        (s.flow.reread.1 == turn && s.live).then(|| s.direct_read(url, *source, Some(title.clone()))).flatten()
                    });
                    let Ok(read) = read else { return };
                    let Some(read) = read else { continue };
                    let (res, auth) = cx.background_executor().spawn(async move { read() }).await;
                    let _ = this.update(cx, |s, cx| {
                        s.keep_auth(auth);
                        // A failed read keeps the copy we have: the next turn tries again.
                        if let (Ok(doc), true) = (res, s.flow.reread.1 == turn) {
                            s.put_content(&id, doc, true, cx);
                        }
                    });
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                }
                cx.background_executor().timer(every).await;
            }
        })
        .detach();
    }

    /// My links that can be read with no agent and no Chrome.
    fn rereadable(&self) -> Vec<String> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        board
            .contexts
            .values()
            .filter(|c| c.added_by() == self.my_id())
            .filter(|c| matches!(c, ContextItem::Link { source, via, .. } if *via == Some(ContextVia::Web) || (via.is_some_and(|v| v == ContextVia::Mcp) && *source != ContextSource::Link && self.is_source_connected(*source))))
            .map(|c| c.id().to_string())
            .collect()
    }
}
