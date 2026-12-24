// The one app state entity: identity, room, board, T3 Code, and view state. Rendering lives in ui.rs.
use crate::board::*;
use crate::context_adapter::{
    AdapterError, ContextSearchHit, MAX_AGENT_TEXT_CHARS, McpSupport, NormalizedContext, adapter_for, cap_text,
    text_preview,
};
use crate::mcp::{self, McpError, McpSession};
use crate::room::{self, AccountUsage, CreateRoomError, RoomEvent, RoomLink, ServiceConfig};
use crate::sharing::{self, ContentTransport, FetchAvailability, FetchRequest};
use crate::store::{
    self, AppSettings, ContextAuthMap, FetchedHashes, LocalFiles, RoomAccountStore, RoomSession, Rooms, SavedRoom,
};
use crate::t3::{self, Bridge, Model, MyThread, Project, SignIn, T3, T3Error, T3McpServer, T3Status};
use crate::webview::{self, Pending, Probe, ThreadView};
use chrono::Utc;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const COLORS: [&str; 6] = ["#F5A04C", "#8C9BFF", "#4FD3A6", "#F07FB0", "#E2D05C", "#6FC3F0"];
pub const CARD_W: f32 = 224.;
/// A fitted tree starts this far under the canvas top (the "N threads" label sits above it) and stops above the New thread button.
const FIT_TOP: f32 = 78.;
const FIT_BOTTOM: f32 = 72.;
const FIT_SIDE: f32 = 24.;
pub const CARD_H: f32 = 160.;

const LINK_EXPIRED: &str = "That link has expired or was already used. Create a new one in T3 Code.";
const NO_AUTO_LINK: &str = "Could not create a link automatically. Paste one from T3 Code.";
const NOT_RUNNING: &str = "T3 Code isn't running. Open it, then try again.";
pub const MUST_REVIEW_FIRST: &str = "A must-review notice waits in the inbox. Pull it into the thread before you mark this done.";

/// Where CollabCore stands with the user's T3 Code. NeedsLink, Pairing and AwaitingApproval show the connect screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    /// Not known yet, or being checked again.
    Checking,
    /// No working sign-in; the rail offers Connect.
    Disconnected,
    /// The connect screen asks for a link from T3 Code.
    NeedsLink { error: Option<String> },
    /// The web view is signing in to T3 Code (with a pasted link, or checking it already is).
    Pairing,
    /// T3 Code's approval page is open in the web view, waiting for the user's choice.
    AwaitingApproval,
    Connected { can_launch: bool },
    Failed { reason: String },
}

impl Connection {
    pub fn connected(&self) -> bool {
        matches!(self, Connection::Connected { .. })
    }

    pub fn connecting(&self) -> bool {
        matches!(self, Connection::NeedsLink { .. } | Connection::Pairing | Connection::AwaitingApproval)
    }
}

pub struct Config {
    pub data_dir: PathBuf,
    pub room_url: String,
    pub t3_origin: String,
}

#[derive(Default)]
pub struct Geometry {
    pub canvas: Bounds<Pixels>,
    pub zoom: f32,
    pub cards: HashMap<String, Bounds<Pixels>>,
}

pub enum Gesture {
    Pan { last: Point<Pixels>, moved: bool },
    Card { id: String, start: Point<Pixels>, origin: (f64, f64), moved: bool },
}

#[derive(Clone, Copy, PartialEq)]
pub enum BoardView {
    ForYou,
    Map,
    Lanes,
    Context,
    Decisions,
    Screens,
    Questions,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContextMenuTarget {
    Thread(String),
    Board,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenu {
    pub target: ContextMenuTarget,
    pub from_strip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentContextNote {
    pub kind: &'static str,
    pub message: String,
    pub connector: Option<String>,
    pub agent: Option<String>,
}

pub(crate) enum AgentFetchPlan {
    CardThread { thread_id: String },
    ChosenModel(t3::AgentTarget),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContextForm {
    pub source: ContextSource,
    pub thread_id: Option<String>,
    pub fallback_reason: Option<String>,
    pub resolving: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceConnectStage {
    Discovering,
    SigningIn,
}

#[derive(Clone, Debug)]
pub struct SourceConnect {
    pub source: ContextSource,
    pub target: ContextMenuTarget,
    pub stage: SourceConnectStage,
}

#[derive(Clone, Debug)]
pub struct ContextPicker {
    pub source: ContextSource,
    pub thread_id: Option<String>,
    pub loading: bool,
    pub picking: Option<String>,
    pub hits: Vec<ContextSearchHit>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Launch,
    Attach,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Picker {
    Project,
    Model,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DirectLookupChoice {
    #[default]
    Default,
    Custom,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitNotice {
    pub code: String,
    pub message: String,
    pub used: Option<u64>,
    pub limit: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct RoomSignIn {
    pub stage: SourceConnectStage,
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
    pub t3_link: Entity<InputState>,
    pub note: Entity<InputState>,
    pub context_url: Entity<InputState>,
    pub context_title: Entity<InputState>,
    pub context_search: Entity<InputState>,
    pub direct_lookup_server: Entity<InputState>,
    pub room_url: Entity<InputState>,
    pub summary: Entity<InputState>,
    pub spec: Entity<TextareaState>,
    pub map_url: Entity<InputState>,
    pub proposal_change: Entity<InputState>,
    pub proposal_reason: Entity<InputState>,
    pub proposal_target: Entity<InputState>,
    pub reply: Entity<InputState>,
    pub why: Entity<InputState>,
    pub decision_text: Entity<InputState>,
    pub decision_why: Entity<InputState>,
    pub endpoint: Entity<InputState>,
    pub imp_search: Entity<InputState>,
    pub region_label: Entity<InputState>,
    pub q_note: Entity<InputState>,
    pub q_decision: Entity<InputState>,
    pub region_endpoint: Entity<InputState>,
    pub paste_url: Entity<InputState>,
}

pub struct CollabCore {
    pub cfg: Config,
    pub settings: AppSettings,
    pub account_store: RoomAccountStore,
    pub service_config: Option<ServiceConfig>,
    pub account_usage: Option<AccountUsage>,
    pub room_sign_in: Option<RoomSignIn>,
    room_sign_in_cancel: Arc<AtomicBool>,
    pub room_settings_open: bool,
    pub room_settings_custom: bool,
    pub room_settings_error: Option<String>,
    pub room_settings_busy: bool,
    pub limit_notice: Option<LimitNotice>,
    pub board_expiry: Option<BoardExpiry>,
    pub board_expired: bool,
    pub skip_welcome_sign_in: bool,
    pub pending_clear_board_input: bool,
    pub me: Option<Member>,
    pub room: Option<SavedRoom>,
    pub saved_rooms: Vec<SavedRoom>,
    link: Option<RoomLink>,
    pub board: Option<Board>,
    pub online: Vec<String>,
    pub live: bool,
    pub room_error: Option<String>,
    /// The room refused this install's member id (another install holds it); the app stops retrying.
    pub member_refused: bool,
    pub update_required: bool,
    /// A newer release found by the self-updater, and whether it is being installed.
    pub update: Option<crate::update::Update>,
    pub update_busy: bool,
    pub pending_ops: Vec<Op>,
    pub(crate) t3: Arc<T3>,
    pub connection: Connection,
    connect_cancel: Arc<AtomicBool>,
    pub(crate) poll_wake: UnboundedSender<()>,
    watch_stop: Arc<AtomicBool>,
    watching: bool,
    pub threads: Vec<MyThread>,
    pub projects: Vec<Project>,
    pub models: Vec<Model>,
    bridge: Option<Bridge>,
    pub inputs: Inputs,
    _subs: Vec<Subscription>,
    pub pan: Point<f32>,
    pub zoom: f32,
    fit_passes: u8,
    fit_window: Size<Pixels>,
    pub hand_moved: bool,
    pub center_selected: bool,
    pub geometry: Rc<RefCell<Geometry>>,
    pub gesture: Option<Gesture>,
    pub drag_pos: Option<(String, f64, f64)>,
    pub selected: Option<String>,
    pending_select: Option<String>,
    pub pending_edit_load: bool,
    pub dialog: Option<Option<String>>,
    pub view: BoardView,
    pub header_drag: bool,
    pub tab: Tab,
    pub picker: Option<Picker>,
    pub project: Option<String>,
    pub model: Option<Model>,
    pub dropping: bool,
    /// The open ask form's recipient: None while closed, Some(None) for anyone on the board.
    pub asking: Option<Option<String>>,
    pub editing: bool,
    pub history_all: bool,
    pub busy: bool,
    pub copied: bool,
    /// What the app copied when COLLABCORE_NO_CLIPBOARD keeps it off the system clipboard (e2e runs).
    pub last_copied: Option<String>,
    pub toast: Option<(String, u64)>,
    toast_seq: u64,
    pub last_open_url: Option<String>,
    pub thread_view: Option<ThreadView>,
    pub context_menu: Option<ContextMenu>,
    pub context_form: Option<ContextForm>,
    pub context_picker: Option<ContextPicker>,
    pub source_connect: Option<SourceConnect>,
    source_connect_cancel: Arc<AtomicBool>,
    pub context_auth: ContextAuthMap,
    pub local_files: LocalFiles,
    pub fetched_hashes: FetchedHashes,
    pub local_text_ids: HashSet<String>,
    pub local_text_previews: HashMap<String, String>,
    pub agent_fetching_context: HashMap<String, String>,
    agent_fetch_cancels: HashMap<String, Arc<AtomicBool>>,
    pub context_agent_notes: HashMap<String, AgentContextNote>,
    pub create_sharing_mode: SharingMode,
    pub create_direct_lookup: DirectLookupChoice,
    pub board_sharing_picker: Option<SharingMode>,
    pub upgrade_direct_lookup: DirectLookupChoice,
    pub(crate) transport: Option<Arc<dyn ContentTransport>>,
    pub sharing_context: HashSet<String>,
    pub fetching_context: HashSet<String>,
    pub context_fetch_errors: HashMap<String, String>,
    pub pending_send_context: HashSet<(String, String)>,
    pub sending_context: HashSet<(String, String)>,
    pub refreshing_context: HashSet<String>,
    pub pending_form_prefill: Option<(String, String, String)>,
    pub pending_picker_focus: Option<String>,
    pub t3_mcp_servers: Vec<T3McpServer>,
    pub last_launch_message: Option<String>,
    pub last_send_context_message: Option<String>,
    /// The last `refused` reply from the room: op, id, reason.
    pub last_refused: Option<Value>,
    /// What the last Pull sent into a thread.
    pub last_pull_message: Option<String>,
    pub pulling: HashSet<String>,
    /// The card whose delete waits for a confirm click.
    pub deleting: Option<String>,
    /// The card whose Mark done waits for its summary.
    pub finishing: Option<String>,
    pub editing_spec: bool,
    pub assigning: bool,
    /// Assignee picked in the new-thread dialog.
    pub dialog_assignee: Option<String>,
    pub board_project_open: bool,
    pub maps: crate::maps::MapsUi,
    pub props: crate::proposals::ProposalsUi,
    pub imp: crate::import::ImportUi,
    pub screens: crate::screens::ScreensUi,
    pub questions: crate::ledger::QuestionsUi,
    pub paste: crate::paste::PasteUi,
    pub nav: crate::nav_ui::NavUi,
    pub skill: crate::skill::SkillUi,
    pub engine: crate::engine::EngineState,
    /// The card whose thread fills the window.
    pub open_thread: Option<String>,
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
            t3_link: input(window, cx, "Paste the link from T3 Code"),
            note: input(window, cx, "A short note"),
            context_url: input(window, cx, "https://..."),
            context_title: input(window, cx, "Title (optional)"),
            context_search: input(window, cx, "Search..."),
            direct_lookup_server: input(window, cx, "lookup.example.com:3478"),
            room_url: input(window, cx, "https://collabcore-room.your-team.workers.dev"),
            summary: input(window, cx, "What got done"),
            spec: textarea(window, cx, "What every branch must follow"),
            map_url: input(window, cx, "Paste a Notion page, Google Drive folder or Figma file link"),
            proposal_change: input(window, cx, "e.g. Add a currency field to POST /quotes"),
            proposal_reason: input(window, cx, "What it fixes or makes possible"),
            proposal_target: input(window, cx, "e.g. DELETE /quotes/{id}"),
            reply: input(window, cx, "Your reply"),
            why: input(window, cx, "Why"),
            decision_text: input(window, cx, "e.g. Amounts stay in cents"),
            decision_why: input(window, cx, "e.g. Agreed in the Tuesday planning meeting"),
            endpoint: input(window, cx, "e.g. POST /quotes"),
            imp_search: input(window, cx, "Search chats"),
            region_label: input(window, cx, "e.g. Quotation"),
            q_note: input(window, cx, "Anything to add (optional)"),
            q_decision: input(window, cx, "e.g. The summary layout is final. Agreed on the Tuesday call."),
            region_endpoint: input(window, cx, "e.g. POST /quotes"),
            paste_url: input(window, cx, "Paste a link: Notion, Figma, Drive, any page"),
        };
        let mut subs = Vec::new();
        for state in [
            &inputs.name,
            &inputs.board,
            &inputs.link,
            &inputs.title,
            &inputs.edit_title,
            &inputs.reason,
            &inputs.search,
            &inputs.t3_link,
            &inputs.note,
            &inputs.context_url,
            &inputs.context_title,
            &inputs.context_search,
            &inputs.direct_lookup_server,
            &inputs.room_url,
            &inputs.summary,
            &inputs.proposal_change,
            &inputs.proposal_reason,
            &inputs.proposal_target,
            &inputs.reply,
            &inputs.why,
            &inputs.decision_text,
            &inputs.decision_why,
            &inputs.endpoint,
            &inputs.imp_search,
            &inputs.q_note,
            &inputs.q_decision,
            &inputs.paste_url,
        ] {
            subs.push(cx.subscribe_in(state, window, |this: &mut Self, state, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.on_enter(state.entity_id(), window, cx);
                }
                cx.notify();
            }));
        }
        for state in [&inputs.goal, &inputs.edit_goal, &inputs.spec] {
            subs.push(cx.subscribe(state, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        let settings: AppSettings = store::read(&cfg.data_dir, "settings.json");
        let account_store: RoomAccountStore = store::read(&cfg.data_dir, "account.json");
        let me: Option<Member> = store::read::<Option<Member>>(&cfg.data_dir, "identity.json");
        let rooms: Rooms = store::read_rooms(&cfg.data_dir);
        let saved_rooms = rooms.rooms.clone();
        let local_files: LocalFiles = store::read(&cfg.data_dir, "context-files.json");
        let fetched_hashes: FetchedHashes = store::read(&cfg.data_dir, "fetched-context.json");
        let context_auth: ContextAuthMap = store::read(&cfg.data_dir, "context-auth.json");
        let mut local_text_ids = HashSet::new();
        let mut local_text_previews = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(cfg.data_dir.join("context-cache")) {
            for entry in entries.flatten() {
                if let Some(id) = entry.file_name().to_str().and_then(|n| n.strip_suffix(".md")).map(String::from) {
                    if let Ok(text) = std::fs::read_to_string(entry.path())
                        && let Some(prev) = text_preview(&text)
                    {
                        local_text_previews.insert(id.clone(), prev);
                    }
                    local_text_ids.insert(id);
                }
            }
        }
        let t3 = Arc::new(T3::new(cfg.t3_origin.clone(), cfg.data_dir.clone()));
        let (poll_wake, wake_rx) = futures::channel::mpsc::unbounded();
        let room_settings_custom = settings.custom_room_url.is_some();
        let mut app = CollabCore {
            cfg,
            settings,
            account_store,
            service_config: None,
            account_usage: None,
            room_sign_in: None,
            room_sign_in_cancel: Arc::default(),
            room_settings_open: false,
            room_settings_custom,
            room_settings_error: None,
            room_settings_busy: false,
            limit_notice: None,
            board_expiry: None,
            board_expired: false,
            skip_welcome_sign_in: false,
            pending_clear_board_input: false,
            me,
            room: None,
            saved_rooms,
            link: None,
            board: None,
            online: vec![],
            live: false,
            room_error: None,
            member_refused: false,
            update_required: false,
            update: None,
            update_busy: false,
            pending_ops: vec![],
            t3,
            connection: Connection::Checking,
            connect_cancel: Arc::default(),
            poll_wake,
            watch_stop: Arc::default(),
            watching: false,
            threads: vec![],
            projects: vec![],
            models: vec![],
            bridge: Some(Bridge::default()),
            inputs,
            _subs: subs,
            pan: point(0., 0.),
            zoom: 1.,
            fit_passes: 0,
            fit_window: Size::default(),
            hand_moved: false,
            center_selected: false,
            geometry: Rc::default(),
            gesture: None,
            drag_pos: None,
            selected: None,
            pending_select: None,
            pending_edit_load: false,
            dialog: None,
            view: BoardView::Map,
            header_drag: false,
            tab: Tab::Launch,
            picker: None,
            project: None,
            model: None,
            dropping: false,
            asking: None,
            editing: false,
            history_all: false,
            busy: false,
            copied: false,
            last_copied: None,
            toast: None,
            toast_seq: 0,
            last_open_url: None,
            thread_view: None,
            context_menu: None,
            context_form: None,
            context_picker: None,
            source_connect: None,
            source_connect_cancel: Arc::default(),
            context_auth,
            local_files,
            fetched_hashes,
            local_text_ids,
            local_text_previews,
            agent_fetching_context: HashMap::new(),
            agent_fetch_cancels: HashMap::new(),
            context_agent_notes: HashMap::new(),
            create_sharing_mode: SharingMode::Direct,
            create_direct_lookup: DirectLookupChoice::Default,
            board_sharing_picker: None,
            upgrade_direct_lookup: DirectLookupChoice::Default,
            transport: None,
            sharing_context: HashSet::new(),
            fetching_context: HashSet::new(),
            context_fetch_errors: HashMap::new(),
            pending_send_context: HashSet::new(),
            sending_context: HashSet::new(),
            refreshing_context: HashSet::new(),
            pending_form_prefill: None,
            pending_picker_focus: None,
            t3_mcp_servers: vec![],
            last_launch_message: None,
            last_send_context_message: None,
            last_refused: None,
            last_pull_message: None,
            pulling: HashSet::new(),
            deleting: None,
            finishing: None,
            editing_spec: false,
            assigning: false,
            dialog_assignee: None,
            board_project_open: false,
            maps: crate::maps::MapsUi::default(),
            props: crate::proposals::ProposalsUi::default(),
            imp: crate::import::ImportUi::default(),
            screens: crate::screens::ScreensUi::default(),
            questions: Default::default(),
            paste: Default::default(),
            nav: Default::default(),
            skill: Default::default(),
            engine: crate::engine::EngineState::Starting,
            open_thread: None,
        };
        app.imp = crate::import::ImportUi::load(&app.cfg.data_dir);
        app.maps.pull = crate::pull_server::start(&app.cfg.data_dir);
        app.start_proposal_inbox(cx);
        app.maps.models = store::read(&app.cfg.data_dir, "map-models.json");
        app.maps.cut = store::read(&app.cfg.data_dir, "map-cut.json");
        if app.me.is_some()
            && let Some(r) = rooms.current()
        {
            app.open_room(r, cx);
        }
        // Prewarm the hidden web view only for an app that has connected before: an app that never connects keeps
        // no web view (teammates viewing summary cards never spawn WebKit). When a token is already saved, defer
        // prewarming past startup so signed-in startup stays fast.
        if app.t3.has_connected_before() {
            if !app.t3.has_token() {
                cx.defer_in(window, |s, window, cx| {
                    let _ = s.prewarm_web_view(window, cx);
                });
            } else {
                let win = window.window_handle();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(600)).await;
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |s, cx| {
                            let _ = s.prewarm_web_view(window, cx);
                        });
                    });
                })
                .detach();
            }
        }
        app.refresh_service_state(cx);
        app.start_poll(wake_rx, cx);
        app.start_update_checks(cx);
        app
    }

    pub fn active_room_url(&self) -> String {
        self.settings
            .custom_room_url
            .clone()
            .unwrap_or_else(|| self.cfg.room_url.clone())
            .trim_end_matches('/')
            .to_string()
    }

    pub fn is_using_custom_room(&self) -> bool {
        self.settings.custom_room_url.is_some()
    }

    pub fn current_session(&self) -> Option<&RoomSession> {
        let origin = self.active_room_url();
        self.account_store.sessions.get(&origin)
    }

    pub fn session_for_service(&self, service: &str) -> Option<&RoomSession> {
        self.account_store.sessions.get(service.trim_end_matches('/'))
    }

    pub fn auth_required(&self) -> bool {
        self.service_config.as_ref().is_some_and(|c| c.auth_required)
    }

    pub fn stored_mode_enabled(&self) -> bool {
        self.service_config.as_ref().is_some_and(|c| c.stored_mode_enabled)
    }

    pub fn refresh_service_state(&mut self, cx: &mut Context<Self>) {
        let service = self.active_room_url();
        let token = self.account_store.sessions.get(&service).map(|s| s.token.clone());
        let svc_bg = service.clone();
        let tok_bg = token.clone();
        let task = cx.background_executor().spawn(async move {
            let cfg = room::fetch_service_config(&svc_bg).ok();
            let acct = match tok_bg {
                Some(tok) => room::fetch_account(&svc_bg, &tok).ok(),
                None => None,
            };
            (cfg, acct)
        });
        cx.spawn(async move |this, cx| {
            let (cfg, acct) = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.active_room_url() != service {
                    return;
                }
                if let Some(c) = cfg {
                    s.service_config = Some(c);
                }
                if let Some(acct_res) = acct {
                    match acct_res {
                        Some(summary) => {
                            s.account_usage = Some(summary.usage);
                            if let Some(sess) = s.account_store.sessions.get_mut(&service) {
                                sess.account = summary.account.clone();
                                let _ = store::write(&s.cfg.data_dir, "account.json", &s.account_store);
                            }
                        }
                        None => {
                            // Token expired or rejected by this room service.
                            if s.account_store.sessions.remove(&service).is_some() {
                                let _ = store::write(&s.cfg.data_dir, "account.json", &s.account_store);
                            }
                            s.account_usage = None;
                        }
                    }
                } else if token.is_none() {
                    s.account_usage = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_room_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.room_sign_in.is_some() {
            return;
        }
        if let Err(e) = self.web_view(window, cx) {
            return self.toast(format!("Couldn't open sign in view ({e})"), cx);
        }
        let service = self.active_room_url();
        let cancel = Arc::new(AtomicBool::new(false));
        self.room_sign_in_cancel = cancel.clone();
        self.room_sign_in = Some(RoomSignIn { stage: SourceConnectStage::Discovering });
        cx.notify();

        let begin_service = service.clone();
        let begin_task = cx.background_executor().spawn(async move { room::begin_room_sign_in(&begin_service) });

        cx.spawn(async move |this, cx| {
            let pending = match begin_task.await {
                Ok(pending) => {
                    let redirect = pending.redirect_uri.clone();
                    let auth_url = pending.auth_url.clone();
                    let shown = auth_url.split('?').next().unwrap_or(&auth_url).to_string();
                    let opened = this.update(cx, |s, cx| {
                        if cancel.load(Ordering::Relaxed) {
                            return false;
                        }
                        webview::set_oauth_mode(true, Some(&service));
                        webview::allow_redirect(Some(&redirect));
                        if let Some(view) = s.thread_view.as_mut() {
                            view.open(&auth_url, &shown);
                        }
                        if let Some(rs) = s.room_sign_in.as_mut() {
                            rs.stage = SourceConnectStage::SigningIn;
                        }
                        cx.notify();
                        true
                    });
                    if !matches!(opened, Ok(true)) {
                        return;
                    }
                    pending
                }
                Err(e) => {
                    let _ = this.update(cx, |s, cx| {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        s.room_sign_in = None;
                        s.toast(e, cx);
                    });
                    return;
                }
            };

            let finish_cancel = cancel.clone();
            let finish_res = cx
                .background_executor()
                .spawn(async move { room::finish_room_sign_in(pending, &finish_cancel) })
                .await;

            let _ = this.update(cx, |s, cx| {
                webview::set_oauth_mode(false, None);
                webview::allow_redirect(None);
                if let Some(view) = s.thread_view.as_mut() {
                    view.open("about:blank", "about:blank");
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                s.room_sign_in = None;
                match finish_res {
                    Ok(res) => {
                        let acct = res.session.account.clone();
                        s.account_store.sessions.insert(service.clone(), res.session);
                        let _ = store::write(&s.cfg.data_dir, "account.json", &s.account_store);
                        s.account_usage = Some(res.usage);
                        if let Some(cfg) = s.service_config.as_mut() {
                            if res.limits.max_stored_boards > 0 {
                                cfg.limits = res.limits;
                            }
                        }
                        s.limit_notice = None;
                        s.skip_welcome_sign_in = false;
                        // Member identity on new boards comes from verified sign-in rather than a typed claim.
                        let pick = (uuid::Uuid::new_v4().as_u128() % COLORS.len() as u128) as usize;
                        let color = s.me.as_ref().map(|m| m.color.clone()).unwrap_or_else(|| COLORS[pick].into());
                        let me = Member {
                            id: acct.id.clone(),
                            name: acct.name.clone(),
                            color,
                            account_id: Some(acct.id.clone()),
                            handle: Some(acct.login.clone()),
                            verified: Some(true),
                        };
                        let _ = store::write(&s.cfg.data_dir, "identity.json", &me);
                        s.me = Some(me);
                        s.toast(format!("Signed in as {}", acct.name), cx);
                        cx.notify();
                    }
                    Err(e) => {
                        s.toast(e, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn cancel_room_sign_in(&mut self, cx: &mut Context<Self>) {
        self.room_sign_in_cancel.store(true, Ordering::Relaxed);
        webview::set_oauth_mode(false, None);
        webview::allow_redirect(None);
        if let Some(view) = self.thread_view.as_mut() {
            view.open("about:blank", "about:blank");
        }
        self.room_sign_in = None;
        cx.notify();
    }

    pub fn sign_out_room(&mut self, cx: &mut Context<Self>) {
        let service = self.active_room_url();
        if self.account_store.sessions.remove(&service).is_some() {
            let _ = store::write(&self.cfg.data_dir, "account.json", &self.account_store);
        }
        self.account_usage = None;
        self.limit_notice = None;
        self.toast("Signed out", cx);
        cx.notify();
    }

    pub fn open_room_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.room_settings_open = true;
        self.room_settings_custom = self.settings.custom_room_url.is_some();
        self.room_settings_error = None;
        self.room_settings_busy = false;
        let current = self.settings.custom_room_url.clone().unwrap_or_default();
        self.inputs.room_url.update(cx, |s, cx| s.set_value(current, window, cx));
        cx.notify();
    }

    pub fn close_room_settings(&mut self, cx: &mut Context<Self>) {
        self.room_settings_open = false;
        self.room_settings_error = None;
        self.room_settings_busy = false;
        cx.notify();
    }

    pub fn save_room_settings(&mut self, cx: &mut Context<Self>) {
        if self.room_settings_busy {
            return;
        }
        if !self.room_settings_custom {
            self.settings.custom_room_url = None;
            if let Err(e) = store::write(&self.cfg.data_dir, "settings.json", &self.settings) {
                self.room_settings_error = Some(e.to_string());
                return cx.notify();
            }
            self.room_settings_open = false;
            self.room_settings_error = None;
            self.limit_notice = None;
            self.service_config = None;
            self.refresh_service_state(cx);
            self.toast("Using the hosted room", cx);
            return cx.notify();
        }
        let raw = self.inputs.room_url.read(cx).value().to_string();
        let validated = match room::validate_custom_room_url(&raw) {
            Ok(url) => url,
            Err(e) => {
                self.room_settings_error = Some(e);
                return cx.notify();
            }
        };
        self.room_settings_busy = true;
        self.room_settings_error = None;
        cx.notify();
        let check_url = validated.clone();
        let task = cx.background_executor().spawn(async move { room::check_room_health(&check_url) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.room_settings_busy = false;
                match res {
                    Ok(cfg) => {
                        s.settings.custom_room_url = Some(validated.clone());
                        if let Err(e) = store::write(&s.cfg.data_dir, "settings.json", &s.settings) {
                            s.room_settings_error = Some(e.to_string());
                            return cx.notify();
                        }
                        s.service_config = Some(cfg);
                        s.room_settings_open = false;
                        s.room_settings_error = None;
                        s.limit_notice = None;
                        s.account_usage = None;
                        s.pending_clear_board_input = true;
                        s.refresh_service_state(cx);
                        s.toast("Using your own room", cx);
                    }
                    Err(e) => {
                        s.room_settings_error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn keep_board_active(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = &self.link {
            link.touch();
            self.toast("Board timer reset", cx);
        }
    }

    /// Leaves the board for good: the room records it and hands this member's open questions to the lead.
    /// The board leaves this computer's list once the room has applied it.
    pub fn leave_board(&mut self, cx: &mut Context<Self>) {
        if !self.live {
            return self.toast("Connect to the board first", cx);
        }
        let id = self.my_id().to_string();
        self.send(Op::MemberLeave { id }, cx);
    }

    pub fn remove_saved_room(&mut self, id: String, cx: &mut Context<Self>) {
        let mut rooms: Rooms = store::read_rooms(&self.cfg.data_dir);
        rooms.rooms.retain(|r| r.id != id);
        if rooms.current.as_deref() == Some(id.as_str()) {
            rooms.current = None;
        }
        self.saved_rooms = rooms.rooms.clone();
        let _ = store::write(&self.cfg.data_dir, "rooms.json", &rooms);
        if self.room.as_ref().is_some_and(|r| r.id == id) {
            self.leave_current_room(cx);
        } else {
            cx.notify();
        }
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

    pub fn is_board_owner(&self) -> bool {
        let me = self.my_id();
        !me.is_empty() && self.board.as_ref().and_then(|b| b.owner_id.as_deref()) == Some(me)
    }

    /// Title, goal, assignee, spec and delete: the creator or the board owner.
    pub fn can_plan(&self, card: &ThreadCard) -> bool {
        card.owner_id == self.my_id() || self.is_board_owner()
    }

    pub fn drives(&self, card: &ThreadCard) -> bool {
        card.driver() == self.my_id()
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
            self.add_card(cx);
        } else if id == self.inputs.reason.entity_id()
            && let Some(card) = self.selected.clone()
        {
            self.close_card(card, CloseAs::Dropped, cx);
        } else if id == self.inputs.t3_link.entity_id() {
            self.submit_link(window, cx);
        } else if id == self.inputs.note.entity_id() {
            self.send_ask(cx);
        } else if id == self.inputs.context_url.entity_id() || id == self.inputs.context_title.entity_id() {
            self.submit_context_link(cx);
        } else if id == self.inputs.paste_url.entity_id() {
            self.submit_paste(cx);
        } else if id == self.inputs.context_search.entity_id() {
            self.search_context_picker(cx);
        } else if id == self.inputs.room_url.entity_id() {
            self.save_room_settings(cx);
        } else if id == self.inputs.summary.entity_id()
            && let Some(card) = self.finishing.clone()
        {
            self.finish_card(card, cx);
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
            account_id: None,
            handle: None,
            verified: None,
        };
        if let Err(e) = store::write(&self.cfg.data_dir, "identity.json", &me) {
            return self.toast(e.to_string(), cx);
        }
        self.me = Some(me);
        cx.notify();
    }

    pub(crate) fn save_room(&mut self, r: SavedRoom, cx: &mut Context<Self>) {
        let mut rooms: Rooms = store::read_rooms(&self.cfg.data_dir);
        rooms.rooms.retain(|x| x.id != r.id);
        rooms.rooms.push(r.clone());
        rooms.current = Some(r.id.clone());
        self.saved_rooms = rooms.rooms.clone();
        self.pending_clear_board_input = true;
        if let Err(e) = store::write(&self.cfg.data_dir, "rooms.json", &rooms) {
            self.toast(e.to_string(), cx);
        }
        self.open_room(r, cx);
    }

    pub fn open_saved_room(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(r) = self.saved_rooms.iter().find(|x| x.id == id).cloned() else { return };
        let mut rooms: Rooms = store::read_rooms(&self.cfg.data_dir);
        if !rooms.rooms.iter().any(|x| x.id == r.id) {
            rooms.rooms.push(r.clone());
        }
        rooms.current = Some(r.id.clone());
        self.saved_rooms = rooms.rooms.clone();
        let _ = store::write(&self.cfg.data_dir, "rooms.json", &rooms);
        self.open_room(r, cx);
    }

    pub fn leave_current_room(&mut self, cx: &mut Context<Self>) {
        self.link = None;
        self.room = None;
        self.board = None;
        self.transport = None;
        self.live = false;
        self.room_error = None;
        self.member_refused = false;
        self.update_required = false;
        self.board_expiry = None;
        self.board_expired = false;
        self.pending_ops.clear();
        self.selected = None;
        self.refresh_service_state(cx);
        cx.notify();
    }

    pub fn resolve_direct_lookup(&self, choice: DirectLookupChoice, cx: &App) -> Result<DirectLookup, String> {
        match choice {
            DirectLookupChoice::Default => Ok(DirectLookup::Default),
            DirectLookupChoice::None => Ok(DirectLookup::None),
            DirectLookupChoice::Custom => {
                let server = self.inputs.direct_lookup_server.read(cx).value().trim().to_string();
                if !is_valid_host_port(&server) {
                    return Err("Enter a lookup server as host:port, like lookup.example.com:3478".into());
                }
                Ok(DirectLookup::Custom { server })
            }
        }
    }

    pub fn create_board(&mut self, cx: &mut Context<Self>) {
        let name = self.inputs.board.read(cx).value().trim().to_string();
        if name.is_empty() || self.busy {
            return;
        }
        if name.chars().count() > MAX_BOARD_NAME {
            return self.toast(format!("Keep the board name under {MAX_BOARD_NAME} characters"), cx);
        }
        let service = self.active_room_url();
        let account_token = self.session_for_service(&service).map(|s| s.token.clone());
        let mode = self.create_sharing_mode;
        let direct_lookup = if mode == SharingMode::Direct {
            match self.resolve_direct_lookup(self.create_direct_lookup, cx) {
                Ok(l) => Some(l),
                Err(e) => return self.toast(e, cx),
            }
        } else {
            None
        };
        self.busy = true;
        self.limit_notice = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { room::create_room(&service, &name, mode, direct_lookup, account_token.as_deref()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(r) => {
                        s.limit_notice = None;
                        s.save_room(r, cx);
                        s.refresh_service_state(cx);
                    }
                    Err(CreateRoomError::AuthRequired(msg)) => {
                        let svc = s.active_room_url();
                        if s.account_store.sessions.remove(&svc).is_some() {
                            let _ = store::write(&s.cfg.data_dir, "account.json", &s.account_store);
                        }
                        s.account_usage = None;
                        s.toast(msg, cx);
                    }
                    Err(CreateRoomError::LimitReached { code, message, used, limit }) => {
                        s.toast = None;
                        s.limit_notice = Some(LimitNotice { code, message: message.clone(), used, limit });
                        s.refresh_service_state(cx);
                    }
                    Err(CreateRoomError::RateLimited(msg)) | Err(CreateRoomError::Other(msg)) => {
                        s.toast(msg, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        let account_token = self.session_for_service(&r.service).map(|s| s.token.clone());
        let task = cx
            .background_executor()
            .spawn(async move { room::probe(&r, account_token.as_deref()).map(|_| r) });
        self.save_room_after(task, cx);
    }

    /// Creating or joining a board: busy until `task` answers, then opens the board or says what went wrong.
    fn save_room_after(&mut self, task: Task<Result<SavedRoom, String>>, cx: &mut Context<Self>) {
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(r) => s.save_room(r, cx),
                    Err(e) => {
                        if e.to_ascii_lowercase().contains("storage limit") {
                            s.limit_notice = Some(LimitNotice {
                                code: "storage_limit_reached".into(),
                                message: e.clone(),
                                used: None,
                                limit: None,
                            });
                        }
                        s.toast(e, cx);
                    }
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
        let account_token = self.session_for_service(&r.service).map(|s| s.token.clone());
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        self.link = Some(room::spawn(room::ws_url(&r), r.secret.clone(), me, store::member_secret(&self.cfg.data_dir), account_token, tx));
        self.room = Some(r);
        self.board = None;
        self.transport = None;
        self.board_sharing_picker = None;
        self.context_fetch_errors.clear();
        self.live = false;
        self.room_error = None;
        self.member_refused = false;
        self.update_required = false;
        self.board_expiry = None;
        self.board_expired = false;
        self.pending_ops.clear();
        self.fit_passes = 0;
        self.hand_moved = false;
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

    fn sync_transport(&mut self) {
        let mode = self.board.as_ref().map(|b| b.sharing_mode).unwrap_or(SharingMode::None);
        let direct_lookup = self.board.as_ref().and_then(|b| b.direct_lookup.as_ref());
        let signal_tx = self.link.as_ref().map(RoomLink::signal_sender);
        self.transport = self
            .room
            .as_ref()
            .and_then(|r| sharing::transport_for_mode(mode, direct_lookup, r, self.my_id(), signal_tx));
    }

    fn should_replay_op(board: &Board, op: &Op) -> bool {
        match op {
            Op::CardAdd { card } => card.get("id").and_then(Value::as_str).is_some_and(|id| !board.cards.contains_key(id)),
            Op::CardPatch { id, .. } | Op::CardDel { id } => board.cards.contains_key(id),
            Op::WireAdd { wire } => !board.wires.contains_key(&wire.id),
            Op::WireDel { id } => board.wires.contains_key(id),
            Op::AskAdd { ask } => !board.asks.contains_key(&ask.id) && board.cards.contains_key(&ask.card_id),
            Op::AskResolve { id, .. } => board.asks.contains_key(id),
            Op::ContextAdd { item } => !board.contexts.contains_key(item.id()),
            Op::ContextPatch { id, .. } | Op::ContextShare { id, .. } | Op::ContextDel { id } => board.contexts.contains_key(id),
            Op::BoardRename { .. } | Op::BoardSharing { .. } | Op::MemberPut { .. } => true,
            Op::NoticeAdd { notice } => !board.notices.contains_key(&notice.id),
            Op::NoticeState { id, .. } => board.notices.contains_key(id),
            Op::Unknown => false,
            _ => true,
        }
    }

    fn on_room(&mut self, ev: RoomEvent, cx: &mut Context<Self>) {
        match ev {
            RoomEvent::Message(ServerMessage::Snapshot { board, online, expiry }) => {
                // Keep saved room name fresh in rooms.json if it changed on the server.
                if let Some(r) = self.room.as_mut() {
                    if r.name != board.name && !board.name.is_empty() {
                        r.name = board.name.clone();
                        if let Some(sr) = self.saved_rooms.iter_mut().find(|x| x.id == r.id) {
                            sr.name = board.name.clone();
                        }
                    }
                }
                // Sync local verified member identity with server-authoritative member record if signed in.
                if let Some(room_svc) = self.room.as_ref().map(|r| r.service.clone()) {
                    if let Some(sess) = self.session_for_service(&room_svc).cloned() {
                        if let Some(me) = self.me.as_mut() {
                            if !board.members.contains_key(&me.id) && board.members.contains_key(&sess.account.id) {
                                me.id = sess.account.id.clone();
                            }
                            if let Some(srv_m) = board.members.get(&me.id) {
                                if srv_m.verified == Some(true) {
                                    me.name = srv_m.name.clone();
                                    me.account_id = srv_m.account_id.clone();
                                    me.handle = srv_m.handle.clone();
                                    me.verified = srv_m.verified;
                                }
                            }
                        }
                    }
                }
                self.board = Some(board);
                self.online = online;
                self.board_expiry = expiry;
                self.board_expired = false;
                self.live = true;
                self.room_error = None;
                self.update_required = false;
                self.sync_transport();
                // Replay edits queued while offline, skipping any already present in the authoritative snapshot.
                if !self.pending_ops.is_empty() {
                    let queued = std::mem::take(&mut self.pending_ops);
                    if let (Some(link), Some(b)) = (&self.link, self.board.as_mut()) {
                        for op in queued {
                            if Self::should_replay_op(b, &op) {
                                link.send(&op);
                                apply_op(b, &op);
                            }
                        }
                    }
                }
            }
            RoomEvent::Message(ServerMessage::Op { op, .. }) => {
                if matches!(&op, Op::MemberLeave { id } if id == self.my_id()) {
                    if let Some(room) = self.room.as_ref().map(|r| r.id.clone()) {
                        return self.remove_saved_room(room, cx);
                    }
                }
                let mut mode_changed = false;
                if let Some(b) = self.board.as_mut() {
                    let prev_mode = b.sharing_mode;
                    let prev_lookup = b.direct_lookup.clone();
                    let gone_files: Vec<String> = match &op {
                        Op::ContextDel { id } => vec![id.clone()],
                        Op::CardDel { id } => b
                            .contexts
                            .values()
                            .filter(|c| c.thread_card_id() == Some(id.as_str()))
                            .map(|c| c.id().to_string())
                            .collect(),
                        _ => vec![],
                    };
                    if let Op::ContextShare { id, .. } = &op {
                        self.context_fetch_errors.remove(id);
                    }
                    apply_op(b, &op);
                    mode_changed = b.sharing_mode != prev_mode || b.direct_lookup != prev_lookup;
                    let mut changed = false;
                    let mut hashes_changed = false;
                    for cid in gone_files {
                        if self.local_files.remove(&cid).is_some() {
                            store::remove_context_file(&self.cfg.data_dir, &cid);
                            changed = true;
                        }
                        if self.fetched_hashes.remove(&cid).is_some() {
                            hashes_changed = true;
                        }
                        self.local_text_ids.remove(&cid);
                        self.local_text_previews.remove(&cid);
                        self.agent_fetching_context.remove(&cid);
                        if let Some(cancel) = self.agent_fetch_cancels.remove(&cid) {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        self.context_agent_notes.remove(&cid);
                        self.context_fetch_errors.remove(&cid);
                        store::remove_context_text(&self.cfg.data_dir, &cid);
                        self.pending_send_context.retain(|(_, item_id)| item_id != &cid);
                    }
                    if changed {
                        let _ = store::write(&self.cfg.data_dir, "context-files.json", &self.local_files);
                    }
                    if hashes_changed {
                        let _ = store::write(&self.cfg.data_dir, "fetched-context.json", &self.fetched_hashes);
                    }
                }
                if mode_changed {
                    self.board_sharing_picker = None;
                    self.sync_transport();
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
            RoomEvent::Message(ServerMessage::Presence { online }) => {
                if let Some(b) = self.board.as_ref() {
                    for item in b.contexts.values() {
                        let owner = item.added_by();
                        if online.iter().any(|id| id == owner) && !self.online.iter().any(|id| id == owner) {
                            self.context_fetch_errors.remove(item.id());
                        }
                    }
                }
                self.online = online;
            }
            RoomEvent::Message(ServerMessage::History { entry }) => {
                if let Some(b) = self.board.as_mut() {
                    add_history(b, entry);
                }
            }
            RoomEvent::Message(ServerMessage::Pong) => {}
            RoomEvent::Message(ServerMessage::Signal { from, transfer_id, item_id, signal }) => {
                if let Some(transport) = self.transport.clone() {
                    let my_id = self.my_id().to_string();
                    let item_opt = self
                        .board
                        .as_ref()
                        .and_then(|b| b.contexts.get(&item_id))
                        .filter(|item| item.added_by() == my_id && item.is_shared())
                        .cloned();
                    let data_dir = self.cfg.data_dir.clone();
                    let local_files = self.local_files.clone();
                    transport.handle_signal(
                        &from,
                        &transfer_id,
                        &item_id,
                        signal,
                        Box::new(move || item_opt.and_then(|item| read_owned_item_bytes(&item, &data_dir, &local_files))),
                    );
                }
            }
            RoomEvent::Message(ServerMessage::Expiry { expiry }) => {
                self.board_expiry = Some(expiry);
            }
            RoomEvent::Message(ServerMessage::Error { code, message, limit, used }) => {
                if code == "stored_board_limit_reached"
                    || code == "direct_board_limit_reached"
                    || code == "account_storage_limit_reached"
                {
                    self.limit_notice = Some(LimitNotice { code, message: message.clone(), used, limit });
                }
                self.toast(message, cx);
            }
            RoomEvent::Message(ServerMessage::Refused { op, id, reason }) => {
                eprintln!("room: refused {op}: {reason}");
                self.last_refused = Some(json!({ "op": op, "id": id, "reason": reason }));
                if op.starts_with("map.") {
                    self.maps.errors.insert(id.clone().unwrap_or_default(), format!("The board refused the map: {reason}"));
                }
                if op.starts_with("ledger.") {
                    self.questions.refused = Some(reason.clone());
                }
                if op == "hello" {
                    self.live = false;
                    self.member_refused = true;
                    self.room_error = Some(
                        "This board refused your app: another install already joined it with your member id. Ask the board owner to reset your identity.".into(),
                    );
                }
                self.toast(format!("The board refused that: {reason}"), cx);
            }
            RoomEvent::Message(ServerMessage::Unknown) => {}
            RoomEvent::Closed(reason) => {
                eprintln!("room: disconnected: {reason}");
                self.live = false;
                if self.board.is_none() && !self.update_required && !self.board_expired && !self.member_refused {
                    self.room_error = Some("Can't reach this board right now.".into());
                }
            }
            RoomEvent::UpdateRequired => {
                self.live = false;
                self.update_required = true;
                self.room_error = None;
                self.board = None;
                self.link = None;
                self.pending_ops.clear();
            }
            RoomEvent::Expired => {
                self.live = false;
                self.board_expired = true;
                self.board_expiry = None;
                self.room_error = None;
                self.board = None;
                self.link = None;
                self.pending_ops.clear();
            }
        }
        self.sync_pull();
        self.sync_questions(cx);
        self.auto_fetch_shared_context(cx);
        cx.notify();
    }

    fn auto_fetch_shared_context(&mut self, cx: &mut Context<Self>) {
        if self.transport.is_none() {
            return;
        }
        let Some(board) = self.board.as_ref() else { return };
        let ids: Vec<String> = board
            .contexts
            .values()
            .filter(|c| {
                c.added_by() != self.my_id()
                    && c.is_shared()
                    && !self.context_fetch_errors.contains_key(c.id())
                    && matches!(self.context_fetch_state(c), FetchAvailability::Available)
            })
            .map(|c| c.id().to_string())
            .collect();
        for id in ids {
            self.get_shared_context(id, cx);
        }
    }

    pub fn send(&mut self, op: Op, cx: &mut Context<Self>) -> bool {
        match (&self.link, self.live) {
            (Some(link), true) => {
                link.send(&op);
                true
            }
            _ if self.board.is_some() => {
                // Mid-session offline: queue the op (capped at 200) and apply optimistically so edits aren't lost.
                if self.pending_ops.len() >= 200 {
                    self.toast("Too many offline changes queued. Wait for reconnect before adding more.", cx);
                    return false;
                }
                if let Some(b) = self.board.as_mut() {
                    apply_op(b, &op);
                }
                self.pending_ops.push(op);
                if let Some(id) = self.pending_select.clone()
                    && self.card(&id).is_some()
                {
                    self.pending_select = None;
                    self.select(Some(id), None, cx);
                }
                cx.notify();
                true
            }
            _ => {
                self.toast("Not connected to the board right now", cx);
                false
            }
        }
    }

    pub(crate) fn patch(&mut self, id: &str, patch: Value, cx: &mut Context<Self>) {
        let Value::Object(patch) = patch else { return };
        self.send(Op::CardPatch { id: id.into(), patch }, cx);
    }

    fn prewarm_web_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let session = format!("{}/api/auth/session", self.cfg.t3_origin);
        let view = self.web_view(window, cx)?;
        if !view.on_t3() {
            view.open(&session, &session);
        }
        Ok(())
    }

    fn ensure_watching(&mut self) {
        if !self.watching && self.connection.connected() {
            self.watching = true;
            self.t3.watch_events(self.poll_wake.clone(), self.watch_stop.clone());
        }
    }

    /// Syncs T3 Code threads into card facts: woken immediately by T3 Code's MCP SSE event stream, with a 3 s
    /// fallback poll for reconnects, external run starts, PR updates and the 30 s heartbeat.
    fn start_poll(&mut self, mut wake_rx: UnboundedReceiver<()>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let job = this.update(cx, |s, _| {
                    let bridge = s.bridge.take()?;
                    let board = s.board.clone().filter(|_| s.live);
                    let status = if s.connection.connected() { T3Status::Connected } else { T3Status::NeedsAuth };
                    Some((s.t3.clone(), bridge, board, s.my_id().to_string(), status, s.projects.is_empty()))
                });
                let Ok(job) = job else { break };
                if let Some((t3, mut bridge, board, me, mut status, need_projects)) = job {
                    // Shows Connected as soon as T3 Code answers, not after projects, threads and card facts load.
                    if status != T3Status::Connected {
                        status = cx.background_executor().spawn({
                            let t3 = t3.clone();
                            async move { t3.connect() }
                        }).await;
                        if status == T3Status::Connected
                            && this.update(cx, |s, cx| {
                                if !s.connection.connecting() {
                                    s.connection = s.from_status(T3Status::Connected);
                                    s.ensure_watching();
                                    cx.notify();
                                }
                            }).is_err()
                        {
                            break;
                        }
                    }
                    let out = cx
                        .background_executor()
                        .spawn(async move {
                            let mut result = PollResult { status, threads: None, catalog: None, mcp_servers: None, patches: vec![] };
                            if result.status == T3Status::Connected {
                                let work = (|| -> Result<(), T3Error> {
                                    if need_projects {
                                        result.catalog = Some(t3::load_projects(&t3)?);
                                        if let Ok(servers) = t3::load_mcp_servers(&t3) {
                                            result.mcp_servers = Some(servers);
                                        }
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
                let timer = cx.background_executor().timer(Duration::from_secs(3));
                let _ = futures::future::select(timer, wake_rx.next()).await;
                while wake_rx.try_recv().is_ok() {}
            }
        })
        .detach();
    }

    fn poll_done(&mut self, bridge: Bridge, r: PollResult, cx: &mut Context<Self>) {
        let (listed, list_ms, gone) = (r.threads.is_some(), bridge.list_ms, bridge.gone.clone());
        self.bridge = Some(bridge);
        if !self.connection.connecting() {
            self.connection = self.from_status(r.status);
            self.ensure_watching();
        }
        if let Some(threads) = r.threads {
            self.threads = threads;
        }
        if let Some((projects, models)) = r.catalog {
            self.projects = projects;
            self.models = models;
        }
        if let Some(servers) = r.mcp_servers {
            self.t3_mcp_servers = servers;
        }
        for (id, facts) in r.patches {
            let facts = serde_json::to_value(facts).unwrap_or(Value::Null);
            if !self.live {
                break;
            }
            self.patch(&id, json!({ "facts": facts }), cx);
        }
        self.import_after_poll(listed, list_ms, gone, cx);
        cx.notify();
    }

    fn from_status(&self, status: T3Status) -> Connection {
        match status {
            T3Status::Connected => Connection::Connected { can_launch: self.t3.can_launch() },
            T3Status::NeedsAuth => Connection::Disconnected,
            T3Status::Offline(e) if e.starts_with("T3 Code answered") => Connection::Failed { reason: e },
            T3Status::Offline(_) => Connection::Failed { reason: NOT_RUNNING.into() },
        }
    }

    /// Ends any connect attempt in progress and starts a new one.
    fn new_attempt(&mut self) -> Arc<AtomicBool> {
        self.connect_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.connect_cancel = cancel.clone();
        cancel
    }

    /// Connect, Reconnect: when the web view is still signed in to T3 Code this goes straight to T3 Code's approval
    /// page; otherwise the connect screen asks for a link.
    pub fn connect_t3(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection.connecting() {
            return;
        }
        let cancel = self.new_attempt();
        // The session page is enough for the probe: loading T3 Code's app here is slower, and its own routing (to a
        // new draft) can land after, and replace, the approval page.
        if let Err(e) = self.prewarm_web_view(window, cx) {
            return self.toast(format!("Couldn't show T3 Code here: {e}"), cx);
        }
        // When returning with an existing client registration, start OAuth discovery + loopback bind in parallel
        // with the web view's session probe so approval opens as soon as sign-in is confirmed.
        let prefetched = self.t3.has_connected_before().then(|| {
            let t3 = self.t3.clone();
            cx.background_executor().spawn(async move { t3.begin_sign_in() })
        });
        self.connection = Connection::Pairing;
        cx.notify();
        self.await_sign_in(cancel, 0., false, prefetched, cx);
    }

    /// Opens a `/pair` URL for `code` in the existing web view and waits for sign-in to complete.
    fn open_pair_code(&mut self, code: &str, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let origin = &self.cfg.t3_origin;
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.);
        // The query makes this a new page load even when the view is already on /pair (a change to the #fragment alone
        // would not reload, and T3 Code reads the token when the page loads).
        if let Some(view) = self.thread_view.as_mut() {
            view.open(&format!("{origin}/pair?attempt={since}#token={code}"), &format!("{origin}/pair#token=(hidden)"));
            self.connection = Connection::Pairing;
            self.await_sign_in(cancel, since, true, None, cx);
        }
    }

    /// The connect screen's Connect: takes the whole link or just its code and opens it in the web view, which signs
    /// the web view in to T3 Code.
    pub fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.connection, Connection::NeedsLink { .. }) {
            return;
        }
        let text = self.inputs.t3_link.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.inputs.t3_link.update(cx, |s, cx| s.set_value("", window, cx));
        let Some(code) = pairing_code(&text) else {
            self.connection = Connection::NeedsLink { error: Some(LINK_EXPIRED.into()) };
            return cx.notify();
        };
        let cancel = self.new_attempt();
        if let Err(e) = self.web_view(window, cx) {
            return self.toast(format!("Couldn't show T3 Code here: {e}"), cx);
        }
        self.open_pair_code(&code, cancel, cx);
        cx.notify();
    }

    /// The web view is not signed in: asks T3 Code's own command for a pairing link and opens it, as a pasted one would
    /// be. When that fails the connect screen asks for a pasted link instead.
    fn pair_automatically(&mut self, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let origin = self.cfg.t3_origin.clone();
        let created = cx.background_executor().spawn(async move { t3::create_pairing_link(&origin) });
        cx.spawn(async move |this, cx| {
            let code = created.await.as_deref().and_then(pairing_code);
            this.update(cx, |s, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match code {
                    Some(code) if s.thread_view.is_some() => s.open_pair_code(&code, cancel, cx),
                    _ => s.connection = Connection::NeedsLink { error: Some(NO_AUTO_LINK.into()) },
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks T3 Code's page in the web view whether it is signed in, until it is (then approval follows), it shows an
    /// error (a used or expired link), or time runs out. Only pages that started loading after `since` count.
    fn await_sign_in(&mut self, cancel: Arc<AtomicBool>, since: f64, pasted: bool, prefetched: Option<Task<Result<(String, SignIn), String>>>, cx: &mut Context<Self>) {
        let origin = self.cfg.t3_origin.clone();
        let t3 = self.t3.clone();
        cx.spawn(async move |this, cx| {
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut first = true;
            let mut pair_doc: Option<f64> = None;
            let outcome: Result<(), Option<String>> = loop {
                if !std::mem::take(&mut first) {
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(pending) = this.update(cx, |s, _| s.thread_view.as_ref().filter(|v| v.on_t3()).map(|v| v.probe())) else { return };
                let probe = match pending {
                    Some(p) => answer(p, cx).await.and_then(|text| serde_json::from_str::<Probe>(&text).ok()),
                    None => None,
                };
                if let Some(p) = probe.filter(|p| p.origin == origin && p.since >= since) {
                    let on_pair = p.path.starts_with("/pair") || p.nav_path.starts_with("/pair");
                    if on_pair {
                        pair_doc.get_or_insert(p.since);
                    }
                    // After /pair exchanges the token, T3 Code replaces history with "/" and calls
                    // window.location.reload(). Wait until that reload has committed a non-/pair document so it
                    // cannot cancel /connect-agent.
                    let settled = !on_pair && (!pasted || pair_doc.is_none_or(|t| p.since > t));
                    if p.signed_in && settled {
                        break Ok(());
                    }
                    if !pasted && !p.signed_in {
                        break Err(None);
                    }
                    if p.path.starts_with("/pair") && !p.alert.trim().is_empty() {
                        break Err(Some(LINK_EXPIRED.into()));
                    }
                }
                if Instant::now() > deadline {
                    let reachable = cx.background_executor().spawn({
                        let t3 = t3.clone();
                        async move { t3.reachable() }
                    });
                    break Err(Some(if !reachable.await { NOT_RUNNING.into() } else if pasted { LINK_EXPIRED.into() } else { "T3 Code didn't answer. Try again.".into() }));
                }
            };
            this.update(cx, |s, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match outcome {
                    Ok(()) => s.begin_approval(cancel, prefetched, cx),
                    Err(None) => s.pair_automatically(cancel, cx),
                    Err(error) => s.connection = Connection::NeedsLink { error },
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens T3 Code's approval page in the web view. The user picks what CollabCore may do and approves there; T3 Code
    /// then redirects to the loopback address, where the sign-in picks up the code and trades it for a token.
    fn begin_approval(&mut self, cancel: Arc<AtomicBool>, prefetched: Option<Task<Result<(String, SignIn), String>>>, cx: &mut Context<Self>) {
        self.connection = Connection::AwaitingApproval;
        let t3 = self.t3.clone();
        let begin = prefetched.unwrap_or_else(|| {
            let t3 = t3.clone();
            cx.background_executor().spawn(async move { t3.begin_sign_in() })
        });
        cx.spawn(async move |this, cx| {
            let sign_in = match begin.await {
                Ok((url, sign_in)) => {
                    let redirect = sign_in.redirect().to_string();
                    let opened = this.update(cx, |s, _| {
                        if cancel.load(Ordering::Relaxed) {
                            return false;
                        }
                        webview::allow_redirect(Some(&redirect));
                        if let Some(view) = s.thread_view.as_mut() {
                            view.open(&url, &url);
                        }
                        true
                    });
                    if !matches!(opened, Ok(true)) {
                        return;
                    }
                    sign_in
                }
                Err(e) => {
                    this.update(cx, |s, cx| {
                        if !cancel.load(Ordering::Relaxed) {
                            s.connection = s.from_status(T3Status::Offline(e));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };
            let result = cx
                .background_executor()
                .spawn({
                    let cancel = cancel.clone();
                    async move { t3.finish_sign_in(sign_in, &cancel).map(|_| t3.connect()) }
                })
                .await;
            this.update(cx, |s, cx| {
                webview::allow_redirect(None);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                s.connection = match result {
                    Ok(status) => s.from_status(status),
                    Err(e) if e == "access_denied" => {
                        s.toast("CollabCore wasn't approved. Connect again when you're ready.", cx);
                        Connection::Disconnected
                    }
                    Err(e) => Connection::Failed { reason: format!("Couldn't connect T3 Code: {e}") },
                };
                s.ensure_watching();
                let _ = s.poll_wake.unbounded_send(());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Cancel on the connect screen or the rail: stops the attempt and leaves the web view's approval page.
    pub fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        self.connect_cancel.store(true, Ordering::Relaxed);
        webview::allow_redirect(None);
        if let Some(view) = self.thread_view.as_mut() {
            view.open("about:blank", "about:blank");
        }
        self.connection = Connection::Checking;
        cx.notify();
    }

    /// Try again after T3 Code was unreachable.
    pub fn retry_t3(&mut self, cx: &mut Context<Self>) {
        self.connection = Connection::Checking;
        cx.notify();
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move { t3.connect() });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            this.update(cx, |s, cx| {
                if s.connection == Connection::Checking {
                    s.connection = s.from_status(status);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.share_link() else { return };
        if std::env::var_os("COLLABCORE_NO_CLIPBOARD").is_none() {
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
        }
        self.last_copied = Some(link);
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
        self.dialog_assignee = None;
        self.inputs.title.update(cx, |s, cx| s.set_value("", window, cx));
        self.inputs.goal.update(cx, |s, cx| s.set_value("", window, cx));
        self.inputs.title.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn validate_title_goal(&mut self, title: &str, goal: &str, cx: &mut Context<Self>) -> bool {
        if title.chars().count() > MAX_TITLE {
            self.toast(format!("Keep the title under {MAX_TITLE} characters"), cx);
            return false;
        }
        if goal.chars().count() > MAX_GOAL {
            self.toast(format!("Keep the goal under {MAX_GOAL} characters"), cx);
            return false;
        }
        true
    }

    pub fn add_card(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self.dialog.clone() else { return };
        let title = self.inputs.title.read(cx).value().trim().to_string();
        let goal = self.inputs.goal.read(cx).value().trim().to_string();
        if title.is_empty() || !self.validate_title_goal(&title, &goal, cx) {
            return;
        }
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
            assignee_id: self.dialog_assignee.clone().filter(|a| a.as_str() != self.my_id()),
            spec: None,
            scope: CardScope::default(),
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
        self.asking = None;
        self.deleting = None;
        self.finishing = None;
        self.editing_spec = false;
        self.assigning = false;
        self.history_all = false;
        self.editing = false;
        self.picker = None;
        self.context_menu = None;
        self.context_form = None;
        self.context_picker = None;
        self.tab = Tab::Launch;
        match window {
            Some(window) => self.load_edit(window, cx),
            None => self.pending_edit_load = true,
        }
        cx.notify();
    }

    pub fn set_view(&mut self, view: BoardView, cx: &mut Context<Self>) {
        if view == BoardView::Map && view != self.view {
            self.center_selected = self.selected.is_some();
        }
        self.context_menu = None;
        self.context_form = None;
        self.context_picker = None;
        self.nav.header_menu = false;
        if !matches!(view, BoardView::Map | BoardView::Lanes) {
            self.nav.sources_open = false;
        }
        if crate::nav_ui::is_inbox(view) {
            self.nav.inbox = Some(view);
        }
        self.view = view;
        cx.notify();
    }

    pub fn can_send_to_agent(&self) -> bool {
        matches!(self.connection, Connection::Connected { can_launch: true })
    }

    pub fn is_source_connected(&self, source: ContextSource) -> bool {
        let adapter = adapter_for(source);
        let McpSupport::Supported { endpoint, .. } = adapter.mcp_support() else {
            return false;
        };
        self.context_auth
            .get(adapter.key())
            .is_some_and(|a| a.access_token().is_some() && a.endpoint.as_deref() == Some(endpoint.as_str()))
    }

    pub fn toggle_context_menu(&mut self, target: ContextMenuTarget, from_strip: bool, cx: &mut Context<Self>) {
        let next = ContextMenu { target, from_strip };
        if self.context_menu.as_ref() == Some(&next) {
            self.context_menu = None;
        } else {
            self.context_menu = Some(next);
            self.context_form = None;
            self.context_picker = None;
        }
        cx.notify();
    }

    pub fn close_context_overlays(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.context_form = None;
        self.context_picker = None;
        cx.notify();
    }

    /// Entry point from the Add context menu: direct MCP when supported (e.g. Notion picker),
    /// otherwise opens the clean paste-a-link form whose URL will be read through the card's agent.
    pub fn choose_context_source(&mut self, source: ContextSource, target: ContextMenuTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        let adapter = adapter_for(source);
        match adapter.mcp_support() {
            McpSupport::AgentMcp => {
                self.open_context_form(source, target, None, None, None, Some(window), cx);
            }
            McpSupport::Supported { can_search, .. } => {
                if self.is_source_connected(source) {
                    if can_search {
                        self.open_context_picker(source, target, Some(window), cx);
                    } else {
                        self.open_context_form(source, target, None, None, None, Some(window), cx);
                    }
                } else {
                    self.connect_context_source(source, target, window, cx);
                }
            }
        }
    }

    pub fn connect_context_source(&mut self, source: ContextSource, target: ContextMenuTarget, window: &mut Window, cx: &mut Context<Self>) {
        let adapter = adapter_for(source);
        let McpSupport::Supported { endpoint, can_search, scopes, oauth } = adapter.mcp_support() else {
            return self.open_context_form(source, target, None, None, None, Some(window), cx);
        };
        if let Err(e) = self.web_view(window, cx) {
            if self.paste_owns_connect(source) {
                return self.paste_sign_in_failed(format!("Couldn't open sign-in ({e})."), cx);
            }
            return self.open_context_form(
                source,
                target,
                Some(format!("Couldn't open sign-in ({e}). Paste a link instead.")),
                None,
                None,
                Some(window),
                cx,
            );
        }
        self.source_connect_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.source_connect_cancel = cancel.clone();
        self.context_menu = None;
        self.context_form = None;
        self.context_picker = None;
        self.source_connect = Some(SourceConnect { source, target: target.clone(), stage: SourceConnectStage::Discovering });
        cx.notify();

        let key = adapter.key().to_string();
        let display = adapter.display_name().to_string();
        let mut saved = self.context_auth.get(&key).cloned().unwrap_or_default();
        let begin_endpoint = endpoint.clone();
        let begin_scopes = scopes.clone();
        let begin_oauth = oauth.clone();
        let proxy_base = std::env::var("COLLABCORE_OAUTH_PROXY_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.active_room_url());
        let begin_task = cx.background_executor().spawn(async move {
            mcp::begin_oauth(&begin_endpoint, &begin_scopes, &begin_oauth, Some(&proxy_base), &mut saved)
                .map(|(url, pending)| (url, pending, saved))
        });

        cx.spawn(async move |this, cx| {
            let (pending, mut saved) = match begin_task.await {
                Ok((auth_url, pending, saved)) => {
                    let redirect = pending.redirect.clone();
                    let auth_origin = pending.auth_origin.clone();
                    let shown = auth_url.split('?').next().unwrap_or(&auth_url).to_string();
                    let opened = this.update(cx, |s, cx| {
                        if cancel.load(Ordering::Relaxed) {
                            return false;
                        }
                        s.context_auth.insert(key.clone(), saved.clone());
                        let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                        webview::set_oauth_mode(true, Some(&auth_origin));
                        webview::allow_redirect(Some(&redirect));
                        if let Some(view) = s.thread_view.as_mut() {
                            view.open(&auth_url, &shown);
                        }
                        if let Some(sc) = s.source_connect.as_mut() {
                            sc.stage = SourceConnectStage::SigningIn;
                        }
                        cx.notify();
                        true
                    });
                    if !matches!(opened, Ok(true)) {
                        return;
                    }
                    (pending, saved)
                }
                Err(e) => {
                    let _ = this.update(cx, |s, cx| {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        s.source_connect = None;
                        if s.paste_owns_connect(source) {
                            return s.paste_sign_in_failed(format!("Couldn't connect to {display} ({e})."), cx);
                        }
                        let reason = format!("Couldn't connect to {display} ({e}). Paste a link instead.");
                        s.open_context_form(source, target, Some(reason), None, None, None, cx);
                    });
                    return;
                }
            };

            let finish_endpoint = endpoint.clone();
            let finish_cancel = cancel.clone();
            let finish_res = cx
                .background_executor()
                .spawn(async move {
                    mcp::finish_oauth(pending, &mut saved, &finish_endpoint, &finish_cancel).map(|()| saved)
                })
                .await;

            let _ = this.update(cx, |s, cx| {
                webview::set_oauth_mode(false, None);
                webview::allow_redirect(None);
                if let Some(view) = s.thread_view.as_mut() {
                    view.open("about:blank", "about:blank");
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                s.source_connect = None;
                match finish_res {
                    Ok(final_auth) => {
                        s.context_auth.insert(key.clone(), final_auth);
                        let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                        s.toast(format!("Connected to {display}"), cx);
                        if s.paste_owns_connect(source) {
                            // The pasted link waits on this sign-in: read it now.
                            s.paste_read(cx);
                        } else if can_search {
                            s.open_context_picker(source, target, None, cx);
                        } else {
                            s.open_context_form(source, target, None, None, None, None, cx);
                        }
                    }
                    Err(McpError::Cancelled) => {
                        if s.paste_owns_connect(source) {
                            s.paste_sign_in_cancelled(cx);
                        }
                        cx.notify();
                    }
                    Err(e) if s.paste_owns_connect(source) => s.paste_sign_in_failed(format!("Couldn't connect to {display} ({e})."), cx),
                    Err(e) => {
                        let reason = format!("Couldn't connect to {display} ({e}). Paste a link instead.");
                        s.open_context_form(source, target, Some(reason), None, None, None, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn cancel_source_connect(&mut self, cx: &mut Context<Self>) {
        self.paste_sign_in_cancelled(cx);
        self.source_connect_cancel.store(true, Ordering::Relaxed);
        webview::set_oauth_mode(false, None);
        webview::allow_redirect(None);
        if let Some(view) = self.thread_view.as_mut() {
            view.open("about:blank", "about:blank");
        }
        self.source_connect = None;
        cx.notify();
    }

    pub fn fallback_source_connect_to_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sc) = self.source_connect.clone() else { return };
        self.cancel_source_connect(cx);
        self.open_context_form(sc.source, sc.target, None, None, None, Some(window), cx);
    }

    pub fn disconnect_context_source(&mut self, source: ContextSource, cx: &mut Context<Self>) {
        let adapter = adapter_for(source);
        self.context_auth.remove(adapter.key());
        let _ = store::write(&self.cfg.data_dir, "context-auth.json", &self.context_auth);
        if self.context_picker.as_ref().is_some_and(|p| p.source == source) {
            self.context_picker = None;
        }
        self.toast(format!("Disconnected {}", adapter.display_name()), cx);
        cx.notify();
    }

    pub fn open_context_picker(&mut self, source: ContextSource, target: ContextMenuTarget, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.context_form = None;
        let thread_id = match target {
            ContextMenuTarget::Thread(id) => Some(id),
            ContextMenuTarget::Board => None,
        };
        let placeholder = format!("Search {}…", adapter_for(source).display_name());
        self.context_picker = Some(ContextPicker {
            source,
            thread_id,
            loading: true,
            picking: None,
            hits: vec![],
            error: None,
        });
        if let Some(window) = window {
            self.inputs.context_search.update(cx, |s, cx| {
                s.set_placeholder(placeholder, window, cx);
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        } else {
            self.pending_picker_focus = Some(placeholder);
        }
        cx.notify();
        self.search_context_picker_with(String::new(), cx);
    }

    pub fn search_context_picker(&mut self, cx: &mut Context<Self>) {
        let query = self.inputs.context_search.read(cx).value().trim().to_string();
        self.search_context_picker_with(query, cx);
    }

    fn search_context_picker_with(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(picker) = self.context_picker.as_mut() else { return };
        let source = picker.source;
        let adapter = adapter_for(source);
        let McpSupport::Supported { endpoint, .. } = adapter.mcp_support() else {
            return;
        };
        let Some(auth) = self.context_auth.get(adapter.key()).cloned() else {
            picker.loading = false;
            picker.error = Some(format!("Not connected to {}.", adapter.display_name()));
            cx.notify();
            return;
        };
        picker.loading = true;
        picker.error = None;
        cx.notify();

        let key = adapter.key().to_string();
        let display = adapter.display_name().to_string();
        let task = cx.background_executor().spawn(async move {
            let mut session = McpSession::new(endpoint, auth);
            let res = adapter.search(&mut session, &query);
            let updated = if session.auth_updated { Some(session.auth) } else { None };
            (res, updated)
        });
        cx.spawn(async move |this, cx| {
            let (res, updated) = task.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(auth) = updated {
                    s.context_auth.insert(key.clone(), auth);
                    let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                }
                let Some(picker) = s.context_picker.as_mut().filter(|p| p.source == source) else { return };
                picker.loading = false;
                match res {
                    Ok(hits) => {
                        picker.hits = hits;
                        picker.error = None;
                    }
                    Err(AdapterError::NeedsAuth) => {
                        s.context_auth.remove(&key);
                        let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                        picker.error = Some(format!("{display} sign-in expired. Reconnect or paste a link instead."));
                    }
                    Err(e) => {
                        picker.error = Some(format!("Couldn't search {display} ({e}). Paste a link instead."));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn picker_fallback_to_link(&mut self, reason: Option<String>, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(picker) = self.context_picker.take() else { return };
        let target = match picker.thread_id {
            Some(id) => ContextMenuTarget::Thread(id),
            None => ContextMenuTarget::Board,
        };
        self.open_context_form(picker.source, target, reason, None, None, window, cx);
    }

    pub fn pick_context_hit(&mut self, hit: ContextSearchHit, cx: &mut Context<Self>) {
        let Some(picker) = self.context_picker.as_mut() else { return };
        if picker.picking.is_some() {
            return;
        }
        let source = picker.source;
        let thread_id = picker.thread_id.clone();
        let adapter = adapter_for(source);
        let McpSupport::Supported { endpoint, .. } = adapter.mcp_support() else { return };
        let Some(auth) = self.context_auth.get(adapter.key()).cloned() else { return };
        picker.picking = Some(hit.id.clone());
        picker.error = None;
        cx.notify();

        let scope = match thread_id.clone() {
            Some(card_id) => ContextScope::Thread { card_id },
            None => ContextScope::Board,
        };
        let key = adapter.key().to_string();
        let display = adapter.display_name().to_string();
        let hit_id = hit.id.clone();
        let hit_url = hit.url.clone();
        let hit_title = hit.title.clone();
        let fetch_title = hit_title.clone();
        let task = cx.background_executor().spawn(async move {
            let mut session = McpSession::new(endpoint, auth);
            let res = adapter.fetch(&mut session, &hit_id, Some(&fetch_title));
            let updated = if session.auth_updated { Some(session.auth) } else { None };
            (res, updated)
        });
        cx.spawn(async move |this, cx| {
            let (res, updated) = task.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(auth) = updated {
                    s.context_auth.insert(key.clone(), auth);
                    let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                }
                match res {
                    Ok(doc) => {
                        if let Err(err) = s.attach_normalized_context(doc, scope, cx) {
                            if let Some(p) = s.context_picker.as_mut() {
                                p.picking = None;
                            }
                            s.toast(err, cx);
                        } else {
                            s.context_picker = None;
                            s.toast(format!("Added from {display}"), cx);
                        }
                    }
                    Err(e) => {
                        s.context_picker = None;
                        let target = match thread_id {
                            Some(id) => ContextMenuTarget::Thread(id),
                            None => ContextMenuTarget::Board,
                        };
                        let reason = format!("Couldn't read from {display} ({e}). Attach a link instead.");
                        s.open_context_form(source, target, Some(reason), Some(hit_url), Some(hit_title), None, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_context_form(
        &mut self,
        source: ContextSource,
        target: ContextMenuTarget,
        fallback_reason: Option<String>,
        prefill_url: Option<String>,
        prefill_title: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.context_picker = None;
        let thread_id = match target {
            ContextMenuTarget::Thread(id) => Some(id),
            ContextMenuTarget::Board => None,
        };
        let placeholder = adapter_for(source).url_placeholder().to_string();
        let url_val = prefill_url.unwrap_or_default();
        let title_val = prefill_title.unwrap_or_default();
        self.context_form = Some(ContextForm { source, thread_id, fallback_reason, resolving: false });
        if let Some(window) = window {
            self.inputs.context_url.update(cx, |s, cx| {
                s.set_placeholder(placeholder, window, cx);
                s.set_value(url_val, window, cx);
                s.focus(window, cx);
            });
            self.inputs.context_title.update(cx, |s, cx| {
                s.set_placeholder("Title (defaults from link)".to_string(), window, cx);
                s.set_value(title_val, window, cx);
            });
        } else {
            self.pending_form_prefill = Some((placeholder, url_val, title_val));
        }
        cx.notify();
    }

    pub(crate) fn validate_link_scope(&self, url: &str, scope: &ContextScope) -> Result<(), String> {
        if let Some(b) = &self.board {
            match scope {
                ContextScope::Thread { card_id } => {
                    let count = b.contexts.values().filter(|c| c.thread_card_id() == Some(card_id.as_str())).count();
                    if count >= MAX_THREAD_CONTEXT {
                        return Err(format!("A thread can hold up to {MAX_THREAD_CONTEXT} context items"));
                    }
                    let dup = b.contexts.values().any(|c| {
                        c.thread_card_id() == Some(card_id.as_str())
                            && matches!(c, ContextItem::Link { url: u, .. } if u == url)
                    });
                    if dup {
                        return Err("That link is already on this thread".into());
                    }
                }
                ContextScope::Board => {
                    let count = b.contexts.values().filter(|c| c.is_board()).count();
                    if count >= MAX_BOARD_CONTEXT {
                        return Err(format!("A board can hold up to {MAX_BOARD_CONTEXT} shared items"));
                    }
                    let dup = b.contexts.values().any(|c| {
                        c.is_board() && matches!(c, ContextItem::Link { url: u, .. } if u == url)
                    });
                    if dup {
                        return Err("That link is already shared with the board".into());
                    }
                }
            }
        }
        Ok(())
    }

    /// Commits a normalized context document: caches fetched text privately on disk (0o600)
    /// and syncs metadata only (source, url, title, docKind, via, fetchedAt) to the room.
    pub(crate) fn attach_normalized_context(&mut self, doc: NormalizedContext, scope: ContextScope, cx: &mut Context<Self>) -> Result<String, String> {
        if !is_https_url(&doc.url) {
            return Err("Link must start with https://".into());
        }
        if doc.title.trim().is_empty() {
            return Err("Give the link a title".into());
        }
        if doc.title.chars().count() > MAX_TITLE {
            return Err(format!("Keep the title under {MAX_TITLE} characters"));
        }
        self.validate_link_scope(&doc.url, &scope)?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut wrote_text = false;
        let mut preview: Option<String> = None;
        if let Some(text) = &doc.text {
            if !text.trim().is_empty() {
                if let Err(e) = store::write_context_text(&self.cfg.data_dir, &id, text) {
                    return Err(format!("Couldn't save context locally: {e}"));
                }
                wrote_text = true;
                preview = text_preview(text);
            }
        }
        let source = ContextSource::from_url(&doc.url);
        let item = ContextItem::Link {
            id: id.clone(),
            url: doc.url,
            title: doc.title,
            source,
            doc_kind: Some(doc.doc_kind),
            via: Some(doc.via),
            fetched_at: doc.fetched_at,
            shared: false,
            shared_size: None,
            shared_hash: None,
            added_by: self.my_id().into(),
            at: t3::now_iso(),
            scope: scope.clone(),
        };
        if !self.send(Op::ContextAdd { item: item.clone() }, cx) {
            store::remove_context_text(&self.cfg.data_dir, &id);
            return Err("Not connected to the board right now".into());
        }
        if wrote_text {
            self.local_text_ids.insert(id.clone());
            if let Some(p) = preview {
                self.local_text_previews.insert(id.clone(), p);
            }
            self.share_if_direct(item, cx);
        }
        self.mark_newly_added_context(&id, &scope);
        Ok(id)
    }

    /// On a Direct board, teammates read what you add straight from your machine, with no Share click.
    fn share_if_direct(&mut self, item: ContextItem, cx: &mut Context<Self>) {
        if self.board.as_ref().is_some_and(|b| b.sharing_mode == SharingMode::Direct) {
            self.share_item(item, cx);
        }
    }

    pub fn submit_context_link(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.context_form.clone() else { return };
        if form.resolving {
            return;
        }
        let url = self.inputs.context_url.read(cx).value().trim().to_string();
        if !is_https_url(&url) {
            return self.toast("Paste an https:// link", cx);
        }
        let raw_title = self.inputs.context_title.read(cx).value().trim().to_string();
        if raw_title.chars().count() > MAX_TITLE {
            return self.toast(format!("Keep the title under {MAX_TITLE} characters"), cx);
        }
        let scope = match form.thread_id {
            Some(card_id) => ContextScope::Thread { card_id },
            None => ContextScope::Board,
        };
        if let Err(err) = self.validate_link_scope(&url, &scope) {
            return self.toast(err, cx);
        }

        // If the pasted URL belongs to a connected MCP source, automatically resolve title & content through its adapter.
        let detected = ContextSource::from_url(&url);
        let adapter = adapter_for(detected);
        if self.is_source_connected(detected) {
            if let McpSupport::Supported { endpoint, .. } = adapter.mcp_support() {
                if let Some(auth) = self.context_auth.get(adapter.key()).cloned() {
                    if let Some(f) = self.context_form.as_mut() {
                        f.resolving = true;
                    }
                    cx.notify();
                    let key = adapter.key().to_string();
                    let display = adapter.display_name().to_string();
                    let custom_title = if raw_title.is_empty() { None } else { Some(raw_title.clone()) };
                    let url_clone = url.clone();
                    let fallback_title = custom_title.clone();
                    let task = cx.background_executor().spawn(async move {
                        let mut session = McpSession::new(endpoint, auth);
                        let res = adapter.fetch(&mut session, &url_clone, fallback_title.as_deref());
                        let updated = if session.auth_updated { Some(session.auth) } else { None };
                        (res, updated)
                    });
                    cx.spawn(async move |this, cx| {
                        let (res, updated) = task.await;
                        let _ = this.update(cx, |s, cx| {
                            if let Some(auth) = updated {
                                s.context_auth.insert(key.clone(), auth);
                                let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                            }
                            let (doc, note) = match res {
                                Ok(mut d) => {
                                    if let Some(t) = custom_title.filter(|t| !t.trim().is_empty()) {
                                        d.title = t;
                                    }
                                    (d, Some(format!("Added from {display}")))
                                }
                                Err(_) => {
                                    let d = adapter_for(detected).normalize_link(&url, custom_title.as_deref());
                                    (d, Some(format!("Couldn't read from {display}. Added as a link instead.")))
                                }
                            };
                            match s.attach_normalized_context(doc, scope, cx) {
                                Ok(_) => {
                                    s.context_form = None;
                                    if let Some(n) = note {
                                        s.toast(n, cx);
                                    }
                                }
                                Err(err) => {
                                    if let Some(f) = s.context_form.as_mut() {
                                        f.resolving = false;
                                    }
                                    s.toast(err, cx);
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    return;
                }
            }
        }

        let user_title = if raw_title.is_empty() { None } else { Some(raw_title.clone()) };
        let doc = adapter.normalize_link(&url, user_title.as_deref());
        match self.attach_normalized_context(doc, scope.clone(), cx) {
            Ok(item_id) => {
                self.context_form = None;
                self.start_agent_context_fetch(item_id, url, scope, user_title, false, cx);
            }
            Err(err) => self.toast(err, cx),
        }
        cx.notify();
    }

    pub fn agent_hint_for_form(&self, form: &ContextForm) -> Option<String> {
        if !self.can_send_to_agent() {
            return None;
        }
        if let Some(cid) = form.thread_id.as_deref()
            && self.card(cid).and_then(|c| c.t3).is_some()
        {
            return Some("Your card's agent will read this link using its connected apps.".into());
        }
        if let Some(m) = self.model.as_ref() {
            let name = t3::agent_display_name(&m.instance_id);
            return Some(format!("{name} will read this link using its connected apps."));
        }
        None
    }

    pub(crate) fn resolve_agent_fetch_plan(&self, scope: &ContextScope, allow_fallback_model: bool) -> Option<AgentFetchPlan> {
        if !self.can_send_to_agent() {
            return None;
        }
        let chosen = |m: &Model| {
            AgentFetchPlan::ChosenModel(t3::AgentTarget {
                provider_instance_id: m.instance_id.clone(),
                model: m.model.clone(),
                project_id: self.chosen_project().map(|p| p.id),
                display_name: t3::agent_display_name(&m.instance_id),
                ..Default::default()
            })
        };
        match scope {
            ContextScope::Thread { card_id } => {
                if let Some(t3_ref) = self.card(card_id).and_then(|c| c.t3) {
                    return Some(AgentFetchPlan::CardThread { thread_id: t3_ref.thread_id });
                }
                if let Some(m) = self.model.as_ref() {
                    return Some(chosen(m));
                }
                if allow_fallback_model
                    && let Some(m) = self.chosen_model()
                {
                    return Some(chosen(&m));
                }
                None
            }
            ContextScope::Board => {
                if let Some(sel) = self.selected.as_deref()
                    && let Some(card) = self.card(sel)
                    && card.owner_id == self.my_id()
                    && let Some(t3_ref) = card.t3
                {
                    return Some(AgentFetchPlan::CardThread { thread_id: t3_ref.thread_id });
                }
                if let Some(m) = self.model.as_ref() {
                    return Some(chosen(m));
                }
                if allow_fallback_model
                    && let Some(m) = self.chosen_model()
                {
                    return Some(chosen(&m));
                }
                None
            }
        }
    }

    fn start_agent_context_fetch(
        &mut self,
        item_id: String,
        url: String,
        scope: ContextScope,
        custom_title: Option<String>,
        allow_fallback_model: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.agent_fetch_cancels.remove(&item_id) {
            prev.store(true, Ordering::Relaxed);
        }
        let Some(plan) = self.resolve_agent_fetch_plan(&scope, allow_fallback_model) else {
            self.refreshing_context.remove(&item_id);
            if self.can_send_to_agent() && allow_fallback_model {
                self.toast("Pick a model or start a thread to read this link with your agent", cx);
            }
            return;
        };
        let initial_label = match &plan {
            AgentFetchPlan::CardThread { .. } => "agent".to_string(),
            AgentFetchPlan::ChosenModel(t) => t.display_name.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.agent_fetch_cancels.insert(item_id.clone(), cancel.clone());
        self.agent_fetching_context.insert(item_id.clone(), initial_label);
        self.context_agent_notes.remove(&item_id);
        cx.notify();

        let t3 = self.t3.clone();
        let req_key = format!("collabcore:fetch:{item_id}:{}", Utc::now().timestamp_millis());
        let fallback_title = custom_title.clone();
        let url_clone = url.clone();
        let models = self.models.clone();
        let task = cx.background_executor().spawn(async move {
            let target = match plan {
                AgentFetchPlan::CardThread { thread_id } => t3::thread_agent_target(&t3, &thread_id)?,
                AgentFetchPlan::ChosenModel(t) => t,
            };
            t3::fetch_context_via_agent(&t3, &t3::ladder(&models, &target), &url_clone, fallback_title.as_deref(), &req_key, &cancel)
        });

        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.agent_fetching_context.remove(&item_id);
                s.agent_fetch_cancels.remove(&item_id);
                s.refreshing_context.remove(&item_id);
                let still_exists = s
                    .board
                    .as_ref()
                    .and_then(|b| b.contexts.get(&item_id))
                    .is_some();
                if !still_exists {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(t3::AgentFetchOutcome::Cancelled) => {}
                    Ok(t3::AgentFetchOutcome::Fetched { mut doc, agent_name, read_by, .. }) => {
                        let agent_name = if read_by.is_empty() { agent_name } else { read_by };
                        if let Some(t) = custom_title.filter(|t| !t.trim().is_empty()) {
                            doc.title = t;
                        }
                        let mut updated_bytes: Option<Vec<u8>> = None;
                        if let Some(text) = &doc.text {
                            if !text.trim().is_empty() {
                                if store::write_context_text(&s.cfg.data_dir, &item_id, text).is_ok() {
                                    s.local_text_ids.insert(item_id.clone());
                                    if let Some(p) = text_preview(text) {
                                        s.local_text_previews.insert(item_id.clone(), p);
                                    }
                                    updated_bytes = Some(text.as_bytes().to_vec());
                                }
                            }
                        }
                        s.context_agent_notes.remove(&item_id);
                        let patch = ContextLinkPatch {
                            title: Some(doc.title),
                            doc_kind: Some(doc.doc_kind),
                            via: Some(ContextVia::Mcp),
                            fetched_at: doc.fetched_at,
                        };
                        let was_shared = s
                            .board
                            .as_ref()
                            .and_then(|b| b.contexts.get(&item_id))
                            .is_some_and(ContextItem::is_shared);
                        if s.send(Op::ContextPatch { id: item_id.clone(), patch }, cx) {
                            s.mark_newly_added_context(&item_id, &scope);
                            if was_shared && updated_bytes.is_some() {
                                s.share_context(item_id.clone(), cx);
                            }
                            s.toast(format!("Read with {agent_name}"), cx);
                        }
                    }
                    Ok(t3::AgentFetchOutcome::NoConnector { connector_name, agent_name }) => {
                        let message = if connector_name.contains('.') {
                            format!(
                                "{agent_name} doesn't have a connector for {connector_name} turned on. Turn it on in {agent_name}'s connectors, then click Refresh."
                            )
                        } else {
                            format!(
                                "{agent_name} doesn't have a {connector_name} connector turned on. Turn on {connector_name} in {agent_name}'s connectors, then click Refresh."
                            )
                        };
                        s.context_agent_notes.insert(
                            item_id.clone(),
                            AgentContextNote {
                                kind: "no-connector",
                                message,
                                connector: Some(connector_name.clone()),
                                agent: Some(agent_name.clone()),
                            },
                        );
                        s.toast(format!("{agent_name} doesn't have a {connector_name} connector turned on"), cx);
                    }
                    Ok(t3::AgentFetchOutcome::AuthRequired { connector_name, agent_name }) => {
                        let message = format!(
                            "{connector_name} in {agent_name} needs sign-in. Reconnect {connector_name} in {agent_name}, then click Refresh."
                        );
                        s.context_agent_notes.insert(
                            item_id.clone(),
                            AgentContextNote {
                                kind: "auth-required",
                                message,
                                connector: Some(connector_name.clone()),
                                agent: Some(agent_name.clone()),
                            },
                        );
                        s.toast(format!("Sign in to {connector_name} in {agent_name}, then refresh"), cx);
                    }
                    Ok(t3::AgentFetchOutcome::ApprovalNeeded { agent_name }) => {
                        let message = format!(
                            "{agent_name} paused for permission to read this link. Reconnect T3 Code with Full access, then click Refresh."
                        );
                        s.context_agent_notes.insert(
                            item_id.clone(),
                            AgentContextNote {
                                kind: "approval-needed",
                                message,
                                connector: None,
                                agent: Some(agent_name.clone()),
                            },
                        );
                        s.toast(format!("{agent_name} needs Full access in T3 Code to read links"), cx);
                    }
                    Ok(t3::AgentFetchOutcome::Failed { agent_name, reason }) => {
                        let message = format!("{agent_name} couldn't read this link ({reason}). The link was kept.");
                        s.context_agent_notes.insert(
                            item_id.clone(),
                            AgentContextNote {
                                kind: "failed",
                                message,
                                connector: None,
                                agent: Some(agent_name.clone()),
                            },
                        );
                        s.toast(format!("Couldn't read link with {agent_name}"), cx);
                    }
                    Err(e) => {
                        let message = format!("Couldn't read this link with your agent ({e}). The link was kept.");
                        s.context_agent_notes.insert(
                            item_id.clone(),
                            AgentContextNote { kind: "failed", message, connector: None, agent: None },
                        );
                        s.toast(format!("Couldn't read link: {e}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Refreshes an owner's context item: uses direct remote MCP when connected (e.g. Notion),
    /// otherwise reads through the card's T3 Code agent.
    pub fn refresh_context(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.refreshing_context.contains(&item_id) || self.agent_fetching_context.contains_key(&item_id) {
            return;
        }
        let Some(ContextItem::Link { url, title, source, added_by, scope, .. }) =
            self.board.as_ref().and_then(|b| b.contexts.get(&item_id)).cloned()
        else {
            return;
        };
        if added_by != self.my_id() {
            return;
        }
        let adapter = adapter_for(source);
        if self.is_source_connected(source)
            && let McpSupport::Supported { endpoint, .. } = adapter.mcp_support()
            && let Some(auth) = self.context_auth.get(adapter.key()).cloned()
        {
            self.refreshing_context.insert(item_id.clone());
            cx.notify();
            let key = adapter.key().to_string();
            let display = adapter.display_name().to_string();
            let task = cx.background_executor().spawn(async move {
                let mut session = McpSession::new(endpoint, auth);
                let res = adapter.fetch(&mut session, &url, Some(&title));
                let updated = if session.auth_updated { Some(session.auth) } else { None };
                (res, updated)
            });
            cx.spawn(async move |this, cx| {
                let (res, updated) = task.await;
                let _ = this.update(cx, |s, cx| {
                    s.refreshing_context.remove(&item_id);
                    if let Some(auth) = updated {
                        s.context_auth.insert(key.clone(), auth);
                        let _ = store::write(&s.cfg.data_dir, "context-auth.json", &s.context_auth);
                    }
                    match res {
                        Ok(doc) => {
                            let mut updated_bytes: Option<Vec<u8>> = None;
                            if let Some(text) = &doc.text {
                                if !text.trim().is_empty() {
                                    if store::write_context_text(&s.cfg.data_dir, &item_id, text).is_ok() {
                                        s.local_text_ids.insert(item_id.clone());
                                        if let Some(p) = text_preview(text) {
                                            s.local_text_previews.insert(item_id.clone(), p);
                                        }
                                        updated_bytes = Some(text.as_bytes().to_vec());
                                    }
                                }
                            }
                            s.context_agent_notes.remove(&item_id);
                            let patch = ContextLinkPatch {
                                title: Some(doc.title),
                                doc_kind: Some(doc.doc_kind),
                                via: Some(ContextVia::Mcp),
                                fetched_at: doc.fetched_at,
                            };
                            let was_shared = s
                                .board
                                .as_ref()
                                .and_then(|b| b.contexts.get(&item_id))
                                .is_some_and(ContextItem::is_shared);
                            if s.send(Op::ContextPatch { id: item_id.clone(), patch }, cx) {
                                s.mark_newly_added_context(&item_id, &scope);
                                if was_shared && updated_bytes.is_some() {
                                    s.share_context(item_id.clone(), cx);
                                }
                                s.toast(format!("Refreshed from {display}"), cx);
                            }
                        }
                        Err(e) => {
                            s.toast(format!("Couldn't refresh from {display}: {e}"), cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if self.can_send_to_agent() {
            self.refreshing_context.insert(item_id.clone());
            self.start_agent_context_fetch(item_id, url, scope, None, true, cx);
        } else {
            self.toast("Connect T3 Code to read this link with your agent", cx);
        }
    }

    fn mark_newly_added_context(&mut self, item_id: &str, scope: &ContextScope) {
        let my_id = self.my_id().to_string();
        match scope {
            ContextScope::Thread { card_id } => {
                if self.card(card_id).is_some_and(|c| c.owner_id == my_id && c.t3.is_some()) {
                    self.pending_send_context.insert((card_id.clone(), item_id.to_string()));
                }
            }
            ContextScope::Board => {
                for c in self.threads_on_board() {
                    if c.owner_id == my_id && c.t3.is_some() {
                        self.pending_send_context.insert((c.id, item_id.to_string()));
                    }
                }
            }
        }
    }

    pub fn pick_context_file(&mut self, card_id: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Add file context".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |s, cx| {
                    if let Err(err) = s.add_context_file_from_path(&card_id, &path, cx) {
                        s.toast(err, cx);
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn add_context_file_from_path(&mut self, card_id: &str, src: &Path, cx: &mut Context<Self>) -> Result<String, String> {
        let Some(card) = self.card(card_id) else {
            return Err("Select a thread first".into());
        };
        if card.owner_id != self.my_id() {
            return Err("Only the thread owner can add files".into());
        }
        if let Some(b) = &self.board {
            let count = b.contexts.values().filter(|c| c.thread_card_id() == Some(card_id)).count();
            if count >= MAX_THREAD_CONTEXT {
                return Err(format!("A thread can hold up to {MAX_THREAD_CONTEXT} context items"));
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (name, size, dest) = store::copy_context_file(&self.cfg.data_dir, &id, src, MAX_FILE_BYTES, MAX_TITLE)?;
        let scope = ContextScope::Thread { card_id: card_id.to_string() };
        let item = ContextItem::File {
            id: id.clone(),
            name,
            size,
            shared: false,
            shared_size: None,
            shared_hash: None,
            added_by: self.my_id().into(),
            at: t3::now_iso(),
            scope: scope.clone(),
        };
        if !self.send(Op::ContextAdd { item: item.clone() }, cx) {
            store::remove_context_file(&self.cfg.data_dir, &id);
            return Err("Not connected to the board right now".into());
        }
        self.local_files.insert(id.clone(), dest.to_string_lossy().into_owned());
        let _ = store::write(&self.cfg.data_dir, "context-files.json", &self.local_files);
        self.share_if_direct(item, cx);
        self.mark_newly_added_context(&id, &scope);
        cx.notify();
        Ok(id)
    }

    pub fn drop_context_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(card_id) = self.selected.clone() else {
            self.toast("Select a card, then drop the file on it.", cx);
            return;
        };
        if let Err(e) = self.add_context_file_from_path(&card_id, &path, cx) {
            self.toast(e, cx);
        }
    }

    pub fn remove_context(&mut self, id: String, cx: &mut Context<Self>) {
        let was_shared = self
            .board
            .as_ref()
            .and_then(|b| b.contexts.get(&id))
            .is_some_and(ContextItem::is_shared);
        if self.send(Op::ContextDel { id: id.clone() }, cx) {
            if was_shared && let Some(transport) = self.transport.clone() {
                let id_clone = id.clone();
                cx.background_executor()
                    .spawn(async move {
                        let _ = transport.unpublish(&id_clone);
                    })
                    .detach();
            }
            if self.local_files.remove(&id).is_some() {
                store::remove_context_file(&self.cfg.data_dir, &id);
                let _ = store::write(&self.cfg.data_dir, "context-files.json", &self.local_files);
            }
            if self.fetched_hashes.remove(&id).is_some() {
                let _ = store::write(&self.cfg.data_dir, "fetched-context.json", &self.fetched_hashes);
            }
            self.local_text_ids.remove(&id);
            self.local_text_previews.remove(&id);
            self.agent_fetching_context.remove(&id);
            if let Some(cancel) = self.agent_fetch_cancels.remove(&id) {
                cancel.store(true, Ordering::Relaxed);
            }
            self.context_agent_notes.remove(&id);
            self.context_fetch_errors.remove(&id);
            store::remove_context_text(&self.cfg.data_dir, &id);
            self.pending_send_context.retain(|(_, item_id)| item_id != &id);
        }
        cx.notify();
    }

    /// One-time transition of an existing board from "Not shared" to Direct or Stored.
    pub fn set_board_sharing_mode(&mut self, mode: SharingMode, cx: &mut Context<Self>) {
        if !matches!(mode, SharingMode::Direct | SharingMode::Stored) {
            return;
        }
        if self.board.as_ref().map(|b| b.sharing_mode) != Some(SharingMode::None) {
            return;
        }
        let direct_lookup = if mode == SharingMode::Direct {
            match self.resolve_direct_lookup(self.upgrade_direct_lookup, cx) {
                Ok(DirectLookup::Default) => None, // Omit for backward compatibility with pre-redeploy room service.
                Ok(other) => Some(other),
                Err(e) => return self.toast(e, cx),
            }
        } else {
            None
        };
        if mode == SharingMode::Stored {
            if let Some(r) = self.room.as_mut() {
                if r.sharing_key.is_none() {
                    r.sharing_key = Some(sharing::generate_board_key());
                    let mut rooms: Rooms = store::read_rooms(&self.cfg.data_dir);
                    if let Some(saved) = rooms.rooms.iter_mut().find(|x| x.id == r.id) {
                        saved.sharing_key = r.sharing_key.clone();
                    }
                    self.saved_rooms = rooms.rooms.clone();
                    let _ = store::write(&self.cfg.data_dir, "rooms.json", &rooms);
                }
            }
        }
        if self.send(Op::BoardSharing { mode, direct_lookup }, cx) {
            self.board_sharing_picker = None;
            self.toast(format!("Content sharing set to {}", mode.label()), cx);
        }
        cx.notify();
    }

    pub fn can_share_item(&self, item: &ContextItem) -> bool {
        if self.transport.is_none() || item.added_by() != self.my_id() {
            return false;
        }
        match item {
            ContextItem::File { id, .. } => self.local_files.contains_key(id),
            ContextItem::Link { id, via, .. } => ContextVia::has_text(*via) && self.local_text_ids.contains(id),
        }
    }

    pub fn sharing_banner_note(&self) -> Option<String> {
        self.transport.as_ref().and_then(|t| t.unavailable_reason("", true))
    }

    pub fn context_fetch_state(&self, item: &ContextItem) -> FetchAvailability {
        if self.fetching_context.contains(item.id()) {
            return FetchAvailability::Fetching;
        }
        if let Some(expected_hash) = item.shared_hash() {
            if self.fetched_hashes.get(item.id()).map(String::as_str) == Some(expected_hash) {
                return FetchAvailability::Ready;
            }
        }
        let owner_name = self.name_of(item.added_by());
        let owner_online = self.online.iter().any(|id| id == item.added_by());
        if let Some(reason) = self.transport.as_ref().and_then(|t| t.unavailable_reason(&owner_name, owner_online)) {
            return FetchAvailability::Unavailable(reason);
        }
        FetchAvailability::Available
    }

    pub fn share_context(&mut self, item_id: String, cx: &mut Context<Self>) {
        let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(&item_id)).cloned() else { return };
        self.share_item(item, cx);
    }

    fn share_item(&mut self, item: ContextItem, cx: &mut Context<Self>) {
        let item_id = item.id().to_string();
        if self.sharing_context.contains(&item_id) {
            return;
        }
        let Some(transport) = self.transport.clone() else { return };
        if item.added_by() != self.my_id() {
            return;
        }
        let data_dir = self.cfg.data_dir.clone();
        let local_files = self.local_files.clone();
        let cap = if item.is_file() { MAX_FILE_BYTES } else { MAX_SHARED_TEXT_BYTES };
        self.sharing_context.insert(item_id.clone());
        cx.notify();
        let id_bg = item_id.clone();
        let task = cx.background_executor().spawn(async move {
            let bytes = read_owned_item_bytes(&item, &data_dir, &local_files)
                .ok_or_else(|| "Local content isn't on this machine.".to_string())?;
            if bytes.is_empty() {
                return Err("This item has no content to share.".into());
            }
            let size = bytes.len() as u64;
            if size > cap {
                return Err("This item is too large to share.".into());
            }
            let hash = store::sha256_hex(&bytes);
            transport.publish(&id_bg, &bytes)?;
            Ok::<(u64, String), String>((size, hash))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.sharing_context.remove(&item_id);
                match result {
                    Ok((size, hash)) => {
                        if s.send(
                            Op::ContextShare {
                                id: item_id.clone(),
                                shared: true,
                                shared_size: Some(size),
                                shared_hash: Some(hash),
                            },
                            cx,
                        ) {
                            s.toast("Shared with team", cx);
                        }
                    }
                    Err(e) => {
                        if e.to_ascii_lowercase().contains("storage limit") {
                            s.limit_notice = Some(LimitNotice {
                                code: "storage_limit_reached".into(),
                                message: e.clone(),
                                used: None,
                                limit: None,
                            });
                        }
                        s.toast(e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn unshare_context(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.sharing_context.contains(&item_id) {
            return;
        }
        let Some(transport) = self.transport.clone() else { return };
        let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(&item_id)) else { return };
        if item.added_by() != self.my_id() {
            return;
        }
        if self.send(
            Op::ContextShare {
                id: item_id.clone(),
                shared: false,
                shared_size: None,
                shared_hash: None,
            },
            cx,
        ) {
            let id_bg = item_id.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = transport.unpublish(&id_bg);
                })
                .detach();
            self.toast("Stopped sharing", cx);
        }
        cx.notify();
    }

    pub fn get_shared_context(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.fetching_context.contains(&item_id) {
            return;
        }
        let Some(transport) = self.transport.clone() else { return };
        let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(&item_id)).cloned() else { return };
        if item.added_by() == self.my_id() || !item.is_shared() {
            return;
        }
        let (Some(expected_size), Some(expected_hash)) = (item.shared_size(), item.shared_hash().map(String::from)) else {
            return;
        };
        let owner_name = self.name_of(item.added_by());
        let owner_online = self.online.iter().any(|id| id == item.added_by());
        if let Some(reason) = transport.unavailable_reason(&owner_name, owner_online) {
            self.toast(reason, cx);
            return;
        }
        let req = FetchRequest {
            item_id: item_id.clone(),
            owner_id: item.added_by().to_string(),
            owner_name,
            expected_size,
            expected_hash: expected_hash.clone(),
            max_bytes: if item.is_file() { MAX_FILE_BYTES } else { MAX_SHARED_TEXT_BYTES },
        };
        self.fetching_context.insert(item_id.clone());
        self.context_fetch_errors.remove(&item_id);
        cx.notify();
        let data_dir = self.cfg.data_dir.clone();
        let item_clone = item.clone();
        let task = cx.background_executor().spawn(async move {
            let bytes = sharing::fetch_verified(transport.as_ref(), &req)?;
            match &item_clone {
                ContextItem::Link { id, .. } => {
                    let text = String::from_utf8(bytes)
                        .map_err(|_| "The shared item couldn't be read as text, so it was discarded.".to_string())?;
                    store::write_context_text(&data_dir, id, &text)
                        .map_err(|e| format!("Couldn't save item locally: {e}"))?;
                    Ok::<Option<String>, String>(None)
                }
                ContextItem::File { id, name, .. } => {
                    let dest = store::write_context_file_bytes(&data_dir, id, name, &bytes)?;
                    Ok(Some(dest.to_string_lossy().into_owned()))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.fetching_context.remove(&item_id);
                match result {
                    Ok(file_path) => {
                        if let Some(path) = file_path {
                            s.local_files.insert(item_id.clone(), path);
                            let _ = store::write(&s.cfg.data_dir, "context-files.json", &s.local_files);
                        } else {
                            s.local_text_ids.insert(item_id.clone());
                            if let Some(text) = store::read_context_text(&s.cfg.data_dir, &item_id)
                                && let Some(p) = text_preview(&text)
                            {
                                s.local_text_previews.insert(item_id.clone(), p);
                            }
                        }
                        s.fetched_hashes.insert(item_id.clone(), expected_hash);
                        let _ = store::write(&s.cfg.data_dir, "fetched-context.json", &s.fetched_hashes);
                        s.context_fetch_errors.remove(&item_id);
                        s.mark_newly_added_context(&item_id, item.scope());
                        s.toast("Saved on your machine", cx);
                    }
                    Err(err) => {
                        s.context_fetch_errors.insert(item_id.clone(), err.clone());
                        s.toast(err, cx);
                    }
                }
                s.auto_fetch_shared_context(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn send_context_to_agent(&mut self, card_id: String, item_id: String, cx: &mut Context<Self>) {
        if !self.can_send_to_agent() {
            return;
        }
        let key = (card_id.clone(), item_id.clone());
        if self.sending_context.contains(&key) {
            return;
        }
        let Some(card) = self.card(&card_id) else { return };
        let Some(t3_ref) = card.t3.clone() else { return };
        if !self.drives(&card) {
            return;
        }
        let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(&item_id)).cloned() else { return };
        let message = match &item {
            ContextItem::Link { .. } => {
                format!(
                    "Added context:\n{}",
                    format_context_entry(&item, &self.cfg.data_dir, &self.local_files, &self.t3_mcp_servers)
                )
            }
            ContextItem::File { name, .. } => {
                let Some(path) = self.local_files.get(&item_id) else {
                    return self.toast("Local file is not available on this machine", cx);
                };
                format!("Added context file: {name} — local path: {path}")
            }
        };
        self.last_send_context_message = Some(message.clone());
        self.sending_context.insert(key.clone());
        cx.notify();
        let t3 = self.t3.clone();
        let thread_id = t3_ref.thread_id;
        let req_id = format!("collabcore:ctx:{card_id}:{item_id}:{}", Utc::now().timestamp_millis());
        let task = cx.background_executor().spawn(async move {
            t3::send_message(&t3, &thread_id, &message, &req_id)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.sending_context.remove(&key);
                match res {
                    Ok(()) => {
                        s.pending_send_context.remove(&key);
                        s.toast("Sent context to agent", cx);
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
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
        if !self.validate_title_goal(&title, &goal, cx) {
            return;
        }
        self.patch(&id, json!({ "title": title, "goal": goal, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn close_card(&mut self, id: String, how: CloseAs, cx: &mut Context<Self>) {
        let reason = match how {
            CloseAs::Done => None,
            CloseAs::Dropped => Some(self.inputs.reason.read(cx).value().trim().to_string()).filter(|r| !r.is_empty()),
        };
        if reason.as_ref().is_some_and(|r| r.chars().count() > MAX_REASON) {
            return self.toast(format!("Keep the reason under {MAX_REASON} characters"), cx);
        }
        let closed = Closed { as_: how, reason, summary: None, by: self.my_id().into(), at: t3::now_iso() };
        self.dropping = false;
        self.patch(&id, json!({ "closed": closed, "updatedAt": closed.at }), cx);
    }

    /// Mark done asks for a short summary, prefilled from the agent's latest line.
    pub fn start_finish(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.must_review(&id) {
            return self.toast(MUST_REVIEW_FIRST, cx);
        }
        let latest = self.card(&id).and_then(|c| c.facts).and_then(|f| f.latest).map(|l| l.text).unwrap_or_default();
        self.finishing = Some(id);
        self.props.results.clear();
        self.dropping = false;
        self.asking = None;
        self.inputs.summary.update(cx, |s, cx| {
            s.set_value(latest, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Closes the card as done with its summary, and reports the summary and PR links to the parent card's inbox.
    pub fn finish_card(&mut self, id: String, cx: &mut Context<Self>) {
        let summary = self.inputs.summary.read(cx).value().trim().to_string();
        if summary.chars().count() > MAX_TEXT {
            return self.toast(format!("Keep the summary under {MAX_TEXT} characters"), cx);
        }
        let Some(card) = self.card(&id) else { return };
        if self.must_review(&id) {
            return self.toast(MUST_REVIEW_FIRST, cx);
        }
        let closed = Closed { as_: CloseAs::Done, reason: None, summary: Some(summary.clone()).filter(|s| !s.is_empty()), by: self.my_id().into(), at: t3::now_iso() };
        self.finishing = None;
        self.patch(&id, json!({ "closed": closed, "updatedAt": closed.at }), cx);
        let Some(parent) = card.parent_id.clone().filter(|p| self.card(p).is_some()) else { return };
        let prs: Vec<String> = card.facts.iter().flat_map(|f| &f.pull_requests).filter(|p| p.state != PrState::Closed).map(|p| p.url.clone()).collect();
        let mut text = if summary.is_empty() { format!("{} is done.", card.title) } else { format!("{} is done: {summary}", card.title) };
        if !prs.is_empty() {
            text.push_str(&format!("\nPull requests: {}", prs.join(" ")));
        }
        for (title, url) in self.picked_results(&card.id) {
            text.push_str(&format!("\nResult: {title}{}", url.map(|u| format!(" {u}")).unwrap_or_default()));
        }
        self.props.results.clear();
        let notice = Notice {
            id: uuid::Uuid::new_v4().to_string(),
            to: parent,
            kind: NoticeKind::Report,
            text: text.chars().take(MAX_TEXT).collect(),
            from: NoticeFrom { source: "thread".into(), item_id: None, decision_id: None, card_id: Some(card.id), prs },
            state: NoticeState::New,
            by: self.my_id().into(),
            at: t3::now_iso(),
        };
        self.send(Op::NoticeAdd { notice }, cx);
    }

    /// Pull sends a notice into the card's own T3 thread, then marks it pulled. Nothing reaches a thread without this click.
    pub fn pull_notice(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(n) = self.board.as_ref().and_then(|b| b.notices.get(&id)).cloned() else { return };
        let Some(card) = self.card(&n.to) else { return };
        if !self.drives(&card) {
            return self.toast("Only the person building this thread can pull it in", cx);
        }
        let Some(t3_ref) = card.t3.clone() else {
            return self.toast("This card has no T3 Code thread yet. Launch or attach one, then pull.", cx);
        };
        if !self.can_send_to_agent() {
            return self.toast("Connect T3 Code first", cx);
        }
        if !self.pulling.insert(id.clone()) {
            return;
        }
        let mut message = format!("{} from the board:\n{}", notice_label(n.kind), n.text);
        let source = self.board.as_ref().map(|b| crate::proposals::notice_source(b, &n)).unwrap_or_default();
        if !source.is_empty() {
            message.push_str(&format!("\nFrom: {source}"));
        }
        self.last_pull_message = Some(message.clone());
        cx.notify();
        let t3 = self.t3.clone();
        let req_id = format!("collabcore:notice:{id}");
        let task = cx.background_executor().spawn(async move { t3::send_message(&t3, &t3_ref.thread_id, &message, &req_id) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.pulling.remove(&id);
                match res {
                    Ok(()) => {
                        s.send(Op::NoticeState { id, state: NoticeState::Pulled }, cx);
                        s.toast("Sent to your agent", cx);
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Skip sets a notice aside. A must-review notice is pulled, never skipped.
    pub fn skip_notice(&mut self, id: String, cx: &mut Context<Self>) {
        if self.board.as_ref().and_then(|b| b.notices.get(&id)).is_some_and(|n| n.kind == NoticeKind::MustReview) {
            return self.toast("A must-review notice is pulled into the thread, not skipped", cx);
        }
        self.send(Op::NoticeState { id, state: NoticeState::Skipped }, cx);
    }

    /// The root's shared spec when this card's thread launched with an older version (and the card is open).
    pub fn spec_behind(&self, card: &ThreadCard) -> Option<Spec> {
        let sent = card.t3.as_ref()?.spec_version?;
        if card.closed.is_some() {
            return None;
        }
        self.board.as_ref().and_then(|b| root_spec(b, card)).filter(|s| s.version > sent)
    }

    /// Resend sends the new shared spec into the card's thread, then records that the thread has that version.
    pub fn resend_spec(&mut self, card_id: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&card_id) else { return };
        let (Some(spec), Some(mut t3_ref)) = (self.spec_behind(&card), card.t3.clone()) else { return };
        if !self.drives(&card) {
            return self.toast("Only the person building this thread can resend the spec", cx);
        }
        if !self.can_send_to_agent() {
            return self.toast("Connect T3 Code first", cx);
        }
        let key = format!("spec:{card_id}");
        if !self.pulling.insert(key.clone()) {
            return;
        }
        let message = format!("Shared spec changed to v{} (every branch follows it):\n{}", spec.version, spec.text.trim());
        self.last_pull_message = Some(message.clone());
        cx.notify();
        let t3 = self.t3.clone();
        let (thread_id, req_id) = (t3_ref.thread_id.clone(), format!("collabcore:spec:{card_id}:{}", spec.version));
        let task = cx.background_executor().spawn(async move { t3::send_message(&t3, &thread_id, &message, &req_id) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| {
                s.pulling.remove(&key);
                match res {
                    Ok(()) => {
                        t3_ref.spec_version = Some(spec.version);
                        s.patch(&card_id, json!({ "t3": t3_ref, "updatedAt": t3::now_iso() }), cx);
                        s.toast(format!("Sent spec v{} to your agent", spec.version), cx);
                    }
                    Err(e) => s.toast(e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn delete_card(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&id) else { return };
        self.deleting = None;
        if !self.can_plan(&card) {
            return self.toast("Only the creator or the board owner can delete this card", cx);
        }
        self.send(Op::CardDel { id }, cx);
        cx.notify();
    }

    pub fn set_assignee(&mut self, id: String, assignee: Option<String>, cx: &mut Context<Self>) {
        self.assigning = false;
        let Some(card) = self.card(&id) else { return };
        if !self.can_plan(&card) || card.t3.is_some() {
            return;
        }
        let assignee = assignee.filter(|a| a != &card.owner_id);
        self.patch(&id, json!({ "assigneeId": assignee, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn start_spec_edit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.card(&id).and_then(|c| c.spec).map(|s| s.text).unwrap_or_default();
        self.editing_spec = true;
        self.inputs.spec.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Each save of the shared spec adds one to its version.
    pub fn save_spec(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&id) else { return };
        let text = self.inputs.spec.read(cx).value().trim().to_string();
        if !self.can_plan(&card) {
            return;
        }
        if text.chars().count() > MAX_TEXT {
            return self.toast(format!("Keep the spec under {MAX_TEXT} characters"), cx);
        }
        let spec = Spec { text, version: card.spec.map_or(1, |s| s.version + 1), by: self.my_id().into(), at: t3::now_iso() };
        self.editing_spec = false;
        self.patch(&id, json!({ "spec": spec, "updatedAt": spec.at }), cx);
    }

    pub fn set_board_project(&mut self, project: Option<Project>, cx: &mut Context<Self>) {
        self.board_project_open = false;
        if !self.is_board_owner() {
            return;
        }
        self.send(Op::BoardProject { project: project.map(|p| BoardProject { id: p.id, title: p.name }) }, cx);
        cx.notify();
    }

    /// Board owner: forget which install holds this member id, so the member can join again from a new install.
    pub fn reset_member_identity(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.is_board_owner() || id == self.my_id() {
            return;
        }
        let name = self.board.as_ref().and_then(|b| b.members.get(&id)).map_or_else(|| id.clone(), |m| m.name.clone());
        if self.send(Op::MemberReset { id }, cx) {
            self.toast(format!("{name} can join again from a new install"), cx);
        }
    }

    /// My T3 Code threads that fit the board's project (all when the board has none).
    pub fn attachable_threads(&self) -> Vec<MyThread> {
        let project = self.board.as_ref().and_then(|b| b.project.as_ref()).map(|p| p.id.clone());
        self.threads.iter().filter(|t| project.is_none() || t.project_id == project).cloned().collect()
    }

    pub fn open_ask(&mut self, to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = Some(to);
        self.dropping = false;
        self.inputs.note.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn send_ask(&mut self, cx: &mut Context<Self>) {
        let (Some(card), Some(to)) = (self.selected.clone().and_then(|id| self.card(&id)), self.asking.clone()) else { return };
        let note = self.inputs.note.read(cx).value().trim().to_string();
        if card.owner_id != self.my_id() && note.is_empty() {
            return self.toast("Write the note first", cx);
        }
        if note.chars().count() > MAX_NOTE {
            return self.toast(format!("Keep the note under {MAX_NOTE} characters"), cx);
        }
        let ask = Ask { id: uuid::Uuid::new_v4().to_string(), card_id: card.id, from: self.my_id().into(), to, note, at: t3::now_iso() };
        if self.send(Op::AskAdd { ask }, cx) {
            self.asking = None;
        }
        cx.notify();
    }

    /// Accepting an ask opens its thread.
    pub fn resolve_ask(&mut self, id: String, how: AskOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.board.as_ref().and_then(|b| b.asks.get(&id)).map(|a| a.card_id.clone()) else { return };
        if self.send(Op::AskResolve { id, as_: how }, cx) && how == AskOutcome::Accepted && self.selected.as_ref() != Some(&card) {
            self.select(Some(card), Some(window), cx);
        }
        cx.notify();
    }

    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        self.patch(&id, json!({ "closed": null, "updatedAt": t3::now_iso() }), cx);
    }

    pub fn attach(&mut self, thread: MyThread, cx: &mut Context<Self>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        if !self.drives(&card) || card.t3.is_some() {
            return;
        }
        let t3 = T3Ref { environment_id: thread.environment_id, thread_id: thread.thread_id, spec_version: None };
        self.patch(&card.id, json!({ "t3": t3, "updatedAt": t3::now_iso() }), cx);
        let _ = self.poll_wake.unbounded_send(());
    }

    pub fn launch(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        let (Some(project), Some(model)) = (self.chosen_project(), self.chosen_model()) else { return };
        if !self.drives(&card) || card.t3.is_some() || self.busy {
            return;
        }
        let message = self
            .board
            .as_ref()
            .map(|b| launch_message(b, &card, &self.cfg.data_dir, &self.local_files, &self.t3_mcp_servers))
            .unwrap_or_default();
        let spec_version = self.board.as_ref().and_then(|b| root_spec(b, &card)).map_or(0, |s| s.version);
        self.last_launch_message = Some(message.clone());
        self.busy = true;
        cx.notify();
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move {
            t3::launch(&t3, &card.id, &project.id, &card.title, &message, &model).map(|r| (card.id, r))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((id, (mut t3, facts))) => {
                        t3.spec_version = Some(spec_version);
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
        if let Some(p) = self.board.as_ref().and_then(|b| b.project.as_ref()) {
            return Some(self.projects.iter().find(|x| x.id == p.id).cloned().unwrap_or(Project { id: p.id.clone(), name: p.title.clone() }));
        }
        let by_id = self.project.as_ref().and_then(|id| self.projects.iter().find(|p| &p.id == id));
        by_id.or(self.projects.first()).cloned()
    }

    pub fn chosen_model(&self) -> Option<Model> {
        let picked = self.model.as_ref().filter(|m| self.models.contains(m));
        picked.or(self.models.first()).cloned()
    }

    pub(crate) fn open_external(&mut self, url: &str, cx: &mut Context<Self>) {
        self.last_open_url = Some(url.to_string());
        if std::env::var_os("COLLABCORE_NO_OPEN_URL").is_none() {
            cx.open_url(url);
        }
        cx.notify();
    }

    pub fn open_https(&mut self, url: &str, cx: &mut Context<Self>) {
        if is_https_url(url) {
            self.open_external(url, cx);
        }
    }

    pub fn open_in_t3(&mut self, cx: &mut Context<Self>) {
        let Some(t3) = self.selected.clone().and_then(|id| self.card(&id)).and_then(|c| c.t3) else { return };
        let link = thread_link(&t3);
        eprintln!("open_url {link}");
        self.open_external(&link, cx);
    }

    /// The T3 Code web page for the selected card, when it is my card with a thread: that card's panel embeds it.
    /// Teammates' threads live on their machines, so their cards keep the summary panel.
    pub fn thread_page(&self) -> Option<String> {
        let card = self.selected.as_ref().and_then(|id| self.card(id)).filter(|c| c.owner_id == self.my_id())?;
        let t3 = card.t3?;
        Some(format!("{}/{}/{}", self.cfg.t3_origin, t3.environment_id, t3.thread_id))
    }

    /// The side panel takes the right of the window, so bring a newly selected card into the canvas left of it
    /// (the web client's setCenter on selection). A card already fully in view stays where it is.
    pub fn center_on_selected(&mut self, canvas: Size<Pixels>) {
        let Some(card) = self.selected.clone().and_then(|id| self.card(&id)) else { return };
        self.center_selected = false;
        let height = self.geometry.borrow().cards.get(&card.id).map_or(CARD_H, |b| f32::from(b.size.height) / self.zoom);
        let (left, top) = (card.x as f32 * self.zoom + self.pan.x, card.y as f32 * self.zoom + self.pan.y);
        let (w, h) = (f32::from(canvas.width), f32::from(canvas.height));
        if left >= 0. && top >= 0. && left + CARD_W * self.zoom <= w && top + height * self.zoom <= h {
            return;
        }
        self.pan = point(
            w / 2. - (card.x as f32 + CARD_W / 2.) * self.zoom,
            h / 2. - (card.y as f32 + height / 2.) * self.zoom,
        );
    }

    /// Frames the tree when a board first shows on the Map: top row near the top, centred, zoomed out to fit above the
    /// New thread button. The first pass guesses card heights; the second uses the painted ones, so it returns true while
    /// another frame is wanted. A hand pan or zoom stops it; resizing the window frames it again until then.
    pub fn fit_if_needed(&mut self, window: Size<Pixels>, canvas: Bounds<Pixels>) -> bool {
        if self.hand_moved || self.board.is_none() || canvas.size.width <= px(0.) {
            return false;
        }
        if self.fit_window != window {
            self.fit_window = window;
            self.fit_passes = 0;
        }
        if self.fit_passes >= 2 {
            return false;
        }
        let cards = self.threads_on_board();
        let (w, h) = (f32::from(canvas.size.width), f32::from(canvas.size.height));
        if cards.is_empty() {
            self.fit_passes = 2;
            (self.zoom, self.pan) = (1., point(0., 0.));
            return false;
        }
        let geometry = self.geometry.clone();
        let g = geometry.borrow();
        let painted_at = if g.zoom > 0. { g.zoom } else { self.zoom };
        let heights: Vec<Option<f32>> = cards.iter().map(|c| g.cards.get(&c.id).map(|b| f32::from(b.size.height) / painted_at)).collect();
        self.fit_passes = if heights.iter().all(Option::is_some) { 2 } else { self.fit_passes + 1 };
        let min_x = cards.iter().map(|c| c.x).fold(f64::MAX, f64::min) as f32;
        let min_y = cards.iter().map(|c| c.y).fold(f64::MAX, f64::min) as f32;
        let max_x = cards.iter().map(|c| c.x).fold(f64::MIN, f64::max) as f32 + CARD_W;
        let max_y = cards.iter().zip(&heights).map(|(c, h)| c.y as f32 + h.unwrap_or(CARD_H)).fold(f32::MIN, f32::max);
        let (bw, bh) = (max_x - min_x, max_y - min_y);
        let zoom = ((w - 2. * FIT_SIDE) / bw).min((h - FIT_TOP - FIT_BOTTOM) / bh).clamp(0.2, 1.);
        self.zoom = zoom;
        self.pan = point(w / 2. - (min_x + bw / 2.) * zoom, FIT_TOP - min_y * zoom);
        self.fit_passes < 2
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
                    "assignee": c.assignee_id.as_deref().and_then(name_of), "driver": name_of(c.driver()),
                    "spec": c.spec.as_ref().map(|s| json!({ "text": s.text, "version": s.version })),
                    "summary": c.closed.as_ref().and_then(|x| x.summary.clone()),
                    "rollup": self.rollup_line(&c.id),
                    "collisions": self.collisions_for(&c.id).into_iter().map(|(t, f)| json!({ "with": t, "files": f })).collect::<Vec<_>>(),
                    "notices": self.inbox_of(&c.id).iter().map(|n| json!({ "id": n.id, "kind": n.kind, "text": n.text, "state": n.state, "source": self.board.as_ref().map(|b| crate::proposals::notice_source(b, n)) })).collect::<Vec<_>>(),
                    "newNotices": self.new_notices(&c.id),
                    "mustReview": self.must_review(&c.id),
                    "specSent": c.t3.as_ref().and_then(|t| t.spec_version),
                    "specBehind": self.spec_behind(c).map(|s| s.version),
                    "prFiles": c.facts.as_ref().map(|f| f.pull_requests.iter().map(|p| json!({ "number": p.number, "state": p.state, "files": p.files })).collect::<Vec<_>>()).unwrap_or_default(),
                    "files": c.facts.as_ref().map(|f| f.files.clone()).unwrap_or_default(),
                    "endpoints": c.scope.endpoints,
                    "sources": c.scope.sources,
                    "t3Gone": c.t3.as_ref().and_then(|t| self.imp.gone.get(&t.thread_id)),
                })
            })
            .collect();
        let contexts: Vec<Value> = self
            .board
            .iter()
            .flat_map(|b| b.contexts.values())
            .map(|c| {
                let (fetch_state, fetch_reason) = if c.added_by() == self.my_id() || !c.is_shared() {
                    (None, None)
                } else {
                    match self.context_fetch_state(c) {
                        FetchAvailability::Ready => (Some("ready"), None),
                        FetchAvailability::Fetching => (Some("fetching"), None),
                        FetchAvailability::Available => (Some("available"), None),
                        FetchAvailability::Unavailable(r) => (Some("unavailable"), Some(r)),
                    }
                };
                let fetch_error = self.context_fetch_errors.get(c.id()).cloned();
                match c {
                    ContextItem::Link {
                        id,
                        url,
                        title,
                        source,
                        doc_kind,
                        via,
                        fetched_at,
                        shared,
                        shared_size,
                        shared_hash,
                        added_by,
                        at,
                        scope,
                    } => json!({
                        "id": id, "kind": "link", "url": url, "title": title, "source": source.label(),
                        "docKind": doc_kind, "via": via, "fetchedAt": fetched_at,
                        "shared": shared, "sharedSize": shared_size, "sharedHash": shared_hash,
                        "fetchState": fetch_state, "fetchReason": fetch_reason, "fetchError": fetch_error,
                        "hasLocalText": store::read_context_text(&self.cfg.data_dir, id).is_some(),
                        "localTextPreview": self.local_text_previews.get(id),
                        "agentFetching": self.agent_fetching_context.contains_key(id),
                        "agentNote": self.context_agent_notes.get(id).map(|n| json!({
                            "kind": n.kind,
                            "message": n.message,
                            "connector": n.connector,
                            "agent": n.agent,
                        })),
                        "addedBy": name_of(added_by), "at": at,
                        "scope": if matches!(scope, ContextScope::Board) { "board" } else { "thread" },
                        "cardId": c.thread_card_id(),
                    }),
                    ContextItem::File { id, name, size, shared, shared_size, shared_hash, added_by, at, .. } => json!({
                        "id": id, "kind": "file", "name": name, "size": size,
                        "shared": shared, "sharedSize": shared_size, "sharedHash": shared_hash,
                        "fetchState": fetch_state, "fetchReason": fetch_reason, "fetchError": fetch_error,
                        "addedBy": name_of(added_by), "at": at,
                        "scope": "thread", "cardId": c.thread_card_id(),
                        "localPath": self.local_files.get(id),
                    }),
                }
            })
            .collect();
        let people: Vec<Value> = self
            .people()
            .iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "name": m.name,
                    "handle": m.handle,
                    "verified": m.verified.unwrap_or(false),
                    "presence": self.presence(&m.id).short(),
                    "threads": self.threads_of(&m.id).iter().map(|c| json!({ "title": c.title, "status": crate::ui::status_word(status_of(c), c.owner_id == self.my_id()) })).collect::<Vec<_>>(),
                })
            })
            .collect();
        let connected_sources: Vec<&str> = crate::context_adapter::MENU_SOURCES
            .iter()
            .filter(|s| self.is_source_connected(**s))
            .map(|s| adapter_for(*s).key())
            .collect();
        let context_form = self.context_form.as_ref().map(|f| {
            json!({
                "source": f.source,
                "fallbackReason": f.fallback_reason,
                "resolving": f.resolving,
                "willAgentFetch": self.agent_hint_for_form(f).is_some(),
            })
        });
        let context_picker = self.context_picker.as_ref().map(|p| {
            json!({
                "source": p.source,
                "loading": p.loading,
                "picking": p.picking,
                "error": p.error,
                "hits": p.hits.iter().map(|h| json!({"id": h.id, "title": h.title, "url": h.url, "docKind": h.doc_kind})).collect::<Vec<_>>(),
            })
        });
        let source_connect = self.source_connect.as_ref().map(|sc| {
            json!({
                "source": sc.source,
                "stage": match sc.stage { SourceConnectStage::Discovering => "discovering", SourceConnectStage::SigningIn => "signing-in" },
            })
        });
        let t3_mcp_servers: Vec<String> = self.t3_mcp_servers.iter().map(|s| s.name.clone()).collect();
        let mut state = json!({
            "screen": screen, "me": self.me, "board": self.board.as_ref().map(|b| b.name.clone()), "live": self.live,
            "t3": match &self.connection {
                Connection::Checking => "checking".to_string(),
                Connection::Disconnected => "needs-auth".into(),
                Connection::NeedsLink { .. } => "needs-link".into(),
                Connection::Pairing => "pairing".into(),
                Connection::AwaitingApproval => "awaiting-approval".into(),
                Connection::Connected { can_launch: true } => "connected".into(),
                Connection::Connected { can_launch: false } => "connected-read-only".into(),
                Connection::Failed { reason } => format!("failed: {reason}"),
            },
            "online": self.online.iter().filter_map(|id| name_of(id)).collect::<Vec<_>>(),
            "cards": cards, "selected": self.selected, "dialog": self.dialog.is_some(), "copied": self.copied,
            "toast": self.toast.as_ref().map(|t| t.0.clone()), "shareLink": self.share_link(), "lastOpenUrl": self.last_open_url,
            "clipboard": if std::env::var_os("COLLABCORE_NO_CLIPBOARD").is_some() { self.last_copied.clone() } else { cx.read_from_clipboard().and_then(|c| c.text()) }, "threads": self.threads.len(), "models": self.models.len(),
            "projects": self.projects.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), "zoom": self.zoom, "pan": [self.pan.x, self.pan.y],
            "canvas": [f32::from(canvas.origin.x), f32::from(canvas.origin.y), f32::from(canvas.size.width), f32::from(canvas.size.height)],
            "connectError": match &self.connection { Connection::NeedsLink { error } => error.clone(), _ => None },
            "webview": self.thread_view.as_ref().map(|v| v.state()),
            "modelKeys": self.models.iter().map(|m| format!("{}/{}", m.instance_id, m.model)).collect::<Vec<_>>(),
            "chosenProject": self.chosen_project().map(|p| p.name), "chosenModel": self.chosen_model().map(|m| format!("{}/{}", m.instance_id, m.model)),
            "view": match self.view { BoardView::ForYou => "for-you", BoardView::Map => "map", BoardView::Lanes => "lanes", BoardView::Context => "context", BoardView::Decisions => "decisions", BoardView::Screens => "screens", BoardView::Questions => "questions" },
            "contexts": contexts,
            "contextMenu": self.context_menu.is_some(),
            "lastLaunchMessage": self.last_launch_message,
            "hereNow": self.here_now(),
            "headline": crate::ui::headline(self.needs_you_count()),
            "forYou": self.for_you().iter().map(|(g, rows)| json!({
                "group": g.name(),
                "rows": rows.iter().map(|r| json!({
                    "title": r.card.title, "reason": r.reason, "ask": r.ask.as_ref().map(|a| a.id.clone()),
                    "action": r.ask.as_ref().map_or(r.act.label(), |a| self.ask_answers(a).0),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "asks": self.board.iter().flat_map(|b| b.asks.values()).map(|a| json!({
                "id": a.id, "card": self.card(&a.card_id).map(|c| c.title), "from": name_of(&a.from), "to": a.to.as_deref().and_then(name_of),
                "note": a.note, "line": self.ask_line(a),
            })).collect::<Vec<_>>(),
            "history": self.board.iter().flat_map(|b| b.history.iter()).map(|e| json!({
                "card": self.card(&e.card_id).map(|c| c.title), "by": name_of(&e.by), "line": self.history_line(e, false),
            })).collect::<Vec<_>>(),
            "today": self.today().iter().map(|e| self.history_line(e, true)).collect::<Vec<_>>(),
            "asking": self.asking,
            "people": people,
        });
        if let Some(obj) = state.as_object_mut() {
            obj.insert("contextForm".into(), json!(context_form));
            obj.insert("contextPicker".into(), json!(context_picker));
            obj.insert("sourceConnect".into(), json!(source_connect));
            obj.insert("connectedSources".into(), json!(connected_sources));
            obj.insert("t3McpServers".into(), json!(t3_mcp_servers));
            obj.insert("lastSendContextMessage".into(), json!(self.last_send_context_message));
            obj.insert("lastPullMessage".into(), json!(self.last_pull_message));
            obj.insert("lastRefused".into(), json!(self.last_refused));
            obj.insert("contextMaps".into(), self.maps_state());
            obj.insert("screens".into(), self.screens_state());
            obj.insert("questions".into(), self.questions_state());
            obj.insert("proposals".into(), json!(self.board.as_ref().map(|b| b.proposals.values().collect::<Vec<_>>())));
            obj.insert("allNotices".into(), json!(self.board.as_ref().map(|b| b.notices.values().collect::<Vec<_>>())));
            if let Value::Object(extra) = self.proposals_state() {
                obj.extend(extra);
            }
            obj.insert("boardOwner".into(), json!(self.board.as_ref().and_then(|b| b.owner_id.as_deref()).and_then(name_of)));
            obj.insert("boardProject".into(), json!(self.board.as_ref().and_then(|b| b.project.as_ref()).map(|p| p.title.clone())));
            obj.insert(
                "launchProjects".into(),
                json!(match self.board.as_ref().and_then(|b| b.project.as_ref()) {
                    Some(p) => vec![p.title.clone()],
                    None => self.projects.iter().map(|p| p.name.clone()).collect(),
                }),
            );
            obj.insert("attachThreads".into(), json!(self.attachable_threads().len()));
            // Thread counts per T3 Code project name: all of my threads, and the ones Attach offers.
            let per_project = |threads: &[MyThread]| {
                let mut out = std::collections::BTreeMap::<String, usize>::new();
                for t in threads {
                    let name = t.project_id.as_deref().and_then(|id| self.projects.iter().find(|p| p.id == id)).map(|p| p.name.clone()).unwrap_or_else(|| "(none)".into());
                    *out.entry(name).or_default() += 1;
                }
                out
            };
            obj.insert("threadProjects".into(), json!(per_project(&self.threads)));
            obj.insert("attachThreadProjects".into(), json!(per_project(&self.attachable_threads())));
            obj.insert("finishing".into(), json!(self.finishing));
            obj.insert("summaryDraft".into(), json!(self.inputs.summary.read(cx).value().to_string()));
            obj.insert("deleting".into(), json!(self.deleting));
            obj.insert("sharingMode".into(), json!(self.board.as_ref().map(|b| b.sharing_mode.as_str())));
            obj.insert("directLookup".into(), json!(self.board.as_ref().and_then(|b| b.direct_lookup.clone())));
            obj.insert("hasSharingKey".into(), json!(self.room.as_ref().is_some_and(|r| r.sharing_key.is_some())));
            obj.insert("createSharingMode".into(), json!(self.create_sharing_mode.as_str()));
            obj.insert("boardSharingPicker".into(), json!(self.board_sharing_picker.map(|m| m.as_str())));
            obj.insert("roomError".into(), json!(self.room_error));
            obj.insert("memberRefused".into(), json!(self.member_refused));
            obj.insert("updateRequired".into(), json!(self.update_required));
            obj.insert("boardExpired".into(), json!(self.board_expired));
            obj.insert("boardExpiry".into(), json!(self.board_expiry));
            obj.insert("roomUrl".into(), json!(self.active_room_url()));
            obj.insert("customRoomUrl".into(), json!(self.settings.custom_room_url));
            obj.insert("serviceConfig".into(), json!(self.service_config));
            obj.insert("signedIn".into(), json!(self.current_session().is_some()));
            obj.insert("account".into(), json!(self.current_session().map(|s| &s.account)));
            obj.insert("accountUsage".into(), json!(self.account_usage));
            obj.insert(
                "roomSignIn".into(),
                json!(self.room_sign_in.as_ref().map(|rs| match rs.stage {
                    SourceConnectStage::Discovering => "discovering",
                    SourceConnectStage::SigningIn => "signing-in",
                })),
            );
            obj.insert("roomSettingsOpen".into(), json!(self.room_settings_open));
            obj.insert("roomSettingsError".into(), json!(self.room_settings_error));
            obj.insert(
                "limitNotice".into(),
                json!(self.limit_notice.as_ref().map(|n| json!({
                    "code": n.code,
                    "message": n.message,
                    "used": n.used,
                    "limit": n.limit,
                }))),
            );
            obj.insert("pendingOps".into(), json!(self.pending_ops.len()));
            obj.insert(
                "savedRooms".into(),
                json!(self.saved_rooms.iter().map(|r| json!({ "id": r.id, "name": r.name, "service": r.service })).collect::<Vec<_>>()),
            );
            obj.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
            obj.insert("paste".into(), self.paste_state());
            obj.insert("skill".into(), self.skill_state());
            obj.insert(
                "sourceGroups".into(),
                self.source_groups().iter().map(|(g, rows)| json!({ "group": g, "ids": rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>() })).collect(),
            );
            obj.insert("import".into(), self.import_state(cx));
            obj.insert(
                "lastDirectTransfer".into(),
                json!(self.transport.as_ref().and_then(|t| t.last_direct_transfer())),
            );
            if let Some(card_id) = self.selected.as_deref() {
                if let (Some(board), Some(card)) = (&self.board, self.card(card_id)) {
                    obj.insert(
                        "selectedLaunchPreview".into(),
                        json!(launch_message(board, &card, &self.cfg.data_dir, &self.local_files, &self.t3_mcp_servers)),
                    );
                }
            }
        }
        state
    }
}

fn read_owned_item_bytes(item: &ContextItem, data_dir: &Path, local_files: &LocalFiles) -> Option<Vec<u8>> {
    match item {
        ContextItem::Link { id, via, .. } => {
            if !ContextVia::has_text(*via) {
                return None;
            }
            store::read_context_text(data_dir, id)
                .filter(|t| !t.trim().is_empty())
                .map(String::into_bytes)
        }
        ContextItem::File { id, .. } => local_files.get(id).and_then(|p| std::fs::read(p).ok()),
    }
}

struct PollResult {
    status: T3Status,
    threads: Option<Vec<MyThread>>,
    catalog: Option<(Vec<Project>, Vec<Model>)>,
    mcp_servers: Option<Vec<T3McpServer>>,
    patches: Vec<(String, ThreadFacts)>,
}

/// Formats one context item for an agent prompt: prefers telling the agent to use its own
/// T3 MCP server when available, otherwise embeds locally cached fetched text (capped),
/// or falls back to the URL / local file path.
pub fn format_context_entry(
    item: &ContextItem,
    data_dir: &Path,
    local_files: &LocalFiles,
    t3_mcp_servers: &[T3McpServer],
) -> String {
    match item {
        ContextItem::Link { id, title, url, source, doc_kind, via, fetched_at, .. } => {
            if ContextVia::has_text(*via) {
                if let Some(text) = store::read_context_text(data_dir, id).filter(|t| !t.trim().is_empty()) {
                    let kind_label = doc_kind.as_deref().unwrap_or("item");
                    let fetched = fetched_at
                        .as_deref()
                        .map(|ts| format!(", fetched {ts}"))
                        .unwrap_or_default();
                    let body = cap_text(&text, MAX_AGENT_TEXT_CHARS);
                    return format!("- {title} ({} {kind_label}{fetched}): {url}\n{body}", source.label());
                }
            }
            let adapter = adapter_for(*source);
            if let Some(srv) = t3_mcp_servers.iter().find(|s| adapter.matches_t3_server(&s.name, s.url.as_deref())) {
                return format!(
                    "- {title} ({}) — you have the {} MCP server (\"{}\"), read {url} with it",
                    source.label(),
                    source.label(),
                    srv.name
                );
            }
            format!("- {title} ({}): {url}", source.label())
        }
        ContextItem::File { id, name, .. } => {
            if let Some(path) = local_files.get(id) {
                format!("- {name} (local file: {path})")
            } else {
                format!("- {name} (local file unavailable)")
            }
        }
    }
}

/// The first message of a launched thread: its goal, what it is part of, and applicable context.
pub fn launch_message(
    board: &Board,
    card: &ThreadCard,
    data_dir: &Path,
    local_files: &LocalFiles,
    t3_mcp_servers: &[T3McpServer],
) -> String {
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
    if let Some(spec) = root_spec(board, card).filter(|s| !s.text.trim().is_empty()) {
        lines.push(format!("Shared spec v{} (every branch follows it):\n{}", spec.version, spec.text.trim()));
    }
    let contexts = board.contexts_for_thread(&card.id);
    if !contexts.is_empty() {
        lines.push("Context:".to_string());
        for item in contexts {
            lines.push(format_context_entry(item, data_dir, local_files, t3_mcp_servers));
        }
    }
    lines.extend(crate::maps::launch_lines(board, &card.id));
    lines.extend(crate::screens::launch_lines(board, &card.id));
    lines.join("\n")
}

/// The shared spec of the card's top ancestor (the card itself when it has no parent).
pub fn root_spec(board: &Board, card: &ThreadCard) -> Option<Spec> {
    let mut root = card.clone();
    let mut seen = vec![card.id.clone()];
    while let Some(p) = root.parent_id.as_ref().and_then(|id| board.cards.get(id)).and_then(ThreadCard::from_json) {
        if seen.contains(&p.id) {
            break;
        }
        seen.push(p.id.clone());
        root = p;
    }
    root.spec
}

pub fn notice_label(kind: NoticeKind) -> &'static str {
    match kind {
        NoticeKind::HeadsUp => "Heads-up",
        NoticeKind::MustReview => "Must review",
        NoticeKind::Report => "Report",
        NoticeKind::Bounce => "Bounced",
        NoticeKind::Reversed => "Reversed",
    }
}

/// The pairing code from a link T3 Code made (`…/pair#token=CODE`), or the code on its own.
fn pairing_code(text: &str) -> Option<String> {
    let code = match text.split_once("token=") {
        Some((_, rest)) => rest.split(['&', '#']).next().unwrap_or_default(),
        None => text,
    };
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| code.to_string())
}

impl Drop for CollabCore {
    fn drop(&mut self) {
        self.watch_stop.store(true, Ordering::Relaxed);
    }
}

/// Waits up to 5 s for a JavaScript result from the web view.
async fn answer(pending: Pending, cx: &mut AsyncApp) -> Option<String> {
    for _ in 0..1000 {
        if let Some(text) = pending.lock().unwrap().take() {
            return Some(text);
        }
        cx.background_executor().timer(Duration::from_millis(5)).await;
    }
    None
}
