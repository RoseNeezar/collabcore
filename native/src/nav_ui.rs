//! The frame around the tree: the title bar, the board menu, the box, the drawer on the right, and a thread at full
//! size.
use crate::app::*;
use crate::board::*;
use crate::engine::WebSignIn;
use crate::context_flow::{self, ContextFrom, Freshness};
use crate::context_adapter::cap_title;
use crate::ledger::{self, is_open};
use crate::paste::group_of;
use crate::store;
use crate::tree::{What, frame_endpoints, screen_node, thread_node};
use crate::ui::*;
use gpui_kit::TestSupportExt;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;

actions!(collabcore, [GoBack]);

/// Room for the window's close, minimize and zoom buttons.
const LIGHTS_W: f32 = 64.;
const DRAWER_W: f32 = 380.;
/// How much of a source's text its panel shows; the page itself has the rest.
const TEXT_SHOWN: usize = 6000;

#[derive(Clone, Debug, PartialEq)]
pub enum Drawer {
    Inbox,
    /// The selected thread: a teammate's, or the details of mine.
    Card,
    /// What the selected thread knows.
    Context,
    Source(String),
    Map(String),
}

#[derive(Default)]
pub struct NavUi {
    pub board_menu: bool,
    pub drawer: Option<Drawer>,
    pub card_menu: bool,
    /// The list of T3 threads to attach is open in the thread's panel.
    pub attaching: bool,
    pub details: bool,
    pub scope_open: bool,
    /// The Inbox shows every question, also the answered ones.
    pub all_questions: bool,
    /// The question that is open in the Inbox list.
    pub question: Option<String>,
    /// The context item that is open in the thread's list.
    pub item: Option<String>,
    /// Who builds the next thread typed in the box: me when None.
    pub builder: Option<String>,
    pub picking_builder: bool,
    /// The thread to start as soon as the engine is ready.
    pub starting: Option<String>,
    hint: &'static str,
}

/// One line of the Inbox.
pub enum InboxItem {
    Ask(Ask),
    /// Somebody made this thread for me and nobody started it.
    Assigned(ThreadCard),
    /// My agent waits for my answer.
    Waiting(ThreadCard),
    /// Every PR of my thread is merged.
    Merged(ThreadCard),
    Question(LedgerItem),
    Proposal(Proposal),
    Notice(ThreadCard, Notice),
    Spec(ThreadCard, Spec),
    /// Another thread changes the same files: its title and the files.
    SameFiles(ThreadCard, String, Vec<String>),
}

#[cfg(feature = "automation")]
impl InboxItem {
    fn kind(&self) -> &'static str {
        match self {
            InboxItem::Ask(_) => "ask",
            InboxItem::Assigned(_) => "assigned",
            InboxItem::Waiting(_) => "waiting",
            InboxItem::Merged(_) => "merged",
            InboxItem::Question(_) => "question",
            InboxItem::Proposal(_) => "proposal",
            InboxItem::Notice(..) => "notice",
            InboxItem::Spec(..) => "spec",
            InboxItem::SameFiles(..) => "same-files",
        }
    }
}

/// What a person can do with a thread, in the order of the menu.
#[derive(Clone, Copy, PartialEq)]
enum CardAct {
    Open,
    Details,
    Child,
    Rename,
    Assign,
    Review,
    Attach,
    Done,
    Reopen,
    Drop,
    Delete,
}

impl CardAct {
    fn id(self) -> &'static str {
        match self {
            CardAct::Open => "open",
            CardAct::Details => "details",
            CardAct::Child => "new-child",
            CardAct::Rename => "edit-card",
            CardAct::Assign => "assign-change",
            CardAct::Review => "ask-review",
            CardAct::Attach => "tab-attach",
            CardAct::Done => "mark-done",
            CardAct::Reopen => "reopen",
            CardAct::Drop => "drop",
            CardAct::Delete => "delete-card",
        }
    }
}

/// The title of a thread from what was typed, and its goal when the text says more than the title can.
fn title_and_goal(text: &str) -> (String, String) {
    let line = text.trim().lines().next().unwrap_or("").trim_end();
    let first = line.split_once(". ").map_or(line, |(a, _)| a);
    let title = if line.chars().count() <= 60 {
        line.to_string()
    } else if first.chars().count() <= 60 {
        first.to_string()
    } else {
        let cut: String = first.chars().take(60).collect();
        format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a).trim_end_matches([',', '.', ':', ';']))
    };
    let goal = if title == line { text.trim()[line.len()..].trim() } else { text.trim() }.to_string();
    (title, goal)
}

impl CollabCore {
    // ---------- what the drawer shows ----------

    pub fn drawer_width(&self, window: &Window) -> f32 {
        if self.nav.drawer.is_some() { DRAWER_W.min(f32::from(window.viewport_size().width) * 0.45) } else { 0. }
    }

    pub fn open_drawer(&mut self, drawer: Drawer, cx: &mut Context<Self>) {
        self.tree.picked = match &drawer {
            Drawer::Source(id) => Some(format!("node-source-{id}")),
            Drawer::Map(id) => Some(format!("node-map-{id}")),
            _ => None,
        };
        if self.tree.picked.is_some() {
            self.select(None, cx);
        }
        self.tree.reveal = self.picked_node().filter(|_| drawer != Drawer::Inbox);
        self.nav.board_menu = false;
        self.nav.all_questions = false;
        self.nav.drawer = Some(drawer);
        cx.notify();
    }

    /// Closes the drawer and lets go of the thread it showed.
    pub fn close_drawer(&mut self, cx: &mut Context<Self>) {
        self.nav.drawer = None;
        self.nav.card_menu = false;
        if self.open_thread.is_none() {
            self.select(None, cx);
        }
        cx.notify();
    }

    fn toggle_drawer(&mut self, drawer: Drawer, cx: &mut Context<Self>) {
        self.nav.drawer = if self.nav.drawer.as_ref() == Some(&drawer) { None } else { Some(drawer) };
        self.nav.card_menu = false;
        self.nav.all_questions = false;
        cx.notify();
    }

    /// My thread opens at full size and starts when nobody started it. A teammate's opens in the drawer.
    pub fn open_card(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&id) else { return };
        self.select(Some(id.clone()), cx);
        self.tree.picked = None;
        if !self.drives(&card) || (card.closed.is_some() && card.t3.is_none()) {
            return self.open_drawer(Drawer::Card, cx);
        }
        self.view = BoardView::Map;
        self.nav.drawer = None;
        self.open_thread = Some(id.clone());
        if card.t3.is_none() {
            self.nav.starting = Some(id);
            self.start_waiting(cx);
        }
        cx.notify();
    }

    /// Starts the thread that waits for the engine, once the engine can take it.
    pub fn start_waiting(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.can_send_to_agent() || self.models.is_empty() {
            return;
        }
        if let Some(id) = self.nav.starting.take() {
            self.launch_card(id, cx);
        }
    }

    pub fn open_frame(&mut self, map: String, frame: String, cx: &mut Context<Self>) {
        self.tree.picked = Some(screen_node(&map, &frame));
        self.select(None, cx);
        self.nav.drawer = None;
        self.open_thread = None;
        self.pick_frame(map, frame, cx);
        self.view = BoardView::Screens;
        cx.notify();
    }

    /// Esc, Cmd+[ and "Map": closes what is on top, then goes back to the tree.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.tree.menu.take().is_some() || std::mem::take(&mut self.nav.board_menu) || std::mem::take(&mut self.nav.picking_builder) {
        } else if self.open_thread.is_some() || self.view != BoardView::Map {
            self.tree.reveal = self.picked_node();
            self.open_thread = None;
            self.nav.starting = None;
            self.nav.drawer = None;
            self.screens.region = None;
            self.view = BoardView::Map;
        } else {
            self.close_drawer(cx);
        }
        cx.notify();
    }

    // ---------- new threads ----------

    /// Puts a thread on the board. None when the board did not take it.
    pub fn new_thread(&mut self, title: String, goal: String, parent: Option<String>, builder: Option<String>, scope: CardScope, cx: &mut Context<Self>) -> Option<String> {
        if title.is_empty() || !self.validate_title_goal(&title, &goal, cx) {
            return None;
        }
        let card = ThreadCard {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "thread".into(),
            x: 0.,
            y: 0.,
            updated_at: crate::t3::now_iso(),
            owner_id: self.my_id().into(),
            // A teammate can delete the parent just before.
            parent_id: parent.filter(|p| self.card(p).is_some()),
            title,
            goal,
            t3: None,
            facts: None,
            closed: None,
            assignee_id: builder.filter(|b| b != self.my_id()),
            spec: None,
            scope,
        };
        let id = card.id.clone();
        self.send_now(Op::CardAdd { card: card.to_json() }, cx).then_some(id)
    }

    /// On a board with no thread yet, the first link is the project: its title names the main thread.
    pub(crate) fn main_from(&mut self, title: &str, cx: &mut Context<Self>) {
        if self.board.as_ref().is_some_and(|b| !b.cards.values().any(|c| ThreadCard::from_json(c).is_some())) {
            self.new_thread(cap_title(title), String::new(), None, None, CardScope::default(), cx);
        }
    }

    /// Start on a screen: a thread of the main thread with this screen and its APIs, opened at once.
    pub fn start_frame(&mut self, map: &str, frame: &str, cx: &mut Context<Self>) {
        if let Some(id) = self.frame_thread(map, frame, None, None, cx) {
            self.open_card(id, cx);
        }
    }

    fn frame_thread(&mut self, map: &str, frame: &str, text: Option<(String, String)>, builder: Option<String>, cx: &mut Context<Self>) -> Option<String> {
        let title = self.screen_frames().into_iter().find(|f| f.map_id == map && f.id == frame)?.title;
        let endpoints = frame_endpoints(self.board.as_ref()?, map, frame);
        let (name, goal) = text.unwrap_or_else(|| (title.clone(), format!("Build the \"{title}\" screen.")));
        let scope = CardScope { sources: vec![format!("{map}/{frame}")], endpoints, ..Default::default() };
        let id = self.new_thread(name, goal, self.tree.shown.main.clone(), builder, scope, cx)?;
        self.link_frame(map, frame, &id, cx);
        Some(id)
    }

    /// The box: a link becomes context, words become a thread.
    pub fn submit_box(&mut self, cx: &mut Context<Self>) {
        let text = self.inputs.paste_url.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let one_word = !text.contains(char::is_whitespace);
        if one_word && (text.starts_with("https://") || text.starts_with("http://")) {
            return self.paste_link(text, self.selected.clone(), cx);
        }
        let (title, goal) = title_and_goal(&text);
        let builder = self.nav.builder.clone();
        let picked = self.tree.picked.as_ref().and_then(|p| self.tree.shown.node(p)).map(|n| n.what.clone());
        let main = self.tree.shown.main.clone();
        let made = match (self.selected.clone(), picked) {
            (None, Some(What::Screen { map, frame, .. } | What::Api { map, frame, .. })) if main.is_some() => self.frame_thread(&map, &frame, Some((title, goal)), builder.clone(), cx),
            (selected, _) => self.new_thread(title, goal, selected.or(main.clone()), builder.clone(), CardScope::default(), cx),
        };
        let Some(id) = made else { return };
        self.paste.clear_input = true;
        self.nav.builder = None;
        self.nav.picking_builder = false;
        match builder {
            Some(b) if b != self.my_id() => {
                self.tree.reveal = Some(thread_node(&id));
                self.toast(format!("{} finds it in the Inbox", self.name_of(&b)), cx);
            }
            // The main thread is the project: the person stays on the tree to add links and screens to it.
            _ if main.is_none() => self.tree.reveal = Some(thread_node(&id)),
            _ => self.open_card(id, cx),
        }
        cx.notify();
    }

    fn box_blank(&self, cx: &App) -> bool {
        self.inputs.paste_url.read(cx).value().trim().is_empty()
    }

    pub fn focus_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs.paste_url.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Dropped files: an email thread goes to the questions, a picture on no thread becomes a screen, and any other file
    /// goes to a thread.
    pub fn drop_files(&mut self, paths: &[std::path::PathBuf], node: Option<&str>, cx: &mut Context<Self>) {
        let on = node.and_then(|n| self.tree.shown.node(n)).and_then(|n| if let What::Thread { id, .. } = &n.what { Some(id.clone()) } else { None });
        for p in paths {
            let kind = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let done = match kind.as_str() {
                "eml" => self.add_email_file(p.clone(), cx).map(|_| ()),
                "png" | "jpg" | "jpeg" if on.is_none() && self.selected.is_none() => self.add_screen_image(p.clone(), None, cx).map(|_| ()),
                _ => match on.clone().or(self.selected.clone()).or(self.tree.shown.main.clone()) {
                    Some(card) => self.add_context_file_from_path(&card, p, cx).map(|_| ()),
                    None => Err("Say what you are building first, then drop the file.".into()),
                },
            };
            if let Err(e) = done {
                self.toast(e, cx);
            }
        }
    }

    /// Who the next thread is for, and what it goes under.
    fn box_parent(&self) -> Option<String> {
        if let Some(card) = self.selected.as_ref().and_then(|id| self.card(id)) {
            return Some(card.title);
        }
        match self.tree.picked.as_ref().and_then(|p| self.tree.shown.node(p)).map(|n| &n.what) {
            Some(What::Screen { map, frame, .. } | What::Api { map, frame, .. }) => self.screen_frames().into_iter().find(|f| &f.map_id == map && &f.id == frame).map(|f| f.title),
            _ => self.tree.shown.main.as_ref().and_then(|m| self.card(m)).map(|c| c.title),
        }
    }

    /// The box at the bottom of the tree; in the middle of an empty board.
    pub(crate) fn render_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.board.as_ref().is_some_and(|b| b.cards.is_empty() && b.contexts.is_empty() && b.maps.is_empty());
        let main = self.tree.shown.main.is_some();
        self.sync_box_input(if main { "Paste a link, drop a file, or type a new thread" } else { "Type what you are building, or paste a link" }, window, cx);
        let blank = self.box_blank(cx);
        let people = self.people();
        let builder = self.nav.builder.clone().unwrap_or(self.my_id().to_string());
        let drawer = self.drawer_width(window);
        // Without the drawer there is room for "Fit" and "Tidy up" on the left.
        let width = (f32::from(window.viewport_size().width) - drawer - if drawer > 0. { 48. } else { 260. }).min(640.);
        let picker = self.nav.picking_builder.then(|| {
            popover("builders", 220.).children(people.iter().map(|m| {
                let id = m.id.clone();
                let name = if m.id == self.my_id() { format!("{} (you)", m.name) } else { m.name.clone() };
                menu_row(format!("builder-{}", m.id), 6.)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(avatar(Some(m), 18.))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(m.id == builder, |d| d.child(Icon::new(IconName::Check).size(px(13.))))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.nav.builder = Some(id.clone());
                        s.nav.picking_builder = false;
                        cx.notify()
                    }))
                    .test_support()
            }))
        });
        let row = div()
            .id("tools")
            .occlude()
            .w(px(width))
            .py(px(8.))
            .flex()
            .items_end()
            .gap(px(8.))
            .pl(px(6.))
            .pr(px(8.))
            .rounded(px(12.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(0x3a4152))
            .shadow_lg()
            .child(div().flex_1().min_w_0().child(div().id("paste-url").child(Textarea::new(&self.inputs.paste_url).appearance(false)).test_support()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .children(self.box_parent().map(|t| div().id("box-parent").max_w(px(width * 0.27)).truncate().text_size(px(12.)).text_color(c(MUTED)).child(format!("under {t}")).test_support()))
                    .when(people.len() > 1 && main, |d| {
                        d.child(
                            div().id("box-builder").cursor_pointer().rounded_full().hover(|s| s.opacity(0.8)).child(avatar(self.member(&builder), 24.)).on_click(cx.listener(|s, _, _, cx| {
                                s.nav.picking_builder = !s.nav.picking_builder;
                                cx.notify()
                            })).test_support(),
                        )
                    })
                    .child(
                        div()
                            .id("paste-add")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(px(8.))
                            .bg(c(if blank { RAISED } else { TEXT }))
                            .child(Icon::new(IconName::ArrowUp).size(px(15.)).text_color(c(if blank { MUTED } else { GROUND })))
                            .when(!blank, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                            .on_click(cx.listener(|s, _, _, cx| s.submit_box(cx)))
                            .test_support(),
                    ),
            );
        let status = self.render_paste_status(cx);
        if empty {
            return div()
                .absolute()
                .inset_0()
                .pb(px(60.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(18.))
                .child(div().id("empty-board").text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child("What are you building?").test_support())
                .child(row)
                .children(status)
                .into_any_element();
        }
        let behind = picker.is_some().then(|| {
            div().absolute().inset_0().occlude().on_any_mouse_down(cx.listener(|s, _, _, cx| {
                s.nav.picking_builder = false;
                cx.notify()
            }))
        });
        let picker = picker.map(|p| div().absolute().right_0().bottom(px(54.)).child(p));
        let column = div().flex().flex_col().items_center().gap(px(8.)).children(self.render_new_maps()).children(status).child(div().relative().child(row).children(picker));
        // The tree fades out behind the box.
        let fade = linear_gradient(180., linear_color_stop(c(GROUND).opacity(0.), 0.), linear_color_stop(c(GROUND), 0.6));
        div()
            .absolute()
            .inset_0()
            .right(px(drawer))
            .child(div().absolute().bottom_0().left_0().right_0().h(px(110.)).bg(fade))
            .children(self.render_tree_links(cx).filter(|_| drawer == 0.).map(|d| d.absolute().left(px(18.)).bottom(px(29.))))
            .children(behind)
            .child(div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(column))
            .into_any_element()
    }

    /// The same input serves the box and the Context list of an open thread.
    fn sync_box_input(&mut self, hint: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let clear = std::mem::take(&mut self.paste.clear_input);
        if clear || self.nav.hint != hint {
            self.nav.hint = hint;
            self.inputs.paste_url.update(cx, |s, cx| {
                s.set_placeholder(hint, window, cx);
                if clear {
                    s.set_value("", window, cx);
                }
            });
        }
    }

    // ---------- title bar ----------

    /// The window's title bar: AppKit draws its buttons over the left end, and a press anywhere else moves the window.
    fn title_bar(&self, left: Div, right: Div, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("header")
            .flex_none()
            .h(px(HEADER_H))
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(14. + LIGHTS_W))
            .pr(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, window, _| {
                if e.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    s.header_drag = true;
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, _| s.header_drag = false))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, window, _| {
                if std::mem::take(&mut s.header_drag) && e.pressed_button == Some(MouseButton::Left) {
                    window.start_window_move();
                }
            }))
            .child(left.flex_1().min_w_0().flex().items_center().gap(px(10.)))
            .child(right.flex_none().flex().items_center().gap(px(8.)).children(self.render_update_control(cx)))
            .into_any_element()
    }

    pub(crate) fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.as_ref() else {
            let name = div().pl(px(8.)).text_color(c(MUTED)).child(div().font_weight(FontWeight::MEDIUM).child("CollabCore")).child(crate::update::version_label());
            return self.title_bar(name, div(), cx);
        };
        if let Some(card) = self.open_thread.as_ref().and_then(|id| self.card(id)) {
            return self.render_thread_bar(&card, cx);
        }
        if self.view == BoardView::Screens {
            return self.render_screen_bar(cx);
        }
        let left = div()
            .child(
                bar_button("board-name", cx.listener(|s, _, _, cx| {
                    s.nav.board_menu = !s.nav.board_menu;
                    cx.notify()
                }))
                .min_w_0()
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(board.name.clone()))
                .child(Icon::new(IconName::ChevronDown).size(px(13.)).text_color(c(MUTED)))
                .test_support(),
            )
            .when(!self.live, |d| {
                let n = self.pending_ops.len();
                let line = if n == 0 { "Offline. Changes are sent when you are back.".to_string() } else { format!("Offline. {n} change{} waiting.", if n == 1 { "" } else { "s" }) };
                d.child(div().id("offline-banner").flex().items_center().gap(px(7.)).text_size(px(12.)).text_color(c(WARN)).child(glyph(Shape::Ring, 8., c(WARN))).child(line).test_support())
            });
        let people = self.people();
        let more = people.len().saturating_sub(7);
        let count = self.inbox_items().len();
        let faces = people.iter().take(7).map(|m| {
            let (id, on) = (m.id.clone(), self.tree.person.as_ref() == Some(&m.id));
            let away = self.presence(&m.id) == Presence::Away;
            div()
                .id(ElementId::Name(format!("person-{}", m.id).into()))
                .rounded_full()
                .cursor_pointer()
                .when(on, |d| d.shadow(ring(c(TEXT))))
                .hover(|s| s.opacity(0.85))
                // An open ring is somebody who is away.
                .child(avatar(Some(m), 22.).when(away, |d| d.bg(c(GROUND)).border_1().border_color(member_color(Some(m)).opacity(0.6)).text_color(member_color(Some(m)))))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.tree.person = if s.tree.person.as_ref() == Some(&id) { None } else { Some(id.clone()) };
                    cx.notify()
                }))
                .test_support()
        });
        let inbox_on = self.nav.drawer == Some(Drawer::Inbox);
        let right = div()
            .child(div().id("people").flex().items_center().gap(px(5.)).mr(px(4.)).children(faces).when(more > 0, |d| d.child(div().text_size(px(12.)).text_color(c(MUTED)).child(format!("+{more}")))).test_support())
            .child(
                bar_button("view-inbox", cx.listener(|s, _, _, cx| {
                    if s.nav.drawer == Some(Drawer::Inbox) { s.close_drawer(cx) } else { s.open_drawer(Drawer::Inbox, cx) }
                }))
                .when(inbox_on, |d| d.bg(c(RAISED)))
                .child("Inbox")
                .when(count > 0, |d| d.child(div().id("inbox-count").px(px(6.)).rounded(px(8.)).bg(c(TEXT)).text_color(c(GROUND)).text_size(px(11.)).font_weight(FontWeight::BOLD).child(count.to_string()).test_support()))
                .test_support(),
            )
            .child(button("share-link", if self.copied { "Link copied" } else { "Invite" }, Kind::Secondary, false, cx.listener(|s, _, _, cx| s.copy_link(cx))));
        self.title_bar(left, right, cx)
    }

    /// "Map", then where this is: the same start for a thread and a screen at full size.
    fn back_bar(&self, trail: Vec<String>, cx: &mut Context<Self>) -> Div {
        let last = trail.len().saturating_sub(1);
        div()
            .child(bar_button("view-map", cx.listener(|s, _, _, cx| s.go_back(cx))).pl(px(5.)).child(Icon::new(IconName::ChevronLeft).size(px(14.))).child("Map").test_support())
            .child(div().id("trail").min_w_0().flex().items_center().gap(px(7.)).overflow_hidden().children(trail.into_iter().enumerate().map(|(i, t)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .when(i == last, |d| d.flex_shrink_0().max_w(px(360.)).font_weight(FontWeight::SEMIBOLD))
                    .when(i != last, |d| d.min_w(px(0.)).max_w(px(200.)).text_color(c(MUTED)))
                    .child(div().min_w_0().truncate().child(t))
                    .when(i != last, |d| d.child(div().flex_none().child("›")))
            })).test_support())
    }

    fn render_thread_bar(&self, card: &ThreadCard, cx: &mut Context<Self>) -> AnyElement {
        let mut trail: Vec<String> = self.board.as_ref().map(|b| context_flow::ancestors(b, &card.id)).unwrap_or_default().into_iter().rev().map(|a| a.title).collect();
        trail.push(card.title.clone());
        let status = status_of(card);
        let context = self.board.as_ref().map_or(0, |b| context_flow::for_card(b, &card.id).len());
        let left = self.back_bar(trail, cx).child(status_line(status, self.drives(card), 12., 8.).flex_none());
        let pr = live_prs(card).into_iter().next().zip(pr_chip(card));
        let right = div()
            .when_some(pr, |d, (p, word)| d.child(chip(word, 1.).id("thread-pr").cursor_pointer().hover(|s| s.text_color(c(TEXT))).on_click(cx.listener(move |s, _, _, cx| s.open_https(&p.url, cx))).test_support()))
            .child(
                bar_button("thread-context", cx.listener(|s, _, _, cx| s.toggle_drawer(Drawer::Context, cx)))
                    .when(self.nav.drawer == Some(Drawer::Context), |d| d.bg(c(RAISED)))
                    .child(if context == 0 { "Context".to_string() } else { format!("Context {context}") })
                    .test_support(),
            )
            .child(
                bar_button("card-more", cx.listener(|s, _, _, cx| s.toggle_drawer(Drawer::Card, cx)))
                    .when(self.nav.drawer == Some(Drawer::Card), |d| d.bg(c(RAISED)))
                    .child(Icon::new(IconName::Ellipsis).size(px(15.)))
                    .test_support(),
            );
        self.title_bar(left, right, cx)
    }

    fn render_screen_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let frame = self.current_frame();
        let trail = frame.iter().flat_map(|f| [f.map_title.clone(), f.title.clone()]).collect();
        let url = frame.map(|f| f.url).filter(|u| !u.is_empty());
        let zoom = |id: &'static str, icon: IconName, by: f32, cx: &mut Context<Self>| bar_button(id, cx.listener(move |s, _, _, cx| s.screen_zoom(by, cx))).child(Icon::new(icon).size(px(14.))).test_support();
        let right = div()
            .child(zoom("screen-zoom-out", IconName::Minus, 1. / 1.25, cx))
            .child(bar_button("screen-fit", cx.listener(|s, _, _, cx| s.screen_fit(cx))).child("Fit").test_support())
            .child(zoom("screen-zoom-in", IconName::Plus, 1.25, cx))
            .when_some(url, |d, url| d.child(button("screen-open", "Open in Figma", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.open_external(&url, cx)))));
        self.title_bar(self.back_bar(trail, cx), right, cx)
    }

    /// Boards, people and the few settings of a board.
    pub(crate) fn render_board_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let current = self.room.as_ref().map(|r| r.id.clone());
        let others = self.saved_rooms.iter().filter(|r| Some(&r.id) != current.as_ref()).take(6).map(|r| {
            let id = r.id.clone();
            let name = if r.name.trim().is_empty() { "Untitled board".to_string() } else { r.name.clone() };
            menu_item(format!("saved-board-{}", r.id), name, false, cx.listener(move |s, _, _, cx| {
                s.nav.board_menu = false;
                s.open_saved_room(id.clone(), cx)
            }))
        });
        let people = self.people().into_iter().map(|m| {
            let owner = self.board.as_ref().and_then(|b| b.owner_id.as_deref()) == Some(m.id.as_str());
            let id = m.id.clone();
            let row = SharedString::from(format!("person-row-{id}"));
            div()
                .group(row.clone())
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(10.))
                .child(avatar(Some(&m), 18.))
                .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
                .when(self.is_board_owner() && !owner, |d| {
                    let reset = link(format!("reset-identity-{id}"), "Reset identity", cx.listener(move |s, _, _, cx| s.reset_member_identity(id.clone(), cx)));
                    d.child(div().opacity(0.).group_hover(row, |s| s.opacity(1.)).child(reset))
                })
                .when(owner, |d| d.child(div().id(ElementId::Name(format!("board-owner-{}", m.id).into())).text_size(px(11.5)).text_color(c(MUTED)).child("owner").test_support()))
                .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(self.presence(&m.id).short()))
        });
        let line = || div().h(px(1.)).my(px(6.)).bg(c(LINE));
        let behind = div().absolute().inset_0().occlude().on_any_mouse_down(cx.listener(|s, _, _, cx| {
            s.nav.board_menu = false;
            cx.notify()
        }));
        div().absolute().inset_0().child(behind).child(
            div().absolute().top(px(HEADER_H - 2.)).left(px(12. + LIGHTS_W)).child(
                popover("board-menu", 300.)
                    .max_h(window.viewport_size().height - px(HEADER_H + 20.))
                    .overflow_y_scroll()
                    .children(others)
                    .child(menu_item("switch-boards", "New board or join one", false, cx.listener(|s, _, _, cx| {
                        s.nav.board_menu = false;
                        s.leave_current_room(cx)
                    })))
                    .child(line())
                    .child(h_label(self.here_now()).px(px(10.)).pb(px(2.)))
                    .children(people)
                    .child(line())
                    .child(div().flex().flex_col().gap(px(6.)).px(px(10.)).py(px(2.)).child(self.code_folder_line(cx)).child(self.model_line(cx)).children(self.render_skill_line(cx)).children(self.render_import_sync(cx)))
                    .child(line())
                    // Boards from before sharing was the default.
                    .when(self.live && self.board.as_ref().is_some_and(|b| b.sharing_mode == SharingMode::None), |d| {
                        d.child(menu_item("sharing-on", "Turn on sharing", false, cx.listener(|s, _, _, cx| {
                            s.nav.board_menu = false;
                            if s.send(Op::BoardSharing { mode: SharingMode::Direct, direct_lookup: None }, cx) {
                                s.toast("Teammates now get what you add. For older links and files, open them and click Share with the team.", cx);
                            }
                        })))
                    })
                    .child(menu_item("room-settings-btn", "Room settings", false, cx.listener(|s, _, window, cx| {
                        s.nav.board_menu = false;
                        s.open_room_settings(window, cx)
                    })))
                    // Anyone but the owner may leave; their open questions go to the owner.
                    .when(self.live && !self.is_board_owner(), |d| {
                        d.child(menu_item("leave-board", "Leave this board", false, cx.listener(|s, _, _, cx| {
                            s.nav.board_menu = false;
                            s.leave_board(cx)
                        })))
                    })
                    .child(div().px(px(10.)).pt(px(4.)).pb(px(6.)).flex().text_size(px(11.5)).text_color(c(MUTED)).child("CollabCore").child(crate::update::version_label()))
                    .test_support(),
            ),
        )
            .into_any_element()
    }

    /// Where the board's code is on this machine.
    fn code_folder_line(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.run.cli.is_none() {
            return self.render_board_project(cx).into_any_element();
        }
        let name = self.chosen_project().map_or("asked at the first start".to_string(), |p| p.name);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().flex().gap(px(4.)).child("Code folder:").child(div().id("project-folder").truncate().child(name).test_support()))
            .child(link("choose-folder", "Change", cx.listener(|s, _, _, cx| s.choose_project_folder(cx))))
            .into_any_element()
    }

    // ---------- the drawer ----------

    /// The drawer's title row and its scrolling body.
    fn drawer_frame(&self, head: Div, body: Div, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(PANEL))
            .border_l_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(48.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .child(head.flex_1().min_w_0().flex().items_center().gap(px(8.)))
                    .child(icon_button("panel-close", IconName::Close, cx.listener(|s, _, _, cx| s.close_drawer(cx)))),
            )
            .child(div().id("panel-body").flex_1().min_h_0().overflow_y_scroll().child(body.flex().flex_col().gap(px(14.)).px(px(16.)).pb(px(20.))).test_support())
    }

    pub(crate) fn render_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let drawer = self.nav.drawer.clone()?;
        let width = self.drawer_width(window);
        let title = |t: String| div().child(div().min_w_0().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t));
        let card = self.selected.as_ref().and_then(|id| self.card(id));
        let inner = match &drawer {
            Drawer::Inbox if self.nav.all_questions => {
                let head = div().child(icon_button("questions-back", IconName::ChevronLeft, cx.listener(|s, _, _, cx| {
                    s.nav.all_questions = false;
                    cx.notify()
                }))).child(title("Questions".into()));
                let body = self.render_questions(cx);
                self.drawer_frame(head, body, cx)
            }
            Drawer::Inbox => {
                let body = self.render_inbox(cx);
                self.drawer_frame(title("Inbox".into()), body, cx)
            }
            Drawer::Card => {
                let card = card?;
                let head = div()
                    .child(avatar(self.member(card.driver()), 20.))
                    .child(title(card.title.clone()).flex_1().min_w_0())
                    .child(icon_button("card-menu-open", IconName::Ellipsis, cx.listener(|s, _, _, cx| {
                        s.nav.card_menu = !s.nav.card_menu;
                        cx.notify()
                    })));
                let body = self.render_card_panel(&card, cx);
                self.drawer_frame(head, body, cx)
            }
            Drawer::Context => {
                let card = card?;
                let body = self.render_context_panel(&card, window, cx);
                self.drawer_frame(title("Context".into()), body, cx)
            }
            Drawer::Source(id) => {
                let item = self.board.as_ref()?.contexts.get(id)?.clone();
                let head = div().child(badge(item.badge(), 20.)).child(title(item.label().to_string()).min_w_0());
                let body = self.source_detail(&item, None, cx);
                self.drawer_frame(head, body, cx)
            }
            Drawer::Map(id) => {
                let map = self.board.as_ref()?.maps.get(id)?.clone();
                let head = div().child(badge(map_badge(map.source), 20.)).child(title(map.title.clone()).min_w_0());
                let body = self.render_map(&map, cx);
                self.drawer_frame(head, body, cx)
            }
        };
        Some(div().id("panel").occlude().flex_none().w(px(width)).h_full().child(inner).test_support().into_any_element())
    }

    // ---------- Inbox ----------

    /// Everything that waits for me, newest first.
    pub fn inbox_items(&self) -> Vec<InboxItem> {
        let Some(b) = self.board.as_ref() else { return vec![] };
        let me = self.my_id();
        let mut out: Vec<(String, InboxItem)> = self.asks_for_me().into_iter().map(|a| (a.at.clone(), InboxItem::Ask(a))).collect();
        let cards = self.threads_on_board();
        let same_files = collisions_of(b);
        let owner = self.is_board_owner();
        let in_scope: HashSet<String> = cards.iter().filter(|c| !owner && self.drives(c)).flat_map(|c| ledger::open_in_scope(b, &c.id)).map(|i| i.id.clone()).collect();
        for card in cards.into_iter().filter(|c| c.closed.is_none()) {
            let at = last_word(&card).to_string();
            let mine = self.drives(&card);
            for n in b.notices.values().filter(|n| n.to == card.id && n.state == NoticeState::New && (mine || card.owner_id == me)) {
                out.push((n.at.clone(), InboxItem::Notice(card.clone(), n.clone())));
            }
            if !mine {
                continue;
            }
            if let Some(spec) = self.spec_behind(&card) {
                out.push((spec.at.clone(), InboxItem::Spec(card.clone(), spec)));
            }
            for (other, files) in self.collisions_in(&same_files, &card.id) {
                out.push((at.clone(), InboxItem::SameFiles(card.clone(), other, files)));
            }
            match status_of(&card) {
                Status::NotStarted if card.owner_id != me => out.push((card.updated_at.clone(), InboxItem::Assigned(card))),
                Status::NeedsSomeone => out.push((at, InboxItem::Waiting(card))),
                Status::ReadyToFinish => out.push((at, InboxItem::Merged(card))),
                _ => {}
            }
        }
        let my_scope = |i: &LedgerItem| owner || in_scope.contains(&i.id);
        out.extend(ledger::listed(b).into_iter().filter(|i| is_open(i) && my_scope(i)).map(|i| (i.ask.at.clone(), InboxItem::Question(i.clone()))));
        for p in b.proposals.values() {
            let to_me = p.state == ProposalState::Open && self.can_resolve(p);
            let sent_back = p.state == ProposalState::Bounced && p.by == me;
            if to_me || sent_back {
                out.push((p.at.clone(), InboxItem::Proposal(p.clone())));
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out.into_iter().map(|(_, i)| i).collect()
    }

    #[cfg(feature = "automation")]
    pub(crate) fn inbox_json(&self) -> serde_json::Value {
        let row = |i: &InboxItem| {
            let id = match i {
                InboxItem::Ask(a) => &a.id,
                InboxItem::Question(q) => &q.id,
                InboxItem::Proposal(p) => &p.id,
                InboxItem::Notice(_, n) => &n.id,
                InboxItem::Assigned(c) | InboxItem::Waiting(c) | InboxItem::Merged(c) | InboxItem::Spec(c, _) | InboxItem::SameFiles(c, ..) => &c.id,
            };
            serde_json::json!({ "kind": i.kind(), "id": id })
        };
        self.inbox_items().iter().map(row).collect()
    }

    fn render_inbox(&mut self, cx: &mut Context<Self>) -> Div {
        self.questions_local();
        let items = self.inbox_items();
        let answered = self.board.as_ref().is_some_and(|b| !b.ledger.is_empty());
        let busy = self.questions.busy;
        let rows: Vec<AnyElement> = items.iter().enumerate().map(|(i, item)| self.inbox_row(i, item, cx)).collect();
        div()
            .when(rows.is_empty(), |d| d.child(div().id("inbox-empty").text_color(c(MUTED)).child("Nothing waits for you.").test_support()))
            .child(div().id("inbox").flex().flex_col().gap(px(8.)).children(rows).test_support())
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .when(answered, |d| d.child(link("view-questions", "All questions", cx.listener(|s, _, _, cx| s.show_questions(None, cx)))))
                    .child(link("q-check", if busy { "Looking for questions…" } else { "Look for new questions" }, cx.listener(|s, _, _, cx| if !s.questions.busy { s.check_questions(cx) }))),
            )
            .children(self.questions.error.clone().map(|e| div().id("q-error").text_size(px(12.)).text_color(c(WARN)).child(e).test_support()))
            .child(self.render_decisions(cx))
    }

    /// All questions in the Inbox, with one of them on top.
    pub fn show_questions(&mut self, focus: Option<String>, cx: &mut Context<Self>) {
        self.questions.focus = focus;
        self.questions.state_filter = None;
        self.nav.drawer = Some(Drawer::Inbox);
        self.nav.all_questions = true;
        cx.notify();
    }

    fn inbox_row(&self, i: usize, item: &InboxItem, cx: &mut Context<Self>) -> AnyElement {
        match item {
            InboxItem::Ask(a) => self.render_ask(a.clone(), "slot", cx),
            InboxItem::Assigned(card) => {
                let id = card.id.clone();
                let start = button(format!("inbox-start-{}", card.id), "Start", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.open_card(id.clone(), cx)));
                self.inbox_thread(card, format!("{} gave you this thread", self.name_of(&card.owner_id)), &card.updated_at, start, cx)
            }
            InboxItem::Waiting(card) => {
                let id = card.id.clone();
                let open = button(format!("inbox-open-{}", card.id), "Answer", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.open_card(id.clone(), cx)));
                self.inbox_thread(card, "Your agent waits for your answer".into(), last_word(card), open, cx)
            }
            InboxItem::Merged(card) => {
                let id = card.id.clone();
                let done = button(format!("inbox-done-{}", card.id), "Mark done", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.card_act(CardAct::Done, &id, window, cx)));
                self.inbox_thread(card, "Every PR is merged".into(), last_word(card), done, cx)
            }
            InboxItem::Question(q) if self.nav.question.as_ref() == Some(&q.id) => self.render_item(q, cx),
            InboxItem::Question(q) => {
                let id = q.id.clone();
                let on = self.question_screen(q).map_or(String::new(), |f| format!(" about {f}"));
                inbox_card(format!("question-{}", q.id))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)))
                    .child(inbox_head(div().flex_none().w(px(20.)).flex().justify_center().text_color(c(WARN)).font_weight(FontWeight::BOLD).child("?").into_any_element(), format!("{} asks{on}", q.ask.author), &q.ask.at))
                    .child(div().line_clamp(3).text_ellipsis().child(q.ask.quote.clone()))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.nav.question = Some(id.clone());
                        cx.notify()
                    }))
                    .test_support()
                    .into_any_element()
            }
            InboxItem::Proposal(p) => {
                let incoming = p.state != ProposalState::Bounced;
                let from = p.from.as_ref().and_then(|f| self.card(f)).is_some_and(|c| self.can_propose(&c));
                self.render_proposal(p, incoming, from, cx)
            }
            InboxItem::Notice(card, n) => self.render_notice(card, n, cx),
            InboxItem::Spec(card, spec) => self.render_spec_notice(card, spec, cx),
            InboxItem::SameFiles(card, other, files) => self.render_same_files(i, card, other, files),
        }
    }

    fn inbox_thread(&self, card: &ThreadCard, line: String, at: &str, act: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let id = card.id.clone();
        let from = if card.owner_id == self.my_id() { card.driver() } else { &card.owner_id };
        inbox_card(format!("inbox-card-{}", card.id))
            .child(inbox_head(avatar(self.member(from), 20.).into_any_element(), line, at))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .id(ElementId::Name(format!("inbox-title-{}", card.id).into()))
                            .flex_1()
                            .min_w_0()
                            .line_clamp(2)
                            .text_ellipsis()
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(card.title.clone())
                            .on_click(cx.listener(move |s, _, _, cx| s.show_card(id.clone(), cx))),
                    )
                    .child(act),
            )
            .test_support()
            .into_any_element()
    }

    /// The name of the screen a question is about.
    fn question_screen(&self, q: &LedgerItem) -> Option<String> {
        let b = self.board.as_ref()?;
        let region = q.region_id.as_ref().and_then(|r| b.regions.get(r));
        let frame = region.map(|r| r.frame_id.as_str()).or(q.ask.frame_id.as_deref())?;
        b.maps.values().find_map(|m| m.items.get(frame)).map(|i| i.title.clone())
    }

    /// A thread's panel, whoever builds it.
    pub fn show_card(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_thread = None;
        self.view = BoardView::Map;
        self.select(Some(id), cx);
        self.open_drawer(Drawer::Card, cx);
    }

    // ---------- a thread's actions ----------

    /// The rows of a thread's menu, for the canvas ("menu-") and for its panel ("").
    pub(crate) fn card_rows(&self, card: &ThreadCard, prefix: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (mine, plan, open) = (self.drives(card), self.can_plan(card), card.closed.is_none());
        let on_map = !prefix.is_empty();
        let start = if card.t3.is_none() { "Start" } else { "Open" };
        let all = [
            (CardAct::Open, start, on_map && mine && (open || card.t3.is_some())),
            (CardAct::Details, "Details", on_map),
            (CardAct::Child, "New thread under this", true),
            (CardAct::Rename, "Rename", plan),
            (CardAct::Assign, "Give it to someone else", plan && open && card.t3.is_none()),
            (CardAct::Review, "Ask for a review", mine && open),
            (CardAct::Attach, "Attach an existing thread", mine && open && card.t3.is_none() && self.connection.connected()),
            (CardAct::Done, "Mark done", mine && open),
            (CardAct::Reopen, "Reopen", mine && !open),
            (CardAct::Drop, "Drop", mine && open),
            (CardAct::Delete, "Delete", plan),
        ];
        all.into_iter()
            .filter(|a| a.2)
            .map(|(act, label, _)| {
                let id = card.id.clone();
                menu_item(format!("{prefix}{}", act.id()), label, act == CardAct::Delete, cx.listener(move |s, _, window, cx| s.card_act(act, &id, window, cx)))
            })
            .collect()
    }

    fn card_act(&mut self, act: CardAct, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.menu = None;
        if act == CardAct::Open {
            return self.open_card(id.to_string(), cx);
        }
        if self.card(id).is_none() {
            return;
        }
        self.select(Some(id.to_string()), cx);
        if act == CardAct::Child {
            self.open_thread = None;
            self.nav.drawer = None;
            self.tree.reveal = Some(thread_node(id));
            return self.focus_box(window, cx);
        }
        if self.nav.drawer != Some(Drawer::Card) {
            self.open_drawer(Drawer::Card, cx);
        }
        self.nav.card_menu = false;
        match act {
            CardAct::Rename => self.editing = true,
            CardAct::Assign => self.assigning = true,
            CardAct::Review => self.open_ask(None, window, cx),
            CardAct::Attach => self.nav.attaching = true,
            CardAct::Done => self.start_finish(id.to_string(), window, cx),
            CardAct::Reopen => self.reopen(cx),
            CardAct::Drop => {
                self.dropping = true;
                self.inputs.reason.update(cx, |r, cx| r.focus(window, cx));
            }
            CardAct::Delete => self.deleting = Some(id.to_string()),
            CardAct::Open | CardAct::Details | CardAct::Child => {}
        }
        cx.notify();
    }

    // ---------- context ----------

    /// How new this machine's copy of an item is, in words.
    pub(crate) fn fresh_line(&self, item: &ContextItem) -> String {
        match self.freshness(item) {
            Freshness::Latest => "Latest".into(),
            Freshness::Syncing => "Syncing".into(),
            Freshness::Behind(who) => format!("{who} offline, your copy from {}", self.copies().and_then(|c| c.read_at(item)).map_or("earlier".into(), |t| ago(&t))),
            Freshness::Waiting(who) => format!("Waiting for {who}"),
            Freshness::LinkOnly => "Link only".into(),
        }
    }

    /// The line under a map's title, and whether something is wrong.
    pub(crate) fn map_line(&self, id: &str) -> (String, bool) {
        let map = self.board.as_ref().and_then(|b| b.maps.get(id));
        if self.maps.busy.contains_key(id) {
            return ("Reading".into(), false);
        }
        if let Some(e) = self.maps.errors.get(id) {
            return (e.clone(), true);
        }
        let read = self.maps.checked.get(id).or(map.and_then(|m| m.refreshed_at.as_ref()));
        (read.map_or("Not read yet".into(), |t| format!("Read {}", ago(t))), false)
    }

    /// What this thread knows: its own items, its parents' and the project's.
    pub(crate) fn context_list(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Div {
        let Some(b) = self.board.as_ref() else { return div() };
        let mut col = div().flex().flex_col().gap(px(6.));
        let mut last: Option<ContextFrom> = None;
        for ctx in context_flow::for_card(b, &card.id) {
            if last.as_ref() != Some(&ctx.from) {
                let from = match &ctx.from {
                    ContextFrom::Own => "From this thread".to_string(),
                    ContextFrom::Parent(id) => format!("From {}", self.card(id).map(|c| c.title).unwrap_or_default()),
                    ContextFrom::Project => "From the project".to_string(),
                };
                col = col.child(h_label(from).when(last.is_some(), |d| d.pt(px(8.))));
                last = Some(ctx.from.clone());
            }
            let (id, open) = (ctx.item.id().to_string(), self.nav.item.as_deref() == Some(ctx.item.id()));
            col = col.child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LINE))
                    .child(
                        div()
                            .id(ElementId::Name(format!("ctx-row-{id}").into()))
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .px(px(10.))
                            .py(px(7.))
                            .cursor_pointer()
                            .rounded(px(8.))
                            .hover(|s| s.bg(c(RAISED)))
                            .child(badge(ctx.item.badge(), 20.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(ctx.item.label().to_string()))
                                    .child(div().truncate().text_size(px(11.5)).text_color(c(MUTED)).child(self.fresh_line(ctx.item))),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.nav.item = if s.nav.item.as_ref() == Some(&id) { None } else { Some(id.clone()) };
                                cx.notify()
                            }))
                            .test_support(),
                    )
                    .when(open, |d| d.child(self.source_detail(ctx.item, Some(card), cx).px(px(10.)).pb(px(10.)).flex().flex_col().gap(px(10.)))),
            );
        }
        if last.is_none() {
            col = col.child(div().text_color(c(MUTED)).child("No context yet."));
        }
        col
    }

    /// The Context list's own field: a link for the open thread.
    pub fn add_link(&mut self, cx: &mut Context<Self>) {
        let url = self.inputs.paste_url.read(cx).value().to_string();
        self.paste_link(url, self.selected.clone(), cx);
    }

    fn render_context_panel(&mut self, card: &ThreadCard, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.sync_box_input("Paste a link, or drop a file", window, cx);
        let mine = card.owner_id == self.my_id();
        let status = self.render_paste_status(cx);
        div()
            .when(mine, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(text_area("paste-url", &self.inputs.paste_url)))
                        .child(button("paste-add", "Add", Kind::Secondary, self.box_blank(cx), cx.listener(|s, _, _, cx| s.add_link(cx)))),
                )
            })
            .children(status)
            .child(self.context_list(card, cx))
    }

    /// One source: where it came from, how new it is, its text, and what its owner can do with it.
    pub(crate) fn source_detail(&self, item: &ContextItem, card: Option<&ThreadCard>, cx: &mut Context<Self>) -> Div {
        let id = item.id().to_string();
        let mine = item.added_by() == self.my_id();
        let (kind, read) = match item {
            ContextItem::Link { source, via, .. } => {
                let how = match via {
                    Some(ContextVia::Browser) => " in Chrome",
                    Some(ContextVia::Web) => " as a public page",
                    _ => "",
                };
                (group_of(*source), self.copies().and_then(|c| c.read_at(item)).map(|t| format!("Read {}{how}", ago(&t))))
            }
            ContextItem::File { size, .. } => ("File", Some(human_size(*size))),
        };
        let who = if mine { "you".to_string() } else { self.name_of(item.added_by()) };
        let facts = [Some(kind.to_string()), Some(format!("added by {who}")), read].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let text = (!item.is_file()).then(|| store::read_context_text(&self.cfg.data_dir, &id)).flatten().filter(|t| !t.trim().is_empty());
        let error = self.context_fetch_errors.get(&id).filter(|_| !mine).cloned();
        div()
            .child(
                div()
                    .child(div().text_size(px(12.)).child(self.fresh_line(item)))
                    .child(div().id(ElementId::Name(format!("ctx-facts-{id}").into())).text_size(px(12.)).text_color(c(MUTED)).child(facts).test_support()),
            )
            .children(error.map(|line| div().id(ElementId::Name(format!("ctx-fetch-err-{id}").into())).text_size(px(12.)).text_color(c(WARN)).child(line).test_support()))
            .child(div().flex().flex_wrap().gap(px(6.)).children(self.source_buttons(item, card, cx)))
            .when_some(text, |d, t| {
                let cut: String = t.chars().take(TEXT_SHOWN).collect();
                d.child(
                    div()
                        .id(ElementId::Name(format!("ctx-preview-{id}").into()))
                        .p(px(12.))
                        .rounded(px(8.))
                        .bg(c(GROUND))
                        .text_size(px(12.5))
                        .line_height(relative(1.5))
                        .when(card.is_some(), |d| d.max_h(px(220.)).overflow_y_scroll())
                        .child(cut)
                        .test_support(),
                )
            })
    }

    fn source_buttons(&self, item: &ContextItem, card: Option<&ThreadCard>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (id, mine) = (item.id().to_string(), item.added_by() == self.my_id());
        let link = matches!(item, ContextItem::Link { .. });
        let busy = self.refreshing_context.contains(&id);
        let mut out = vec![];
        let mut push = |name: String, label: &str, kind: Kind, disabled: bool, run: Box<dyn Fn(&mut Self, String, &mut Context<Self>)>| {
            let id = id.clone();
            out.push(button(name, label.to_string(), kind, disabled, cx.listener(move |s, _, _, cx| run(s, id.clone(), cx))));
        };
        if let ContextItem::Link { url, .. } = item {
            let url = url.clone();
            push(format!("ctx-open-{id}"), "Open page", Kind::Secondary, false, Box::new(move |s, _, cx| s.open_https(&url, cx)));
        }
        // A thread that already runs gets a new item when its builder sends it.
        if let Some(c) = card.filter(|c| self.drives(c) && self.can_send_to_agent() && self.pending_send_context.contains(&(c.id.clone(), id.clone()))) {
            let (cid, sending) = (c.id.clone(), self.sending_context.contains(&(c.id.clone(), id.clone())));
            push(format!("ctx-send-{id}"), if sending { "Sending…" } else { "Send to the agent" }, Kind::Primary, sending, Box::new(move |s, id, cx| s.send_context_to_agent(cid.clone(), id, cx)));
        }
        if !mine && self.context_fetch_errors.contains_key(&id) {
            push(format!("ctx-get-{id}"), "Try again", Kind::Secondary, false, Box::new(|s, id, cx| s.get_shared_context(id, cx)));
        }
        if mine && link {
            push(format!("ctx-refresh-{id}"), if busy { "Reading…" } else { "Refresh" }, Kind::Secondary, busy, Box::new(|s, id, cx| s.refresh_context(id, cx)));
        }
        // On a Direct board only an item from before sharing was the default is not shared.
        let direct = self.board.as_ref().is_some_and(|b| b.sharing_mode == SharingMode::Direct);
        let sharing = self.sharing_context.contains(&id);
        if mine && !(direct && (item.is_shared() || sharing)) && self.can_share_item(item) {
            if item.is_shared() {
                push(format!("ctx-unshare-{id}"), "Stop sharing", Kind::Ghost, false, Box::new(|s, id, cx| s.unshare_context(id, cx)));
            } else {
                push(format!("ctx-share-{id}"), if sharing { "Sharing…" } else { "Share with the team" }, Kind::Secondary, sharing, Box::new(|s, id, cx| s.share_context(id, cx)));
            }
        }
        if mine {
            push(format!("ctx-del-{id}"), "Remove", Kind::Ghost, false, Box::new(|s, id, cx| s.remove_context(id, cx)));
        }
        if let ContextItem::Link { url, source: ContextSource::Notion | ContextSource::GoogleDrive, .. } = item
            && mine
            && card.is_none()
            && !self.board.as_ref().is_some_and(|b| b.maps.values().any(|m| m.url == *url))
        {
            let url = url.clone();
            push(format!("ctx-map-{id}"), "Add the pages under it", Kind::Secondary, self.map_model().is_none(), Box::new(move |s, _, cx| s.build_map(&url, cx)));
        }
        out
    }

    pub(crate) fn source_rows(&self, id: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(item) = self.board.as_ref().and_then(|b| b.contexts.get(id)) else { return vec![] };
        let mine = item.added_by() == self.my_id();
        let row = |name: &'static str, label: &'static str, run: fn(&mut Self, String, &mut Context<Self>)| {
            let id = id.to_string();
            menu_item(name, label, name == "menu-remove", cx.listener(move |s, _, _, cx| {
                s.tree.menu = None;
                run(s, id.clone(), cx);
                cx.notify();
            }))
        };
        let mut rows = vec![];
        if let ContextItem::Link { .. } = item {
            rows.push(row("menu-page", "Open page", |s, id, cx| {
                if let Some(ContextItem::Link { url, .. }) = s.board.as_ref().and_then(|b| b.contexts.get(&id)).cloned() {
                    s.open_https(&url, cx);
                }
            }));
            if mine {
                rows.push(row("menu-refresh", "Refresh", |s, id, cx| s.refresh_context(id, cx)));
            }
        }
        if mine {
            rows.push(row("menu-remove", "Remove", |s, id, cx| s.remove_context(id, cx)));
        }
        if rows.is_empty() {
            rows.push(row("menu-open", "Open", |s, id, cx| s.open_drawer(Drawer::Source(id), cx)));
        }
        rows
    }

    pub(crate) fn map_rows(&self, id: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(map) = self.board.as_ref().and_then(|b| b.maps.get(id)) else { return vec![] };
        let mine = map.by == self.my_id();
        let row = |name: &'static str, label: &'static str, run: fn(&mut Self, String, &mut Context<Self>)| {
            let id = id.to_string();
            menu_item(name, label, name == "menu-remove", cx.listener(move |s, _, _, cx| {
                s.tree.menu = None;
                run(s, id.clone(), cx);
                cx.notify();
            }))
        };
        let mut rows = vec![row("menu-open", "Open", |s, id, cx| s.open_drawer(Drawer::Map(id), cx))];
        if mine && map.source != MapSource::File {
            rows.push(row("menu-refresh", "Refresh", |s, id, cx| s.refresh_map(id, cx)));
        }
        if mine || self.is_board_owner() {
            rows.push(row("menu-remove", "Remove", |s, id, cx| s.delete_map(id, cx)));
        }
        rows
    }

    // ---------- a thread at full size ----------

    pub(crate) fn render_thread(&mut self, card: &ThreadCard, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.thread_page(&card.id) {
            Some(url) => self.thread_page_view(&url, window, cx),
            None => self.render_unstarted(card, cx),
        };
        // Nothing draws above a native web view, so a message gets its own strip.
        let toast = self.toast.as_ref().map(|(text, _)| div().id("toast").flex_none().px(px(16.)).py(px(8.)).bg(c(TEXT)).text_color(c(GROUND)).child(text.clone()).test_support());
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| s.drop_files(paths.paths(), None, cx)))
            .children(toast)
            .child(div().flex_1().min_h_0().flex().child(div().id("thread-view").flex_1().min_w_0().h_full().child(body).test_support()).children(self.render_drawer(window, cx)))
            .into_any_element()
    }

    fn thread_page_view(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let modal = self.source_connect.is_some() || self.room_sign_in.is_some() || self.room_settings_open || self.imp.open;
        if modal || self.connection.connecting() {
            return div().size_full().bg(c(GROUND)).into_any_element();
        }
        let signed_in = self.web_signed_in(cx);
        let failed = self.run.web == WebSignIn::Failed;
        match self.web_view(window, cx) {
            Err(e) => middle(vec![muted(format!("This thread can't be shown here: {e}"))]),
            Ok(_) if failed => middle(vec![muted("The thread did not open."), button("pane-retry", "Try again", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.sign_web_in(cx)))]),
            Ok(_) if !signed_in => middle(vec![muted("Opening your thread…")]),
            Ok(view) => {
                view.load(url);
                #[cfg(feature = "automation")]
                if view.on_pair_page() {
                    return middle(vec![muted("Connect again to see this thread."), button("pane-connect", "Connect", Kind::Primary, false, cx.listener(|s, _, window, cx| s.connect_by_hand(window, cx)))]);
                }
                view.native.clone().into_any_element()
            }
        }
    }

    /// My thread with no chat yet: it is starting, or something is in the way.
    fn render_unstarted(&self, card: &ThreadCard, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = vec![div().max_w(px(560.)).text_center().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(card.title.clone()).into_any_element()];
        if !card.goal.is_empty() {
            rows.push(div().max_w(px(560.)).text_center().text_color(c(MUTED)).line_clamp(4).text_ellipsis().child(card.goal.clone()).into_any_element());
        }
        let id = card.id.clone();
        if card.t3.is_some() {
            rows.push(muted("This thread is in your own T3 Code app."));
            rows.push(button("open-in-t3", "Open in T3 Code", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.open_in_t3(cx))));
        } else if self.run.launch_next.as_ref() == Some(&card.id) {
            rows.push(muted("Choose the folder with this project's code to start."));
            rows.push(button("choose-folder", "Choose folder", Kind::Primary, false, cx.listener(|s, _, _, cx| s.choose_project_folder(cx))));
        } else if self.busy || (self.nav.starting.as_ref() == Some(&card.id) && self.connection.connected()) {
            rows.push(div().id("starting").flex().items_center().gap(px(8.)).text_color(c(MUTED)).child(glyph(Shape::Half, 9., c(MUTED))).child("Starting…").test_support().into_any_element());
        } else if self.can_send_to_agent() {
            rows.push(button("launch", "Start", Kind::Primary, self.models.is_empty(), cx.listener(move |s, _, _, cx| s.launch_card(id.clone(), cx))));
        } else {
            rows.push(self.render_t3_status(cx).into_any_element());
        }
        middle(rows)
    }
}

fn muted(text: impl Into<SharedString>) -> AnyElement {
    div().text_color(c(MUTED)).child(text.into()).into_any_element()
}

fn middle(rows: Vec<AnyElement>) -> AnyElement {
    div().size_full().flex().flex_col().items_center().justify_center().gap(px(14.)).p(px(24.)).children(rows).into_any_element()
}

/// When a thread's agent last said something.
fn last_word(card: &ThreadCard) -> &str {
    card.facts.as_ref().and_then(|f| f.latest.as_ref()).map_or(&card.updated_at, |l| &l.at)
}

pub(crate) fn inbox_card(id: String) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(10.)).border_1().border_color(c(LINE))
}

/// Who or what, the sentence, and when.
pub(crate) fn inbox_head(mark: AnyElement, line: String, at: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(mark)
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(line))
        .child(div().flex_none().text_size(px(11.5)).text_color(c(MUTED)).child(ago(at)))
}

/// A quiet button of the title bar.
fn bar_button(id: &'static str, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(c(RAISED)))
        .on_click(on_click)
}
