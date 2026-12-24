//! Import from T3 Code: the offer on the Boards screen, the import sheet's state, the sync count on a board, and the
//! import itself (one attached thread card per chat, sent in small batches).
//!
//! The chats stay in T3 Code. A card only holds the T3 reference; the bridge fills its facts like any attached card.
use crate::app::*;
use crate::board::*;
use crate::room::{self, CreateRoomError};
use crate::store;
use crate::t3::{self, MyThread};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(feature = "automation")]
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::time::Duration;

/// The room's card cap (service/src/room.ts MAX_CARDS).
pub const MAX_CARDS: usize = 500;
/// Cards sent per tick (one tick a second): far under the room's 120 frames per 5 s, with room for the facts that follow.
const BATCH: usize = 10;
const FILE: &str = "import.json";

/// What this app remembers about import, in import.json.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    /// The user said "Not now" to the offer.
    #[serde(default)]
    pub not_now: bool,
    /// Room id -> the board's name and the T3 threads on it, as this app last saw it.
    #[serde(default)]
    pub boards: BTreeMap<String, BoardRec>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardRec {
    pub name: String,
    #[serde(default)]
    pub threads: BTreeSet<String>,
    /// Chats of the board's project already offered by an import or sync; None until the first one.
    #[serde(default)]
    pub seen: Option<BTreeSet<String>>,
}

struct Job {
    /// Some: make a new board for this project. None: the open board.
    project: Option<BoardProject>,
    room: Option<String>,
    threads: VecDeque<MyThread>,
    seen: BTreeSet<String>,
    origin: Option<(f64, f64)>,
    placed: usize,
    project_sent: bool,
}

pub struct ImportRun {
    jobs: VecDeque<Job>,
    pub done: usize,
    pub total: usize,
    creating: bool,
    refused: Option<Value>,
}

#[derive(Default)]
pub struct ImportUi {
    pub saved: Saved,
    pub open: bool,
    /// 1: pick projects. 2: pick chats and where they go.
    pub step: u8,
    pub picked: BTreeSet<String>,
    pub ticked: BTreeSet<String>,
    pub this_board: bool,
    pub sync: bool,
    /// Open the sheet once T3 Code is connected and its chats are listed.
    pub after_connect: bool,
    /// The chats have been listed at least once.
    pub listed: bool,
    pub list_ms: Option<u128>,
    /// T3 Code answers at its address (checked while it is not connected), and a check is running.
    pub reachable: bool,
    probing: bool,
    pub gone: std::collections::HashMap<String, &'static str>,
    pub run: Option<ImportRun>,
    pub message: Option<String>,
}

pub enum Offer {
    Connect,
    Count(usize),
}

pub struct ProjectRow {
    pub id: String,
    pub title: String,
    pub chats: usize,
    pub last: String,
}

pub struct ChatRow {
    pub thread: MyThread,
    /// The board it is on already, when that keeps it out of this import.
    pub on: Option<String>,
    pub ticked: bool,
}

pub fn status_word(status: &str) -> &'static str {
    match t3::run_of(status) {
        Run::Running => "Working",
        Run::Waiting => "Needs someone",
        Run::Idle => "Idle",
    }
}

pub fn chats_word(n: usize) -> String {
    if n == 1 { "1 chat".into() } else { format!("{n} chats") }
}

impl ImportUi {
    pub fn load(dir: &std::path::Path) -> Self {
        ImportUi { saved: store::read(dir, FILE), step: 1, ..Default::default() }
    }
}

impl CollabCore {
    fn save_import(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = store::write(&self.cfg.data_dir, FILE, &self.imp.saved) {
            self.toast(e.to_string(), cx);
        }
    }

    fn here_threads(&self) -> HashSet<String> {
        self.threads_on_board().into_iter().filter_map(|c| c.t3.map(|t| t.thread_id)).collect()
    }

    /// The name of one of my boards that holds this thread: the open board first, then the ones this app has seen.
    pub fn board_of_thread(&self, thread_id: &str) -> Option<String> {
        let here = self.room.as_ref().map(|r| r.id.clone());
        if let (Some(b), true) = (&self.board, self.live)
            && self.here_threads().contains(thread_id)
        {
            return Some(b.name.clone());
        }
        self.imp
            .saved
            .boards
            .iter()
            .filter(|(id, _)| Some(*id) != here.as_ref() || !self.live)
            .filter(|(id, _)| self.saved_rooms.iter().any(|r| &r.id == *id))
            .find(|(_, rec)| rec.threads.contains(thread_id))
            .map(|(_, rec)| rec.name.clone())
    }

    /// Chats that are on none of my boards.
    pub fn unplaced_chats(&self) -> usize {
        self.threads.iter().filter(|t| self.board_of_thread(&t.thread_id).is_none()).count()
    }

    pub fn import_offer(&self) -> Option<Offer> {
        // Our own engine holds only chats that were started here.
        if self.run.cli.is_some() || self.imp.saved.not_now || self.imp.open {
            return None;
        }
        match &self.connection {
            Connection::Connected { .. } if self.imp.listed => Some(self.unplaced_chats()).filter(|n| *n > 0).map(Offer::Count),
            Connection::Disconnected if self.imp.reachable => Some(Offer::Connect),
            _ => None,
        }
    }

    /// The open board's project chats that are not on it and were not offered before: what Sync would bring in.
    pub fn new_here(&self) -> Vec<MyThread> {
        let Some(board) = self.board.as_ref().filter(|_| self.live && self.connection.connected()) else { return vec![] };
        let Some(project) = board.project.as_ref() else { return vec![] };
        let here = self.here_threads();
        let seen = self.room.as_ref().and_then(|r| self.imp.saved.boards.get(&r.id)).and_then(|b| b.seen.as_ref());
        self.threads
            .iter()
            .filter(|t| t.project_id.as_deref() == Some(project.id.as_str()) && !here.contains(&t.thread_id))
            .filter(|t| seen.is_none_or(|s| !s.contains(&t.thread_id)))
            .cloned()
            .collect()
    }

    pub fn import_projects(&self) -> Vec<ProjectRow> {
        let mut rows: Vec<ProjectRow> = Vec::new();
        for t in &self.threads {
            let Some(pid) = &t.project_id else { continue };
            match rows.iter_mut().find(|r| &r.id == pid) {
                Some(r) => r.chats += 1,
                None => rows.push(ProjectRow {
                    id: pid.clone(),
                    title: self.projects.iter().find(|p| &p.id == pid).map(|p| p.name.clone()).unwrap_or_else(|| "Untitled project".into()),
                    chats: 1,
                    // Threads come newest first, so the first one seen is the latest activity.
                    last: t.updated_at.clone(),
                }),
            }
        }
        rows
    }

    /// The open board can take the chats: it is live and its project is unset or the one picked project.
    pub fn can_use_this_board(&self) -> bool {
        let Some(b) = self.board.as_ref().filter(|_| self.live) else { return false };
        match &b.project {
            None => true,
            Some(p) => self.imp.picked.len() == 1 && self.imp.picked.contains(&p.id),
        }
    }

    fn blocked(&self, t: &MyThread, here: &HashSet<String>) -> Option<String> {
        if self.imp.this_board {
            here.contains(&t.thread_id).then(|| self.board.as_ref().map(|b| b.name.clone()).unwrap_or_default())
        } else {
            self.board_of_thread(&t.thread_id)
        }
    }

    /// Chats of the picked projects that match the search, newest first.
    pub fn import_chats(&self, cx: &App) -> Vec<ChatRow> {
        let query = self.inputs.imp_search.read(cx).value().trim().to_lowercase();
        let here = self.here_threads();
        self.threads
            .iter()
            .filter(|t| t.project_id.as_ref().is_some_and(|p| self.imp.picked.contains(p)))
            .filter(|t| query.is_empty() || t.title.to_lowercase().contains(&query))
            .map(|t| {
                let on = self.blocked(t, &here);
                ChatRow { ticked: on.is_none() && self.imp.ticked.contains(&t.thread_id), on, thread: t.clone() }
            })
            .collect()
    }

    pub fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connection.connected() {
            self.imp.after_connect = true;
            #[cfg(feature = "automation")]
            self.connect_by_hand(window, cx);
            return;
        }
        self.inputs.imp_search.update(cx, |s, cx| s.set_value("", window, cx));
        self.reset_sheet();
        cx.notify();
    }

    fn reset_sheet(&mut self) {
        let imp = &mut self.imp;
        imp.open = true;
        imp.step = 1;
        imp.sync = false;
        imp.this_board = false;
        imp.message = None;
        imp.ticked.clear();
        imp.picked.clear();
        // With one project there is nothing to pick.
        let rows = self.import_projects();
        if rows.len() == 1 {
            self.imp.picked.insert(rows[0].id.clone());
            self.import_next();
        }
    }

    pub fn open_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.board.as_ref().and_then(|b| b.project.clone()) else { return };
        self.inputs.imp_search.update(cx, |s, cx| s.set_value("", window, cx));
        let ticked = self.new_here().into_iter().map(|t| t.thread_id).collect();
        let imp = &mut self.imp;
        imp.open = true;
        imp.step = 2;
        imp.sync = true;
        imp.this_board = true;
        imp.message = None;
        imp.picked = BTreeSet::from([project.id]);
        imp.ticked = ticked;
        cx.notify();
    }

    /// From projects to chats: every chat of the picked projects that is on none of my boards is ticked.
    pub fn import_next(&mut self) {
        let ticked = self
            .threads
            .iter()
            .filter(|t| t.project_id.as_ref().is_some_and(|p| self.imp.picked.contains(p)))
            .filter(|t| self.board_of_thread(&t.thread_id).is_none())
            .map(|t| t.thread_id.clone())
            .collect();
        self.imp.ticked = ticked;
        self.imp.this_board = false;
        self.imp.step = 2;
    }

    pub fn close_import(&mut self, cx: &mut Context<Self>) {
        if self.imp.run.is_none() {
            self.imp.open = false;
            self.imp.message = None;
            cx.notify();
        }
    }

    pub fn import_not_now(&mut self, cx: &mut Context<Self>) {
        self.imp.saved.not_now = true;
        self.imp.after_connect = false;
        self.save_import(cx);
        cx.notify();
    }

    /// Called after each T3 Code poll: notes the open board's threads and opens the sheet after a connect.
    pub fn import_after_poll(&mut self, listed: bool, list_ms: u128, gone: std::collections::HashMap<String, &'static str>, cx: &mut Context<Self>) {
        self.imp.gone = gone;
        #[cfg(feature = "automation")]
        if self.connection == Connection::Disconnected && !self.imp.probing {
            self.imp.probing = true;
            let t3 = self.t3.clone();
            let task = cx.background_executor().spawn(async move { t3.reachable() });
            cx.spawn(async move |this, cx| {
                let reachable = task.await;
                this.update(cx, |s, cx| {
                    s.imp.probing = false;
                    if s.imp.reachable != reachable {
                        s.imp.reachable = reachable;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        if listed {
            if !self.imp.listed {
                self.imp.list_ms = Some(list_ms);
            }
            self.imp.listed = true;
        }
        if self.imp.after_connect && self.imp.listed && self.connection.connected() {
            self.imp.after_connect = false;
            self.reset_sheet();
        }
        if let (Some(r), Some(b), true) = (&self.room, &self.board, self.live) {
            let threads: BTreeSet<String> = self.here_threads().into_iter().collect();
            let rec = self.imp.saved.boards.entry(r.id.clone()).or_default();
            if rec.name != b.name || rec.threads != threads {
                rec.name = b.name.clone();
                rec.threads = threads;
                self.save_import(cx);
            }
        }
    }

    /// The chats the Import button brings in: ticked, shown by the search, and not already there.
    pub fn import_selection(&self, cx: &App) -> Vec<MyThread> {
        self.import_chats(cx).into_iter().filter(|r| r.ticked).map(|r| r.thread).collect()
    }

    pub fn start_import(&mut self, cx: &mut Context<Self>) {
        if self.imp.run.is_some() {
            return;
        }
        let chosen = self.import_selection(cx);
        if chosen.is_empty() {
            return;
        }
        let in_picked = |s: &Self, pid: &str| -> BTreeSet<String> {
            s.threads.iter().filter(|t| t.project_id.as_deref() == Some(pid)).map(|t| t.thread_id.clone()).collect()
        };
        let mut jobs = VecDeque::new();
        if self.imp.this_board && self.can_use_this_board() {
            let seen = self.imp.picked.iter().flat_map(|p| in_picked(self, p)).collect();
            jobs.push_back(Job { project: None, room: self.room.as_ref().map(|r| r.id.clone()), threads: chosen.iter().cloned().collect(), seen, origin: None, placed: 0, project_sent: true });
        } else {
            for row in self.import_projects().into_iter().filter(|r| self.imp.picked.contains(&r.id)) {
                let threads: VecDeque<MyThread> = chosen.iter().filter(|t| t.project_id.as_deref() == Some(row.id.as_str())).cloned().collect();
                if threads.is_empty() {
                    continue;
                }
                let seen = in_picked(self, &row.id);
                let title: String = row.title.chars().take(MAX_BOARD_NAME).collect();
                jobs.push_back(Job { project: Some(BoardProject { id: row.id, title }), room: None, threads, seen, origin: None, placed: 0, project_sent: false });
            }
        }
        let total = jobs.iter().map(|j| j.threads.len()).sum();
        self.imp.message = None;
        self.imp.run = Some(ImportRun { jobs, done: 0, total, creating: false, refused: self.last_refused.clone() });
        cx.spawn(async move |this, cx| {
            loop {
                if !this.update(cx, |s, cx| s.import_step(cx)).unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(1000)).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn import_stop(&mut self, why: String, cx: &mut Context<Self>) {
        let (done, total) = self.imp.run.as_ref().map(|r| (r.done, r.total)).unwrap_or_default();
        self.imp.run = None;
        self.imp.message = Some(format!("{why} {done} of {total} chats came in."));
        self.save_import(cx);
        cx.notify();
    }

    /// One tick of the import. Returns false when it is over.
    fn import_step(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut run) = self.imp.run.take() else { return false };
        let out = self.import_tick(&mut run, cx);
        self.imp.run = Some(run);
        let go = out == Ok(true);
        match out {
            Ok(true) => {}
            Ok(false) => {
                let n = self.imp.run.take().map_or(0, |r| r.done);
                self.imp.open = false;
                self.save_import(cx);
                self.toast(format!("Brought in {}", chats_word(n)), cx);
            }
            Err(why) => self.import_stop(why, cx),
        }
        cx.notify();
        go
    }

    /// Ok(true): more to do. Ok(false): all done. Err: stopped, with why.
    fn import_tick(&mut self, run: &mut ImportRun, cx: &mut Context<Self>) -> Result<bool, String> {
        if let Some(r) = self.last_refused.clone().filter(|r| Some(r) != run.refused.as_ref() && r["op"] == "card.add") {
            return Err(format!("The board refused a chat: {}.", r["reason"].as_str().unwrap_or("no reason given")));
        }
        let Some(job) = run.jobs.front_mut() else { return Ok(false) };
        let Some(room_id) = job.room.clone() else {
            if !run.creating {
                run.creating = true;
                let name = job.project.as_ref().map(|p| p.title.clone()).unwrap_or_default();
                self.import_create_board(name, cx)?;
            }
            return Ok(true);
        };
        // Wait for the job's board to open.
        if self.room.as_ref().map(|r| &r.id) != Some(&room_id) || !self.live || self.board.is_none() {
            return Ok(true);
        }
        if !job.project_sent {
            job.project_sent = true;
            let project = job.project.clone();
            if self.is_board_owner() && self.board.as_ref().and_then(|b| b.project.as_ref()) != project.as_ref() {
                self.send(Op::BoardProject { project }, cx);
            }
        }
        let board = self.board.as_ref().expect("checked above");
        let here = self.here_threads();
        let mut left = MAX_CARDS.saturating_sub(board.cards.len());
        // A tidy grid under every card already on the board.
        let (ox, oy) = *job.origin.get_or_insert_with(|| {
            let cards = self.threads_on_board();
            if cards.is_empty() {
                (0., 0.)
            } else {
                let x = cards.iter().map(|c| c.x).fold(f64::MAX, f64::min);
                let y = cards.iter().map(|c| c.y).fold(f64::MIN, f64::max);
                (x, y + CARD_H as f64 + 80.)
            }
        });
        let mut sent = 0;
        while sent < BATCH {
            let Some(t) = job.threads.pop_front() else { break };
            if here.contains(&t.thread_id) {
                run.done += 1;
                continue;
            }
            if left == 0 {
                return Err(format!("This board is full: a board holds at most {MAX_CARDS} cards."));
            }
            let (col, row) = ((job.placed % 4) as f64, (job.placed / 4) as f64);
            let card = ThreadCard {
                id: uuid::Uuid::new_v4().to_string(),
                kind: "thread".into(),
                x: ox + col * (CARD_W as f64 + 36.),
                y: oy + row * 200.,
                updated_at: t3::now_iso(),
                owner_id: self.my_id().into(),
                parent_id: None,
                title: t.title.chars().take(MAX_TITLE).collect(),
                goal: String::new(),
                t3: Some(T3Ref { environment_id: t.environment_id.clone(), thread_id: t.thread_id.clone(), spec_version: None }),
                facts: None,
                closed: None,
                assignee_id: None,
                spec: None,
                scope: CardScope::default(),
            };
            if !self.send(Op::CardAdd { card: card.to_json() }, cx) {
                job.threads.push_front(t);
                break;
            }
            job.placed += 1;
            run.done += 1;
            sent += 1;
            left -= 1;
        }
        if job.threads.is_empty() {
            let job = run.jobs.pop_front().expect("front exists");
            let rec = self.imp.saved.boards.entry(room_id).or_default();
            rec.seen.get_or_insert_with(BTreeSet::new).extend(job.seen);
            self.save_import(cx);
        }
        if sent > 0 {
            let _ = self.poll_wake.unbounded_send(());
        }
        Ok(true)
    }

    fn import_create_board(&mut self, name: String, cx: &mut Context<Self>) -> Result<(), String> {
        let service = self.active_room_url();
        let token = self.session_for_service(&service).map(|s| s.token.clone());
        let mode = self.create_sharing_mode;
        let lookup = if mode == SharingMode::Direct {
            Some(self.resolve_direct_lookup(self.create_direct_lookup, cx)?)
        } else {
            None
        };
        let task = cx.background_executor().spawn(async move { room::create_room(&service, &name, mode, lookup, token.as_deref()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                let Some(run) = s.imp.run.as_mut() else { return };
                run.creating = false;
                match result {
                    Ok(r) => {
                        if let Some(job) = run.jobs.front_mut() {
                            job.room = Some(r.id.clone());
                        }
                        s.imp.saved.boards.entry(r.id.clone()).or_default().name = r.name.clone();
                        s.save_room(r, cx);
                        s.refresh_service_state(cx);
                    }
                    Err(e) => {
                        let msg = match e {
                            CreateRoomError::LimitReached { message, .. } => message,
                            CreateRoomError::AuthRequired(m) | CreateRoomError::RateLimited(m) | CreateRoomError::Other(m) => m,
                        };
                        s.import_stop(format!("Could not make the board: {msg}."), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Ok(())
    }

    #[cfg(feature = "automation")]
    pub fn import_state(&self, cx: &App) -> Value {
        let imp = &self.imp;
        let chats: Vec<Value> = if imp.open && imp.step == 2 {
            self.import_chats(cx)
                .iter()
                .map(|r| json!({ "id": r.thread.thread_id, "title": r.thread.title, "ticked": r.ticked, "on": r.on, "status": status_word(&r.thread.status) }))
                .collect()
        } else {
            vec![]
        };
        let projects = self.import_projects();
        json!({
            "open": imp.open, "step": imp.step, "sync": imp.sync, "notNow": imp.saved.not_now,
            "offer": match self.import_offer() {
                Some(Offer::Connect) => json!({ "kind": "connect" }),
                Some(Offer::Count(n)) => json!({ "kind": "count", "count": n }),
                None => Value::Null,
            },
            "listed": imp.listed, "listMs": imp.list_ms, "chatCount": self.threads.len(), "unplaced": self.unplaced_chats(),
            "projects": projects.iter().map(|p| json!({ "id": p.id, "title": p.title, "chats": p.chats, "picked": imp.picked.contains(&p.id) })).collect::<Vec<_>>(),
            "chats": chats,
            "willImport": if imp.open { self.import_selection(cx).len() } else { 0 },
            "dest": if imp.this_board { "here" } else { "new" },
            "canUseThisBoard": self.can_use_this_board(),
            "progress": imp.run.as_ref().map(|r| json!({ "done": r.done, "total": r.total })),
            "message": imp.message,
            "syncNew": self.new_here().len(),
            "syncNewIds": self.new_here().iter().map(|t| t.thread_id.clone()).collect::<Vec<_>>(),
        })
    }
}
