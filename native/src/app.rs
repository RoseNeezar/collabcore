// The one app state entity: identity, room, board, T3 Code, and view state. Rendering lives in ui.rs.
use crate::board::*;
use crate::room::{self, RoomEvent, RoomLink};
use crate::store::{self, Rooms, SavedRoom};
use crate::t3::{self, Bridge, Model, MyThread, Project, T3, T3Error, T3Status};
use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const COLORS: [&str; 6] = ["#d6336c", "#0b7285", "#1864ab", "#2b8a3e", "#d9480f", "#6741d9"];
pub const CARD_W: f32 = 260.;

pub struct Config {
    pub data_dir: PathBuf,
    pub room_url: String,
    pub t3_origin: String,
}

#[derive(Default)]
pub struct Geometry {
    pub canvas: Bounds<Pixels>,
    pub cards: HashMap<String, Bounds<Pixels>>,
}

pub enum Gesture {
    Pan { last: Point<Pixels>, moved: bool },
    Card { id: String, start: Point<Pixels>, origin: (f64, f64), moved: bool },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Launch,
    Attach,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Picker {
    Project,
    Model,
}

pub struct Inputs {
    pub name: Entity<InputState>,
    pub board: Entity<InputState>,
    pub link: Entity<InputState>,
    pub title: Entity<InputState>,
    pub goal: Entity<TextareaState>,
    pub edit_title: Entity<InputState>,
    pub edit_goal: Entity<TextareaState>,
    pub reason: Entity<InputState>,
    pub search: Entity<InputState>,
}

pub struct CollabCore {
    cfg: Config,
    pub me: Option<Member>,
    pub room: Option<SavedRoom>,
    link: Option<RoomLink>,
    pub board: Option<Board>,
    pub online: Vec<String>,
    pub live: bool,
    t3: Arc<T3>,
    pub t3_status: T3Status,
    pub signing_in: bool,
    sign_in_cancel: Arc<AtomicBool>,
    pub threads: Vec<MyThread>,
    pub projects: Vec<Project>,
    pub models: Vec<Model>,
    bridge: Option<Bridge>,
    pub inputs: Inputs,
    _subs: Vec<Subscription>,
    pub pan: Point<f32>,
    pub zoom: f32,
    fitted: bool,
    pub center_selected: bool,
    pub geometry: Rc<RefCell<Geometry>>,
    pub gesture: Option<Gesture>,
    pub drag_pos: Option<(String, f64, f64)>,
    pub selected: Option<String>,
    pending_select: Option<String>,
    pub pending_edit_load: bool,
    pub dialog: Option<Option<String>>,
    pub tab: Tab,
    pub picker: Option<Picker>,
    pub project: Option<String>,
    pub model: Option<Model>,
    pub dropping: bool,
    pub busy: bool,
    pub copied: bool,
    pub toast: Option<(String, u64)>,
    toast_seq: u64,
    pub last_open_url: Option<String>,
}

fn input(window: &mut Window, cx: &mut Context<CollabCore>, placeholder: &str) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn textarea(window: &mut Window, cx: &mut Context<CollabCore>, placeholder: &str) -> Entity<TextareaState> {
    let placeholder = placeholder.to_string();
    cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8).placeholder(placeholder))
}

impl CollabCore {
    pub fn new(cfg: Config, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = Inputs {
            name: input(window, cx, "How teammates will see you"),
            board: input(window, cx, "e.g. Checkout revamp"),
            link: input(window, cx, "Paste the board link"),
            title: input(window, cx, "What is this thread for?"),
            goal: textarea(window, cx, "What does done look like?"),
            edit_title: input(window, cx, ""),
            edit_goal: textarea(window, cx, ""),
            reason: input(window, cx, "Optional"),
            search: input(window, cx, "Search by title"),
        };
        let mut subs = Vec::new();
        for state in [&inputs.name, &inputs.board, &inputs.link, &inputs.title, &inputs.edit_title, &inputs.reason, &inputs.search] {
            subs.push(cx.subscribe_in(state, window, |this: &mut Self, state, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.on_enter(state.entity_id(), window, cx);
                }
                cx.notify();
            }));
        }
        for state in [&inputs.goal, &inputs.edit_goal] {
            subs.push(cx.subscribe(state, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        let me: Option<Member> = store::read::<Option<Member>>(&cfg.data_dir, "identity.json");
        let rooms: Rooms = store::read(&cfg.data_dir, "rooms.json");
        let t3 = Arc::new(T3::new(cfg.t3_origin.clone(), cfg.data_dir.clone()));
        let mut app = CollabCore {
            cfg,
            me,
            room: None,
            link: None,
            board: None,
            online: vec![],
            live: false,
            t3,
            t3_status: T3Status::Offline("not started".into()),
            signing_in: false,
            sign_in_cancel: Arc::default(),
            threads: vec![],
            projects: vec![],
            models: vec![],
            bridge: Some(Bridge::default()),
            inputs,
            _subs: subs,
            pan: point(0., 0.),
            zoom: 1.,
            fitted: false,
            center_selected: false,
            geometry: Rc::default(),
            gesture: None,
            drag_pos: None,
            selected: None,
            pending_select: None,
            pending_edit_load: false,
            dialog: None,
            tab: Tab::Launch,
            picker: None,
            project: None,
            model: None,
            dropping: false,
            busy: false,
            copied: false,
            toast: None,
            toast_seq: 0,
            last_open_url: None,
        };
        if app.me.is_some()
            && let Some(r) = rooms.current()
        {
            app.open_room(r, cx);
        }
        app.start_poll(cx);
        app
    }

    pub fn my_id(&self) -> &str {
        self.me.as_ref().map(|m| m.id.as_str()).unwrap_or("")
    }

    pub fn threads_on_board(&self) -> Vec<ThreadCard> {
        let mut cards: Vec<ThreadCard> = self.board.iter().flat_map(|b| b.cards.values()).filter_map(ThreadCard::from_json).collect();
        if let Some((id, x, y)) = &self.drag_pos
            && let Some(c) = cards.iter_mut().find(|c| &c.id == id)
        {
            (c.x, c.y) = (*x, *y);
        }
        cards
    }

    pub fn card(&self, id: &str) -> Option<ThreadCard> {
        self.board.as_ref()?.cards.get(id).and_then(ThreadCard::from_json)
    }

    pub fn member(&self, id: &str) -> Option<&Member> {
        self.board.as_ref()?.members.get(id)
    }

    pub fn share_link(&self) -> Option<String> {
        self.room.as_ref().map(room::share_link)
    }

    pub fn toast(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((text.into(), seq));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            this.update(cx, |s, cx| {
                if s.toast.as_ref().is_some_and(|t| t.1 == seq) {
                    s.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn on_enter(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if id == self.inputs.name.entity_id() {
            self.submit_name(cx);
        } else if id == self.inputs.board.entity_id() {
            self.create_board(cx);
        } else if id == self.inputs.link.entity_id() {
            self.join_board(cx);
        } else if id == self.inputs.title.entity_id() {
            self.add_card(window, cx);
        } else if id == self.inputs.reason.entity_id() {
            self.close_card(CloseAs::Dropped, cx);
        }
    }

    pub fn submit_name(&mut self, cx: &mut Context<Self>) {
        let name: String = self.inputs.name.read(cx).value().trim().chars().take(60).collect();
        if name.is_empty() {
            return;
        }
        let pick = (uuid::Uuid::new_v4().as_u128() % COLORS.len() as u128) as usize;
        let me = Member {
            id: self.me.as_ref().map(|m| m.id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name,
            color: self.me.as_ref().map(|m| m.color.clone()).unwrap_or_else(|| COLORS[pick].into()),
        };
        if let Err(e) = store::write(&self.cfg.data_dir, "identity.json", &me) {
            return self.toast(e.to_string(), cx);
        }
        self.me = Some(me);
        cx.notify();
    }

    fn save_room(&mut self, r: SavedRoom, cx: &mut Context<Self>) {
        let mut rooms: Rooms = store::read(&self.cfg.data_dir, "rooms.json");
        rooms.rooms.retain(|x| x.id != r.id);
        rooms.rooms.push(r.clone());
        rooms.current = Some(r.id.clone());
        if let Err(e) = store::write(&self.cfg.data_dir, "rooms.json", &rooms) {
            self.toast(e.to_string(), cx);
        }
        self.open_room(r, cx);
    }

    pub fn create_board(&mut self, cx: &mut Context<Self>) {
        let name = self.inputs.board.read(cx).value().trim().to_string();
        if name.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        let service = self.cfg.room_url.clone();
        let task = cx.background_executor().spawn(async move { room::create_room(&service, &name) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(r) => s.save_room(r, cx),
                    Err(e) => s.toast(e, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn join_board(&mut self, cx: &mut Context<Self>) {
        let link = self.inputs.link.read(cx).value().to_string();
        if link.trim().is_empty() || self.busy {
            return;
        }
        let r = match room::parse_link(&link) {
            Ok(r) => r,
            Err(e) => return self.toast(e, cx),
        };
        self.busy = true;
        let task = cx.background_executor().spawn(async move { room::probe(&r).map(|_| r) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(r) => s.save_room(r, cx),
                    Err(e) => s.toast(e, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open_room(&mut self, r: SavedRoom, cx: &mut Context<Self>) {
        let Some(me) = self.me.clone() else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        self.link = Some(room::spawn(room::ws_url(&r), me, tx));
        self.room = Some(r);
        self.board = None;
        self.live = false;
        self.fitted = false;
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |s, cx| s.on_room(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn on_room(&mut self, ev: RoomEvent, cx: &mut Context<Self>) {
        match ev {
            RoomEvent::Open => {}
            RoomEvent::Message(ServerMessage::Snapshot { board, online }) => {
                self.board = Some(board);
                self.online = online;
                self.live = true;
            }
            RoomEvent::Message(ServerMessage::Op { op, .. }) => {
                if let Some(b) = self.board.as_mut() {
                    apply_op(b, &op);
                }
                if let Some(id) = self.pending_select.clone()
                    && self.card(&id).is_some()
                {
                    self.pending_select = None;
                    self.select(Some(id), None, cx);
                }
                if self.selected.as_ref().is_some_and(|id| self.card(id).is_none()) {
                    self.selected = None;
                }
            }
            RoomEvent::Message(ServerMessage::Presence { online }) => self.online = online,
            RoomEvent::Closed(reason) => {
                eprintln!("room: disconnected: {reason}");
                self.live = false;
            }
        }
        cx.notify();
    }

    pub fn send(&mut self, op: Op, cx: &mut Context<Self>) -> bool {
        match (&self.link, self.live) {
            (Some(link), true) => {
                link.send(&op);
                true
            }
            _ => {
                self.toast("Not connected to the board right now", cx);
                false
            }
        }
    }

    fn patch(&mut self, id: &str, patch: Value, cx: &mut Context<Self>) -> bool {
        let Value::Object(patch) = patch else { return false };
        self.send(Op::CardPatch { id: id.into(), patch }, cx)
    }

    /// Polls T3 Code every 3 s: reconnects, loads projects/models once, lists threads, and patches facts on my cards.
    fn start_poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let job = this.update(cx, |s, _| {
                    let bridge = s.bridge.take()?;
                    let board = s.board.clone().filter(|_| s.live);
                    Some((s.t3.clone(), bridge, board, s.my_id().to_string(), s.t3_status.clone(), s.projects.is_empty()))
                });
                let Ok(job) = job else { break };
                if let Some((t3, mut bridge, board, me, status, need_projects)) = job {
                    let out = cx
                        .background_executor()
                        .spawn(async move {
                            let mut status = status;
                            if status != T3Status::Connected {
                                status = t3.connect();
                            }
                            let mut result = PollResult { status, threads: None, catalog: None, patches: vec![] };
                            if result.status == T3Status::Connected {
                                let work = (|| -> Result<(), T3Error> {
                                    if need_projects {
                                        result.catalog = Some(t3::load_projects(&t3)?);
                                    }
                                    result.threads = Some(bridge.list(&t3)?);
                                    if let Some(board) = &board {
                                        result.patches = bridge.patches(&t3, board, &me)?;
                                    }
                                    Ok(())
                                })();
                                match work {
                                    Err(T3Error::NeedsAuth) => result.status = T3Status::NeedsAuth,
                                    Err(T3Error::Failed(e)) => {
                                        eprintln!("t3: {e}");
                                        if !t3.connected() {
                                            result.status = T3Status::Offline(e);
                                        }
                                    }
                                    Ok(()) => {}
                                }
                            }
                            (bridge, result)
                        })
                        .await;
                    let alive = this.update(cx, |s, cx| s.poll_done(out.0, out.1, cx));
                    if alive.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        })
        .detach();
    }

    fn poll_done(&mut self, bridge: Bridge, r: PollResult, cx: &mut Context<Self>) {
        self.bridge = Some(bridge);
        if !self.signing_in || r.status == T3Status::Connected {
            self.t3_status = r.status;
        }
        if let Some(threads) = r.threads {
            self.threads = threads;
        }
        if let Some((projects, models)) = r.catalog {
            self.projects = projects;
            self.models = models;
        }
        for (id, facts) in r.patches {
            let facts = serde_json::to_value(facts).unwrap_or(Value::Null);
            if !self.live {
                break;
            }
            self.patch(&id, json!({ "facts": facts }), cx);
        }
        cx.notify();
    }

    pub fn connect_t3(&mut self, cx: &mut Context<Self>) {
        if self.signing_in {
            return;
        }
        let t3 = self.t3.clone();
        if self.t3_status != T3Status::NeedsAuth {
            let task = cx.background_executor().spawn(async move { t3.connect() });
            cx.spawn(async move |this, cx| {
                let status = task.await;
                this.update(cx, |s, cx| {
                    s.t3_status = status;
                    cx.notify();
                })
                .ok();
            })
            .detach();
            return;
        }
        self.signing_in = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.sign_in_cancel = cancel.clone();
        cx.notify();
        let begin = cx.background_executor().spawn({
            let t3 = t3.clone();
            async move { t3.begin_sign_in() }
        });
        cx.spawn(async move |this, cx| {
            let result = match begin.await {
                Ok(_) if cancel.load(Ordering::Relaxed) => Err(t3::SIGN_IN_CANCELLED.to_string()),
                Ok((url, sign_in)) => {
                    cx.update(|cx| cx.open_url(&url));
                    cx.background_executor().spawn(async move { t3.finish_sign_in(sign_in, &cancel).map(|_| t3.connect()) }).await
                }
                Err(e) => Err(e),
            };
            this.update(cx, |s, cx| {
                s.signing_in = false;
                match result {
                    Ok(status) => s.t3_status = status,
                    Err(e) if e == t3::SIGN_IN_CANCELLED => {}
                    Err(e) => s.toast(format!("Couldn't connect T3 Code: {e}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops waiting for the browser; the sign-in task ends within a poll tick and puts Connect back.
    pub fn cancel_sign_in(&mut self) {
        self.sign_in_cancel.store(true, Ordering::Relaxed);
    }

    pub fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.share_link() else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        self.copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |s, cx| {
                s.copied = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open_dialog(&mut self, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = Some(parent);
        self.inputs.title.update(cx, |s, cx| s.set_value("", window, cx));
        self.inputs.goal.update(cx, |s, cx| s.set_value("", window, cx));
        self.inputs.title.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn add_card(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.dialog.clone() else { return };
        let title = self.inputs.title.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let goal = self.inputs.goal.read(cx).value().trim().to_string();
        let cards = self.threads_on_board();
        let (x, y) = match parent.as_ref().and_then(|p| cards.iter().find(|c| &c.id == p)) {
            Some(p) => {
                let siblings = cards.iter().filter(|c| c.parent_id.as_deref() == Some(p.id.as_str())).count() as f64;
                (p.x + siblings * 300., p.y + 240.)
            }
            None => {
                let c = self.geometry.borrow().canvas;
                let (w, h) = (f32::from(c.size.width), f32::from(c.size.height));
                (((w / 2. - self.pan.x) / self.zoom - 130.).round() as f64, ((h / 2. - self.pan.y) / self.zoom - 60.).round() as f64)
            }
        };
        let card = ThreadCard {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "thread".into(),
            x,
            y,
            updated_at: t3::now_iso(),
            owner_id: self.my_id().into(),
            parent_id: parent,
            title,
            goal,
            t3: None,
            facts: None,
            closed: None,
        };
        let id = card.id.clone();
        if self.send(Op::CardAdd { card: card.to_json() }, cx) {
            self.pending_select = Some(id);
            self.dialog = None;
        }
        cx.notify();
    }

    pub fn select(&mut self, id: Option<String>, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.center_selected = id.is_some() && id != self.selected;
        self.selected = id.clone();
        self.dropping = false;
        self.picker = None;
        self.tab = Tab::Launch;
        match window {
            Some(window) => self.load_edit(window, cx),
            None => self.pending_edit_load = true,
        }
        cx.notify();
    }

    pub fn load_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_edit_load = false;
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        self.inputs.edit_title.update(cx, |s, cx| s.set_value(card.title.clone(), window, cx));
        self.inputs.edit_goal.update(cx, |s, cx| s.set_value(card.goal.clone(), window, cx));
        self.inputs.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.inputs.reason.update(cx, |s, cx| s.set_value("", window, cx));
    }

    pub fn save_edits(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let title = self.inputs.edit_title.read(cx).value().trim().to_string();
        if title.is_empty() {
            return self.toast("Give the thread a title", cx);
        }
        let goal = self.inputs.edit_goal.read(cx).value().trim().to_string();
        self.patch(&id, json!({ "title": title, "goal": goal, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn close_card(&mut self, how: CloseAs, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let reason = match how {
            CloseAs::Done => None,
            CloseAs::Dropped => Some(self.inputs.reason.read(cx).value().trim().to_string()).filter(|r| !r.is_empty()),
        };
        let closed = Closed { as_: how, reason, by: self.my_id().into(), at: t3::now_iso() };
        self.dropping = false;
        self.patch(&id, json!({ "closed": closed, "updatedAt": closed.at }), cx);
    }

    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        self.patch(&id, json!({ "closed": null, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn attach(&mut self, thread: MyThread, cx: &mut Context<Self>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        if card.owner_id != self.my_id() || card.t3.is_some() {
            return;
        }
        let t3 = T3Ref { environment_id: thread.environment_id, thread_id: thread.thread_id };
        self.patch(&card.id, json!({ "t3": t3, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn launch(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        let (Some(project), Some(model)) = (self.chosen_project(), self.chosen_model()) else { return };
        if card.owner_id != self.my_id() || card.t3.is_some() || self.busy {
            return;
        }
        let message = self.board.as_ref().map(|b| launch_message(b, &card)).unwrap_or_default();
        self.busy = true;
        cx.notify();
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move {
            t3::launch(&t3, &mut Bridge::default(), &card.id, &project.id, &card.title, &message, &model).map(|r| (card.id, r))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((id, (t3, facts))) => {
                        let at = facts.seen_at.clone();
                        s.patch(&id, json!({ "t3": t3, "facts": facts, "updatedAt": at }), cx);
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn chosen_project(&self) -> Option<Project> {
        let by_id = self.project.as_ref().and_then(|id| self.projects.iter().find(|p| &p.id == id));
        by_id.or(self.projects.first()).cloned()
    }

    pub fn chosen_model(&self) -> Option<Model> {
        let picked = self.model.as_ref().filter(|m| self.models.contains(m));
        picked.or(self.models.first()).cloned()
    }

    pub fn open_in_t3(&mut self, cx: &mut Context<Self>) {
        let Some(t3) = self.selected.clone().and_then(|id| self.card(&id)).and_then(|c| c.t3) else { return };
        let link = thread_link(&t3);
        eprintln!("open_url {link}");
        self.last_open_url = Some(link.clone());
        if std::env::var_os("COLLABCORE_NO_OPEN_URL").is_none() {
            cx.open_url(&link);
        }
        cx.notify();
    }

    /// The side panel takes the right of the window, so bring a newly selected card to the middle of the canvas left of it
    /// (the web client's setCenter on selection).
    pub fn center_on_selected(&mut self, canvas: Size<Pixels>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        self.center_selected = false;
        let height = self.geometry.borrow().cards.get(&card.id).map_or(160., |b| f32::from(b.size.height) / self.zoom);
        self.pan = point(
            f32::from(canvas.width) / 2. - (card.x as f32 + CARD_W / 2.) * self.zoom,
            f32::from(canvas.height) / 2. - (card.y as f32 + height / 2.) * self.zoom,
        );
    }

    /// Frames the cards the first time a board shows, like React Flow's fitView({maxZoom: 1, padding: 0.3}).
    pub fn fit_if_needed(&mut self, canvas: Bounds<Pixels>) -> bool {
        if self.fitted || self.board.is_none() || canvas.size.width <= px(0.) {
            return false;
        }
        self.fitted = true;
        let cards = self.threads_on_board();
        let (w, h) = (f32::from(canvas.size.width), f32::from(canvas.size.height));
        if cards.is_empty() {
            (self.zoom, self.pan) = (1., point(0., 0.));
            return true;
        }
        let min_x = cards.iter().map(|c| c.x).fold(f64::MAX, f64::min) as f32;
        let min_y = cards.iter().map(|c| c.y).fold(f64::MAX, f64::min) as f32;
        let max_x = cards.iter().map(|c| c.x).fold(f64::MIN, f64::max) as f32 + CARD_W;
        let max_y = cards.iter().map(|c| c.y).fold(f64::MIN, f64::max) as f32 + 160.;
        let (bw, bh) = (max_x - min_x, max_y - min_y);
        let zoom = (w / (bw * 1.3)).min(h / (bh * 1.3)).clamp(0.2, 1.);
        self.zoom = zoom;
        self.pan = point(w / 2. - (min_x + bw / 2.) * zoom, h / 2. - (min_y + bh / 2.) * zoom);
        true
    }

    /// What the automation hook reports: the state the screens are rendered from.
    #[cfg(feature = "automation")]
    pub fn automation_state(&self, cx: &App) -> Value {
        let canvas = self.geometry.borrow().canvas;
        let screen = if self.me.is_none() {
            "name"
        } else if self.room.is_none() {
            "pick"
        } else if self.board.is_none() {
            "opening"
        } else {
            "board"
        };
        let name_of = |id: &str| self.member(id).map(|m| m.name.clone());
        let cards: Vec<Value> = self
            .threads_on_board()
            .iter()
            .map(|c| {
                json!({
                    "id": c.id, "title": c.title, "goal": c.goal, "owner": name_of(&c.owner_id), "status": status_of(c).label(),
                    "progress": progress_of(c), "latest": c.facts.as_ref().and_then(|f| f.latest.as_ref()).map(|l| l.text.clone()),
                    "x": c.x, "y": c.y, "parentId": c.parent_id, "link": c.t3.as_ref().map(thread_link), "threadId": c.t3.as_ref().map(|t| t.thread_id.clone()),
                })
            })
            .collect();
        json!({
            "screen": screen, "me": self.me, "board": self.board.as_ref().map(|b| b.name.clone()), "live": self.live,
            "t3": match &self.t3_status { T3Status::Connected => "connected".to_string(), T3Status::NeedsAuth => "needs-auth".into(), T3Status::Offline(e) => format!("offline: {e}") },
            "online": self.online.iter().filter_map(|id| name_of(id)).collect::<Vec<_>>(),
            "cards": cards, "selected": self.selected, "dialog": self.dialog.is_some(), "copied": self.copied,
            "toast": self.toast.as_ref().map(|t| t.0.clone()), "shareLink": self.share_link(), "lastOpenUrl": self.last_open_url,
            "clipboard": cx.read_from_clipboard().and_then(|c| c.text()), "threads": self.threads.len(), "models": self.models.len(),
            "projects": self.projects.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), "zoom": self.zoom, "pan": [self.pan.x, self.pan.y],
            "canvas": [f32::from(canvas.origin.x), f32::from(canvas.origin.y), f32::from(canvas.size.width), f32::from(canvas.size.height)],
            "signingIn": self.signing_in,
            "modelKeys": self.models.iter().map(|m| format!("{}/{}", m.instance_id, m.model)).collect::<Vec<_>>(),
            "chosenProject": self.chosen_project().map(|p| p.name), "chosenModel": self.chosen_model().map(|m| format!("{}/{}", m.instance_id, m.model)),
        })
    }
}

struct PollResult {
    status: T3Status,
    threads: Option<Vec<MyThread>>,
    catalog: Option<(Vec<Project>, Vec<Model>)>,
    patches: Vec<(String, ThreadFacts)>,
}

/// The first message of a launched thread: its goal, then what it is part of (index.ts launchMessage).
pub fn launch_message(board: &Board, card: &ThreadCard) -> String {
    let goal = card.goal.trim();
    let mut lines = vec![format!("Goal: {}", if goal.is_empty() { card.title.as_str() } else { goal })];
    let mut seen = vec![card.id.clone()];
    let mut parent = card.parent_id.clone();
    while let Some(p) = parent.as_ref().and_then(|id| board.cards.get(id)).and_then(ThreadCard::from_json) {
        if seen.contains(&p.id) {
            break;
        }
        seen.push(p.id.clone());
        let goal = p.goal.trim();
        lines.push(format!("This is part of: {}{}", p.title, if goal.is_empty() { String::new() } else { format!(": {goal}") }));
        parent = p.parent_id.clone();
    }
    lines.join("\n")
}
