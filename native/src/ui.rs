// The theme and small parts every screen uses, the first-run screens, the panel of a thread, and the dialogs.
use crate::app::*;
use crate::board::*;
use crate::context_adapter::adapter_for;
use crate::engine::EngineState;
use crate::nav_ui::{inbox_card, inbox_head};
use crate::screens::status_color;
use crate::webview::ThreadView;
use gpui_kit::TestSupportExt;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::{ActiveTheme, Icon, IconName};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub(crate) const GROUND: u32 = 0x15171c;
pub(crate) const PANEL: u32 = 0x1b1e25;
pub(crate) const RAISED: u32 = 0x232732;
pub(crate) const LINE: u32 = 0x2e3340;
pub(crate) const TEXT: u32 = 0xeceae4;
pub(crate) const MUTED: u32 = 0x9aa1ae;
const DOT: u32 = 0x252933;
/// Warnings: shared files, must-review notices.
pub(crate) const WARN: u32 = 0xe0a458;
pub(crate) const HEADER_H: f32 = 40.;

pub fn c(x: u32) -> Hsla {
    rgb(x).into()
}

pub(crate) fn member_color(m: Option<&Member>) -> Hsla {
    m.and_then(|m| u32::from_str_radix(m.color.trim_start_matches('#'), 16).ok()).map(c).unwrap_or(c(MUTED))
}

/// Dark initials on the light member colours; light ones on the darker colours older identities picked.
fn ink_on(bg: Hsla) -> Hsla {
    if bg.l > 0.55 { c(GROUND) } else { c(TEXT) }
}

pub(crate) fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

pub fn ago(iso: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else { return String::new() };
    let s = (chrono::Utc::now().timestamp_millis() - t.timestamp_millis()) as f64 / 1000.;
    if s < 45. {
        "just now".into()
    } else if s < 3600. {
        format!("{} min ago", (s / 60.).round())
    } else if s < 86400. {
        format!("{} h ago", (s / 3600.).round())
    } else {
        format!("{} d ago", (s / 86400.).round())
    }
}

/// "11:42" for today, "Dec 3" before that.
fn clock(iso: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else { return String::new() };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%b %-d").to_string() }
}

// Status is a shape plus a word, both in the text colour. Colour is kept for people.

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    Dot,
    Ring,
    Triangle,
    Diamond,
    Half,
    Check,
    Dash,
}

pub(crate) fn shape_of(s: Status) -> Shape {
    match s {
        Status::Working => Shape::Dot,
        Status::NeedsSomeone => Shape::Triangle,
        Status::InReview => Shape::Diamond,
        Status::ReadyToFinish => Shape::Half,
        Status::Idle | Status::NotStarted => Shape::Ring,
        Status::Done => Shape::Check,
        Status::Dropped => Shape::Dash,
    }
}

pub fn status_word(s: Status, mine: bool) -> &'static str {
    if s == Status::NeedsSomeone && mine { "Waiting on you" } else { s.label() }
}

pub(crate) fn status_ink(s: Status) -> Hsla {
    c(if matches!(s, Status::NotStarted | Status::Done | Status::Dropped) { MUTED } else { TEXT })
}

fn polygon(window: &mut Window, pts: &[Point<Pixels>], color: Hsla) {
    let mut p = PathBuilder::fill();
    p.add_polygon(pts, true);
    if let Ok(p) = p.build() {
        window.paint_path(p, color);
    }
}

fn stroke(window: &mut Window, pts: &[Point<Pixels>], width: Pixels, color: Hsla) {
    let mut p = PathBuilder::stroke(width);
    p.add_polygon(pts, false);
    if let Ok(p) = p.build() {
        window.paint_path(p, color);
    }
}

pub(crate) fn glyph(shape: Shape, d: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let s = b.size.width.min(b.size.height);
            let (o, r, w) = (b.origin, s / 2., s * (1.5 / 9.));
            let mid = point(o.x + r, o.y + r);
            let ring = |window: &mut Window| window.paint_quad(quad(b, Corners::all(r), transparent_black(), Edges::all(w), color, BorderStyle::Solid));
            match shape {
                Shape::Dot => window.paint_quad(fill(b, color).corner_radii(Corners::all(r))),
                Shape::Ring => ring(window),
                Shape::Half => {
                    ring(window);
                    let top: Vec<_> = (0..=16)
                        .map(|i| {
                            let a = std::f32::consts::PI * (1. + i as f32 / 16.);
                            point(mid.x + r * a.cos(), mid.y + r * a.sin())
                        })
                        .collect();
                    polygon(window, &top, color);
                }
                Shape::Triangle => polygon(window, &[point(mid.x, o.y), point(o.x + s, o.y + s), point(o.x, o.y + s)], color),
                Shape::Diamond => {
                    let h = s * 0.566;
                    polygon(window, &[point(mid.x, mid.y - h), point(mid.x + h, mid.y), point(mid.x, mid.y + h), point(mid.x - h, mid.y)], color)
                }
                Shape::Check => stroke(window, &[point(o.x + s * 0.08, o.y + s * 0.55), point(o.x + s * 0.4, o.y + s * 0.85), point(o.x + s * 0.95, o.y + s * 0.18)], w, color),
                Shape::Dash => window.paint_quad(fill(Bounds::new(point(o.x, mid.y - w / 2.), size(s, w)), color)),
            }
        },
    )
    .size(px(d))
    .flex_none()
}

pub(crate) fn status_line(s: Status, mine: bool, text: f32, d: f32) -> Div {
    div().flex().items_center().gap(px(d * 0.9)).text_size(px(text)).text_color(status_ink(s)).child(glyph(shape_of(s), d, c(status_color(Some(s))))).child(status_word(s, mine))
}

pub(crate) fn live_prs(card: &ThreadCard) -> Vec<PullRequest> {
    card.facts.iter().flat_map(|f| f.pull_requests.iter()).filter(|p| p.state != PrState::Closed).cloned().collect()
}

fn pr_word(s: PrState) -> &'static str {
    match s {
        PrState::Open => "open",
        PrState::Merged => "merged",
        PrState::Closed => "closed",
    }
}

pub(crate) fn pr_chip(card: &ThreadCard) -> Option<String> {
    match live_prs(card).as_slice() {
        [] => None,
        [p] => Some(format!("PR #{} {}", p.number, pr_word(p.state))),
        _ => progress_of(card),
    }
}

fn latest_of(card: &ThreadCard) -> Option<String> {
    card.facts.as_ref().and_then(|f| f.latest.as_ref()).map(|l| l.text.clone())
}

pub(crate) fn ring(color: Hsla) -> Vec<BoxShadow> {
    vec![BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: false }]
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Primary,
    Secondary,
    Ghost,
}

pub(crate) fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, kind: Kind, disabled: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let (bg, fg, border) = match kind {
        Kind::Primary => (c(TEXT), c(GROUND), c(TEXT)),
        Kind::Secondary => (transparent_black(), c(TEXT), c(LINE)),
        Kind::Ghost => (transparent_black(), c(MUTED), transparent_black()),
    };
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .map(|d| match kind {
                    Kind::Primary => d.hover(|s| s.opacity(0.88)),
                    Kind::Secondary => d.hover(|s| s.bg(c(RAISED))),
                    Kind::Ghost => d.hover(|s| s.text_color(c(TEXT))),
                })
                .on_click(on_click)
        })
        .child(label.into())
        .test_support()
        .into_any_element()
}

pub(crate) fn h_label(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(c(MUTED)).child(text.into())
}

fn block(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.)).child(h_label(label)).child(content)
}

pub(crate) fn chip(text: impl Into<SharedString>, z: f32) -> Div {
    div().flex_none().px(px(6. * z)).py(px(2. * z)).rounded(px(5. * z)).border_1().border_color(c(LINE)).text_size(px(11.5 * z)).text_color(c(MUTED)).child(text.into())
}

pub(crate) fn blank(input: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> bool {
    input.read(cx).value().trim().is_empty()
}

pub(crate) fn scroll_box(id: impl Into<SharedString>, max_h: f32) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).flex().flex_col().max_h(px(max_h)).overflow_y_scroll().border_1().border_color(c(LINE)).rounded(px(8.))
}

pub(crate) fn menu_row(id: impl Into<SharedString>, py: f32) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).px(px(10.)).py(px(py)).cursor_pointer().hover(|s| s.bg(c(RAISED)))
}

pub(crate) fn modal_card(title: &'static str, w: f32, pad: f32, gap: f32, title_size: f32) -> Div {
    div().w(px(w)).p(px(pad)).flex().flex_col().gap(px(gap)).bg(c(PANEL)).border_1().border_color(c(LINE)).rounded(px(12.)).shadow_lg().child(div().text_size(px(title_size)).font_weight(FontWeight::SEMIBOLD).child(title))
}

/// A small muted text action that brightens on hover.
pub(crate) fn link(id: impl Into<SharedString>, label: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(ElementId::Name(id.into()))
        .flex_none()
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(c(MUTED))
        .hover(|s| s.text_color(c(TEXT)))
        .child(label.into())
        .on_click(on_click)
        .test_support()
        .into_any_element()
}

/// A square button with one icon.
pub(crate) fn icon_button(id: &'static str, icon: IconName, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(c(RAISED)))
        .child(Icon::new(icon).size(px(15.)).text_color(c(MUTED)))
        .on_click(on_click)
        .test_support()
        .into_any_element()
}

/// The letter that says what kind of source this is.
pub(crate) fn badge(letter: impl Into<SharedString>, size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * 0.25))
        .bg(c(RAISED))
        .text_color(c(TEXT))
        .text_size(px(size * 0.55))
        .line_height(px(size))
        .font_weight(FontWeight::BOLD)
        .child(letter.into())
}

pub(crate) fn map_badge(source: MapSource) -> &'static str {
    match source {
        MapSource::Notion => "N",
        MapSource::Gdoc => "D",
        MapSource::Figma => "F",
        MapSource::File => "S",
    }
}

/// The box of a menu.
pub(crate) fn popover(id: &'static str, w: f32) -> Stateful<Div> {
    div().id(id).occlude().w(px(w)).p(px(5.)).flex().flex_col().bg(c(PANEL)).border_1().border_color(c(0x3a4152)).rounded(px(10.)).shadow_lg().text_size(px(13.))
}

pub(crate) fn menu_item(id: impl Into<SharedString>, label: impl Into<SharedString>, danger: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    menu_row(id, 6.).flex_none().rounded(px(6.)).when(danger, |d| d.text_color(c(0xf08a86))).child(div().truncate().child(label.into())).on_click(on_click).test_support().into_any_element()
}

/// A menu at the pointer.
pub(crate) fn popup(id: &'static str, at: Point<Pixels>, rows: Vec<AnyElement>, on_out: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(popover(id, 220.).on_mouse_down_out(on_out).children(rows).test_support())).with_priority(1).into_any_element()
}

/// A text field with no frame of its own.
pub(crate) fn text_input(id: &'static str, state: &Entity<gpui_kit::component::input::InputState>) -> AnyElement {
    div().id(id).w_full().child(Input::new(state)).test_support().into_any_element()
}

pub(crate) fn text_area(id: &'static str, state: &Entity<gpui_kit::component::input::TextareaState>) -> AnyElement {
    div().id(id).w_full().child(Textarea::new(state)).test_support().into_any_element()
}

pub(crate) fn avatar(m: Option<&Member>, size: f32) -> Div {
    let initial = m.and_then(|m| m.name.chars().next()).map(|c| c.to_uppercase().to_string()).unwrap_or("?".into());
    let bg = member_color(m);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(bg)
        .text_color(ink_on(bg))
        .text_size(px(size * 0.55))
        .font_weight(FontWeight::BOLD)
        .child(initial)
}

pub(crate) fn dots(zoom: f32, pan: Point<f32>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let gap = 24. * zoom;
            if gap < 8. {
                return;
            }
            let r = zoom.max(0.7);
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            // Group all grid dots into one scene layer so GPUI inserts a single
            // entry into BoundsTree instead of ~1,500+ individual R-tree leaves
            // on every frame.
            window.paint_layer(|window| {
                let mut x = pan.x.rem_euclid(gap);
                while x < w {
                    let mut y = pan.y.rem_euclid(gap);
                    while y < h {
                        let b = Bounds::new(bounds.origin + point(px(x - r), px(y - r)), size(px(2. * r), px(2. * r)));
                        window.paint_quad(fill(b, c(DOT)).corner_radii(px(r)));
                        y += gap;
                    }
                    x += gap;
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Something on the board that needs a look: a warning mark, the sentence, and the facts.
fn warn_card(id: String, title: String, body: String) -> Stateful<Div> {
    let mark = div().flex_none().w(px(20.)).h(px(20.)).flex().items_center().justify_center().child(glyph(Shape::Triangle, 11., c(WARN)));
    inbox_card(id)
        .child(div().flex().gap(px(8.)).child(mark).child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title)))
        .child(div().text_color(c(MUTED)).child(body))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Presence {
    You,
    Here,
    Away,
}

impl Presence {
    pub fn short(self) -> &'static str {
        match self {
            Presence::You => "you",
            Presence::Here => "here now",
            Presence::Away => "away",
        }
    }
}

impl CollabCore {
    pub fn presence(&self, id: &str) -> Presence {
        if id == self.my_id() {
            Presence::You
        } else if self.live && self.online.iter().any(|o| o == id) {
            Presence::Here
        } else {
            Presence::Away
        }
    }

    /// Me first, then whoever is here, then by name.
    pub fn people(&self) -> Vec<Member> {
        let mut people: Vec<Member> = self.board.iter().flat_map(|b| b.members.values().filter(|m| !b.left.contains(&m.id)).cloned()).collect();
        people.sort_by_key(|m| (self.presence(&m.id) != Presence::You, self.presence(&m.id) != Presence::Here, m.name.to_lowercase()));
        people
    }

    pub fn here_now(&self) -> String {
        if !self.live {
            return "Offline".into();
        }
        let members: Vec<&String> = self.board.iter().flat_map(|b| b.members.keys()).collect();
        let here = members.iter().filter(|id| self.online.contains(id)).count();
        format!("{here} of {} here now", members.len())
    }

    fn parent_title(&self, card: &ThreadCard) -> Option<String> {
        card.parent_id.as_ref().and_then(|p| self.card(p)).map(|p| p.title)
    }

    pub fn name_of(&self, id: &str) -> String {
        self.member(id).map(|m| m.name.clone()).unwrap_or("Someone".into())
    }

    /// A note is an ask from someone other than the owner, aimed at the owner.
    fn is_note(&self, from: &str, to: Option<&str>, card_id: &str) -> bool {
        self.card(card_id).is_some_and(|c| c.owner_id != from && to == Some(c.owner_id.as_str()))
    }

    fn open_asks(&self, keep: impl Fn(&Ask) -> bool) -> Vec<Ask> {
        let mut asks: Vec<Ask> = self.board.iter().flat_map(|b| b.asks.values()).filter(|a| keep(a) && self.card(&a.card_id).is_some()).cloned().collect();
        asks.sort_by(|a, b| b.at.cmp(&a.at));
        asks
    }

    fn ask_for_me(&self, a: &Ask) -> bool {
        let me = self.my_id();
        a.to.as_deref().map_or(a.from != me, |to| to == me)
    }

    /// Asks I can answer: aimed at me, or open to anyone and not mine. Newest first.
    pub fn asks_for_me(&self) -> Vec<Ask> {
        self.open_asks(|a| self.ask_for_me(a))
    }

    pub fn asks_on(&self, card_id: &str) -> Vec<Ask> {
        self.open_asks(|a| a.card_id == card_id)
    }

    /// "Ben asked you to review", "You left Ava a note", "Kai asked for a review".
    pub fn ask_line(&self, ask: &Ask) -> String {
        let me = self.my_id();
        let from = if ask.from == me { "You".to_string() } else { self.name_of(&ask.from) };
        match ask.to.as_deref() {
            Some(to) => {
                let to_name = if to == me { "you".to_string() } else { self.name_of(to) };
                if self.is_note(&ask.from, Some(to), &ask.card_id) { format!("{from} left {to_name} a note") } else { format!("{from} asked {to_name} to review") }
            }
            None => format!("{from} asked for a review"),
        }
    }

    /// The accept and dismiss labels.
    pub fn ask_answers(&self, ask: &Ask) -> (&'static str, &'static str) {
        if self.is_note(&ask.from, ask.to.as_deref(), &ask.card_id) { ("Got it", "Dismiss") } else { ("Review", "Not now") }
    }

    /// One entry of a thread's history as a sentence.
    pub fn history_line(&self, e: &HistoryEntry) -> String {
        let by = self.name_of(&e.by);
        match &e.event {
            HistoryEvent::Created => format!("{by} made this thread"),
            HistoryEvent::Linked => format!("{by} started it"),
            HistoryEvent::Closed { as_: CloseAs::Done } => format!("{by} marked it done"),
            HistoryEvent::Closed { as_: CloseAs::Dropped } => format!("{by} dropped it"),
            HistoryEvent::Reopened => format!("{by} reopened it"),
            HistoryEvent::Goal => format!("{by} changed the goal"),
            HistoryEvent::Asked { to: Some(to) } if self.is_note(&e.by, Some(to), &e.card_id) => format!("{by} left {} a note", self.name_of(to)),
            HistoryEvent::Asked { to: Some(to) } => format!("{by} asked {} to review", self.name_of(to)),
            HistoryEvent::Asked { to: None } => format!("{by} asked for a review"),
            HistoryEvent::Answered { as_, from, to } => {
                let note = self.is_note(from, to.as_deref(), &e.card_id);
                let from = self.name_of(from);
                match (as_, note) {
                    (AskOutcome::Accepted, false) => format!("{by} accepted {from}'s ask"),
                    (AskOutcome::Accepted, true) => format!("{by} read {from}'s note"),
                    (AskOutcome::Dismissed, false) => format!("{by} passed on {from}'s ask"),
                    (AskOutcome::Dismissed, true) => format!("{by} dismissed {from}'s note"),
                    (AskOutcome::Withdrawn, false) => format!("{by} withdrew an ask"),
                    (AskOutcome::Withdrawn, true) => format!("{by} withdrew a note"),
                }
            }
            HistoryEvent::Pr { number, state: PrState::Merged } => format!("PR #{number} merged"),
            HistoryEvent::Pr { number, .. } => format!("{by}'s agent opened PR #{number}"),
            HistoryEvent::ContextAdded { label } => format!("{by} added {label}"),
            HistoryEvent::ContextRemoved { label } => format!("{by} removed {label}"),
        }
    }

    /// A card's history, oldest first.
    pub fn history_of(&self, card_id: &str) -> Vec<HistoryEntry> {
        self.board.iter().flat_map(|b| b.history.iter()).filter(|e| e.card_id == card_id).cloned().collect()
    }

}

impl Render for CollabCore {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_edit_load {
            self.load_edit(window, cx);
        }
        if self.pending_clear_board_input {
            self.pending_clear_board_input = false;
            self.inputs.board.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let on_board = self.board.is_some() && !self.update_required && !self.board_expired;
        let body = if self.me.is_none() {
            self.render_name(cx).into_any_element()
        } else if self.room.is_none() {
            self.render_pick(cx).into_any_element()
        } else if self.update_required {
            self.render_update_required(cx).into_any_element()
        } else if self.board_expired {
            self.render_board_expired(cx).into_any_element()
        } else if self.board.is_none() {
            self.render_opening_or_offline(cx).into_any_element()
        } else {
            self.render_board(window, cx)
        };
        div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(c(GROUND))
            .text_color(c(TEXT))
            .text_size(px(13.))
            .line_height(relative(1.4))
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().flex().child(body))
            .when(on_board && self.nav.board_menu, |d| d.child(self.render_board_menu(window, cx)))
            .when(on_board, |d| d.children(self.render_tree_menu(cx)))
            .when_some(self.source_connect.clone(), |d, sc| d.child(self.render_source_connect(sc, window, cx)))
            .when_some(self.room_sign_in.clone(), |d, rs| d.child(self.render_room_sign_in(rs, window, cx)))
            .when(self.room_settings_open, |d| d.child(self.render_room_settings(cx)))
            .when(self.imp.open, |d| d.child(self.render_import(cx)))
            .map(|d| {
                #[cfg(feature = "automation")]
                if self.connection.connecting() {
                    return d.child(self.render_connect(window, cx));
                }
                d
            })
            .when_some(self.toast.clone().filter(|_| self.open_thread.is_none()), |d, (text, _)| {
                d.child(
                    div().absolute().bottom(px(76.)).left_0().right_0().flex().justify_center().child(
                        div().id("toast").max_w(px(560.)).px(px(14.)).py(px(9.)).rounded(px(9.)).bg(c(TEXT)).text_color(c(GROUND)).shadow_lg().child(text).test_support(),
                    ),
                )
            })
            .test_support()
    }
}

impl CollabCore {
    fn render_name(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.auth_required() && self.current_session().is_none() && !self.skip_welcome_sign_in {
            let limits_line = self
                .service_config
                .as_ref()
                .filter(|cfg| cfg.limits_enabled)
                .map(|cfg| {
                    let stored = cfg.limits.max_stored_boards;
                    let direct = cfg.limits.max_direct_boards;
                    let storage = human_size(cfg.limits.max_account_storage_bytes);
                    let days = (cfg.limits.idle_expire_seconds / 86_400).max(1);
                    let stored_word = if stored == 1 { "stored encrypted board" } else { "stored encrypted boards" };
                    let direct_word = if direct == 1 { "direct board" } else { "direct boards" };
                    let day_word = if days == 1 { "day" } else { "days" };
                    format!(
                        "Free allowance: {stored} {stored_word}, {direct} {direct_word}, and {storage} total storage. Inactive boards expire after {days} {day_word}."
                    )
                });
            let not_ready = self.service_config.as_ref().is_some_and(|cfg| !cfg.auth_configured);
            return div()
                .id("welcome-signin-screen")
                .size_full()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(dots(1., point(0., 0.)))
                .child(
                    modal_card("Sign in to CollabCore", 450., 24., 14., 20.)
                        .child(
                            div()
                                .text_color(c(MUTED))
                                .child("Sign in once with GitHub to create boards on the hosted room. Your name on boards comes from your account."),
                        )
                        .when_some(limits_line, |d, line| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .rounded(px(8.))
                                    .bg(c(GROUND))
                                    .border_1()
                                    .border_color(c(LINE))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(7.))
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT))
                                            .child(glyph(Shape::Dot, 8., c(TEXT)))
                                            .child("Hosted room"),
                                    )
                                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(line)),
                            )
                        })
                        .when(not_ready, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .text_size(px(12.))
                                    .text_color(c(MUTED))
                                    .child(glyph(Shape::Triangle, 9., c(TEXT)))
                                    .child("Sign in is not configured on this room yet."),
                            )
                        })
                        .child(div().flex().child(button(
                            "sign-in-btn",
                            "Sign in with GitHub",
                            Kind::Primary,
                            self.room_sign_in.is_some() || not_ready,
                            cx.listener(|s, _, window, cx| s.start_room_sign_in(window, cx)),
                        )))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .pt(px(2.))
                                .child(button(
                                    "skip-to-join",
                                    "Join with a link instead",
                                    Kind::Secondary,
                                    false,
                                    cx.listener(|s, _, _, cx| {
                                        s.skip_welcome_sign_in = true;
                                        cx.notify();
                                    }),
                                ))
                                .child(button(
                                    "open-room-settings",
                                    "Use our own room",
                                    Kind::Ghost,
                                    false,
                                    cx.listener(|s, _, window, cx| s.open_room_settings(window, cx)),
                                )),
                        ),
                )
                .test_support()
                .into_any_element();
        }
        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(dots(1., point(0., 0.)))
            .child(
                modal_card("Welcome to CollabCore", 420., 24., 14., 20.)
                    .child(block("Your name", text_input("in-name", &self.inputs.name)))
                    .child(div().flex().child(button("continue", "Continue", Kind::Primary, blank(&self.inputs.name, cx), cx.listener(|s, _, _, cx| s.submit_name(cx))))),
            )
            .into_any_element()
    }

    fn render_sharing_choice(&self, mode: SharingMode, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.create_sharing_mode == mode;
        div()
            .id(SharedString::from(format!("sharing-opt-{}", mode.as_str())))
            .flex()
            .items_start()
            .gap(px(10.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(if selected { TEXT } else { LINE }))
            .cursor_pointer()
            .hover(|s| s.bg(c(RAISED)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.create_sharing_mode = mode;
                cx.notify()
            }))
            .child(div().mt(px(4.)).child(glyph(if selected { Shape::Dot } else { Shape::Ring }, 9., c(TEXT))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(mode.label()))
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(mode.description())),
            )
            .test_support()
            .into_any_element()
    }

    fn render_saved_boards_block(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.saved_rooms.is_empty() {
            return None;
        }
        let current_id = self.room.as_ref().map(|r| r.id.as_str());
        let rows: Vec<AnyElement> = self
            .saved_rooms
            .iter()
            .map(|r| {
                let id = r.id.clone();
                let is_current = current_id == Some(r.id.as_str());
                let name = if r.name.trim().is_empty() { "Untitled board".to_string() } else { r.name.clone() };
                div()
                    .id(SharedString::from(format!("saved-board-{}", r.id)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if is_current { c(TEXT) } else { c(LINE) })
                    .bg(if is_current { c(RAISED) } else { c(GROUND) })
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)))
                    .on_click(cx.listener(move |s, _, _, cx| s.open_saved_room(id.clone(), cx)))
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).truncate().child(name))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(MUTED))
                            .flex_none()
                            .child(if is_current { "Retry" } else { "Open" }),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect();
        Some(
            block(
                "Your boards",
                div().id("saved-boards-list").flex().flex_col().gap(px(6.)).children(rows).test_support(),
            )
            .into_any_element(),
        )
    }

    fn render_board_expired(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let room_id = self.room.as_ref().map(|r| r.id.clone());
        div()
            .id("board-expired-screen")
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(dots(1., point(0., 0.)))
            .child(
                modal_card("Board expired", 440., 24., 14., 20.)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT))
                            .child(glyph(Shape::Ring, 9., c(TEXT)))
                            .child("Removed after inactivity"),
                    )
                    .child(
                        div()
                            .text_color(c(MUTED))
                            .child("This board and its stored files were removed from the hosted room after being inactive."),
                    )
                    .children(self.render_saved_boards_block(cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(button(
                                "back-to-boards",
                                "Back to boards",
                                Kind::Primary,
                                false,
                                cx.listener(|s, _, _, cx| s.leave_current_room(cx)),
                            ))
                            .when_some(room_id, |d, id| {
                                d.child(button(
                                    "remove-expired-board",
                                    "Remove from list",
                                    Kind::Secondary,
                                    false,
                                    cx.listener(move |s, _, _, cx| s.remove_saved_room(id.clone(), cx)),
                                ))
                            }),
                    ),
            )
            .test_support()
    }

    fn render_limit_notice(&self, notice: &LimitNotice, cx: &mut Context<Self>) -> AnyElement {
        let is_stored_cap = notice.code == "stored_board_limit_reached";
        div()
            .id("limit-notice")
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(c(RAISED))
            .border_1()
            .border_color(c(TEXT))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT))
                    .child(glyph(Shape::Triangle, 10., c(TEXT)))
                    .child("Free limit reached"),
            )
            .child(div().id("limit-notice-message").text_size(px(12.)).text_color(c(TEXT)).child(notice.message.clone()).test_support())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(is_stored_cap, |d| {
                        d.child(button(
                            "limit-use-direct",
                            "Use Direct sharing",
                            Kind::Primary,
                            false,
                            cx.listener(|s, _, _, cx| {
                                s.create_sharing_mode = SharingMode::Direct;
                                s.limit_notice = None;
                                cx.notify();
                            }),
                        ))
                    })
                    .child(button(
                        "limit-use-own-room",
                        "Use our own room",
                        Kind::Secondary,
                        false,
                        cx.listener(|s, _, window, cx| s.open_room_settings(window, cx)),
                    )),
            )
            .test_support()
            .into_any_element()
    }

    fn render_update_required(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(dots(1., point(0., 0.)))
            .child(
                div()
                    .id("update-required-card")
                    .w(px(440.))
                    .p(px(24.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .text_size(px(12.))
                            .text_color(c(TEXT))
                            .child(glyph(Shape::Triangle, 9., c(TEXT)))
                            .child("Update required"),
                    )
                    .child(
                        div()
                            .id("update-required-msg")
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT))
                            .child("Update CollabCore to open this board.")
                            .test_support(),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(MUTED))
                            .child("This board uses a newer version of CollabCore than the app installed here."),
                    )
                    .children(self.render_saved_boards_block(cx))
                    .child(
                        div().flex().child(button(
                            "back-to-boards",
                            "All boards",
                            Kind::Secondary,
                            false,
                            cx.listener(|s, _, _, cx| s.leave_current_room(cx)),
                        )),
                    )
                    .test_support(),
            )
    }

    fn render_opening_or_offline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let board_name = self.room.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| "Board".into());
        if let Some(err) = self.room_error.as_ref() {
            return div()
                .size_full()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(dots(1., point(0., 0.)))
                .child(
                    div()
                        .id("room-unreachable-card")
                        .w(px(440.))
                        .max_h(px(640.))
                        .overflow_y_scroll()
                        .p(px(24.))
                        .bg(c(PANEL))
                        .border_1()
                        .border_color(c(LINE))
                        .rounded(px(12.))
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .text_size(px(12.))
                                .text_color(c(TEXT))
                                .child(glyph(Shape::Ring, 9., c(TEXT)))
                                .child(if self.member_refused { "Refused" } else { "Offline" }),
                        )
                        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(board_name))
                        .child(div().id("room-unreachable-msg").text_size(px(13.)).text_color(c(TEXT)).child(err.clone()).test_support())
                        .child(div().text_size(px(12.)).text_color(c(MUTED)).child(if self.member_refused {
                            "Each install joins as its own member. If you lost your CollabCore data or moved to a new computer, the board owner can reset your identity in their members list. Then retry the board below."
                        } else {
                            "Check your connection. CollabCore will keep trying in the background, or you can open another board."
                        }))
                        .children(self.render_saved_boards_block(cx))
                        .child(
                            div().flex().child(button(
                                "back-to-boards",
                                "Create or join a board",
                                Kind::Secondary,
                                false,
                                cx.listener(|s, _, _, cx| s.leave_current_room(cx)),
                            )),
                        )
                        .test_support(),
                )
                .into_any_element();
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(c(MUTED))
                    .child(glyph(Shape::Half, 9., c(MUTED)))
                    .child("Opening the board…"),
            )
            .when(!self.saved_rooms.is_empty(), |d| {
                d.child(button(
                    "back-to-boards",
                    "All boards",
                    Kind::Secondary,
                    false,
                    cx.listener(|s, _, _, cx| s.leave_current_room(cx)),
                ))
            })
            .into_any_element()
    }

    /// Create a board or paste an invite link; boards opened before are one click away.
    fn render_pick(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let auth_req = self.auth_required();
        let needs_sign_in = auth_req && self.current_session().is_none();
        let usage = self.account_usage.as_ref().zip(self.service_config.as_ref()).filter(|(_, cfg)| cfg.limits_enabled).map(|(usage, cfg)| {
            format!("{} of {} boards, {} of {}", usage.stored_boards + usage.direct_boards, cfg.limits.max_stored_boards + cfg.limits.max_direct_boards, human_size(usage.storage_bytes), human_size(cfg.limits.max_account_storage_bytes))
        });
        let account = auth_req.then(|| {
            let card = div().id("account-status-card").flex().items_center().gap(px(8.)).px(px(12.)).py(px(8.)).rounded(px(8.)).bg(c(GROUND)).text_size(px(12.));
            match self.current_session() {
                Some(s) => card
                    .child(div().flex_1().min_w_0().child(div().truncate().child(format!("Signed in as {}", s.account.name))).when_some(usage, |d, line| d.child(div().id("account-usage-line").text_color(c(MUTED)).child(line).test_support())))
                    .child(link("sign-out-btn", "Sign out", cx.listener(|s, _, _, cx| s.sign_out_room(cx)))),
                None => card
                    .child(div().flex_1().min_w_0().text_color(c(MUTED)).child("Sign in to create a board. A link works without it."))
                    .child(button("sign-in-btn", "Sign in with GitHub", Kind::Primary, self.room_sign_in.is_some(), cx.listener(|s, _, window, cx| s.start_room_sign_in(window, cx)))),
            }
            .test_support()
        });
        // A room that keeps files offers it; everywhere else a board is Direct and nobody has to choose.
        let sharing = self.stored_mode_enabled().then(|| {
            div().flex().flex_col().gap(px(6.)).children([SharingMode::Direct, SharingMode::Stored].map(|m| {
                self.render_sharing_choice(m, cx)
            }))
        });
        let row = |input: AnyElement, button: AnyElement| div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input)).child(button);
        let (no_name, no_link) = (blank(&self.inputs.board, cx), blank(&self.inputs.link, cx));
        div().id("pick-screen").size_full().relative().overflow_y_scroll().flex().flex_col().items_center().py(px(28.)).child(dots(1., point(0., 0.))).child(
            modal_card("Start a board", 460., 24., 18., 20.)
                .flex_none()
                .my_auto()
                .children(account)
                .when_some(self.limit_notice.as_ref(), |d, notice| d.child(self.render_limit_notice(notice, cx)))
                .child(
                    block("New board", row(
                        text_input("in-board", &self.inputs.board),
                        button("create-board", "Create", Kind::Primary, no_name || self.busy || needs_sign_in, cx.listener(|s, _, _, cx| s.create_board(cx))),
                    ))
                    .children(sharing),
                )
                .child(block("Join your team", row(
                    text_input("in-link", &self.inputs.link),
                    button("join-board", "Join", Kind::Secondary, no_link || self.busy, cx.listener(|s, _, _, cx| s.join_board(cx))),
                )))
                .children(self.render_saved_boards_block(cx))
                .child(div().flex().child(link("open-room-settings", if self.is_using_custom_room() { format!("Our own room: {}", self.active_room_url()) } else { "Use our own room".into() }, cx.listener(|s, _, window, cx| s.open_room_settings(window, cx))))),
        ).test_support()
    }

    fn render_board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(card) = self.open_thread.as_ref().and_then(|id| self.card(id)) {
            return self.render_thread(&card, window, cx);
        }
        self.open_thread = None;
        let centre = if self.view == BoardView::Screens { self.render_screen(cx) } else { self.render_tree(window, cx) };
        let on_tree = self.view == BoardView::Map;
        let drawer = self.render_drawer(window, cx);
        let status = (on_tree && !self.can_send_to_agent()).then(|| div().absolute().top(px(12.)).left(px(14.)).child(self.render_t3_status(cx)));
        let box_ = on_tree.then(|| self.render_box(window, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.render_expiry(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(centre)
                    .children(status)
                    .children(box_)
                    .children(drawer.map(|d| div().absolute().top_0().right_0().bottom_0().shadow_lg().child(d))),
            )
            .into_any_element()
    }

    /// The warning that an unused board will be removed.
    fn render_expiry(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let exp = self.board_expiry.as_ref().filter(|e| e.warning)?;
        let left_ms = exp.expires_at.saturating_sub(chrono::Utc::now().timestamp_millis() as u64);
        let when = match left_ms.div_ceil(86_400_000) {
            _ if left_ms < 86_400_000 => "less than a day".to_string(),
            1 => "1 day".to_string(),
            n => format!("{n} days"),
        };
        Some(
            div()
                .id("expiry-banner")
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(14.))
                .py(px(6.))
                .border_b_1()
                .border_color(c(LINE))
                .text_size(px(12.))
                .child(div().flex().items_center().gap(px(8.)).min_w_0().child(glyph(Shape::Triangle, 9., c(WARN))).child(format!("Nobody used this board for a while. It goes away in {when}.")))
                .child(button("expiry-keep-active", "Keep it", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.keep_board_active(cx))))
                .test_support()
                .into_any_element(),
        )
    }

    fn history_rows(&self, entries: &[HistoryEntry]) -> Vec<AnyElement> {
        entries
            .iter()
            .map(|e| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(div().w(px(44.)).flex_none().text_color(c(MUTED)).child(clock(&e.at)))
                    .child(div().flex_1().min_w_0().child(self.history_line(e)))
                    .into_any_element()
            })
            .collect()
    }

    pub(crate) fn render_t3_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let col = div().id("t3-status").flex().flex_col().gap(px(8.)).px(px(10.)).text_size(px(12.)).text_color(c(MUTED));
        let line = |shape, ink, text: String| div().flex().items_start().gap(px(8.)).child(div().flex_none().pt(px(4.)).child(glyph(shape, 9., ink))).child(div().id("t3-line").flex_1().min_w_0().child(text).test_support());
        let act = |id: &'static str, label: &'static str, f: fn(&mut CollabCore, &mut Window, &mut Context<CollabCore>)| {
            div().flex().child(button(id, label, Kind::Secondary, false, cx.listener(move |s, _, window, cx| f(s, window, cx))))
        };
        if self.run.cli.is_some() {
            return match &self.engine {
                EngineState::Ready => col.child(line(Shape::Dot, c(TEXT), "Coding engine ready".into())),
                EngineState::Starting => col.child(line(Shape::Ring, c(MUTED), "Starting the coding engine…".into())),
                EngineState::Failed(reason) => col.child(line(Shape::Ring, c(MUTED), reason.clone())).child(act("engine-retry", "Try again", |s, _, cx| s.retry_engine(cx))),
            };
        }
        match &self.connection {
            Connection::Connected { can_launch: true } => col.child(line(Shape::Dot, c(TEXT), "Your T3 Code is connected".into())),
            #[cfg(feature = "automation")]
            Connection::Connected { can_launch: false } => col
                .child(line(Shape::Dot, c(TEXT), "Connected, read only. Reconnect with a higher level to launch threads.".into()))
                .child(act("t3-reconnect", "Reconnect", |s, window, cx| s.connect_by_hand(window, cx))),
            #[cfg(feature = "automation")]
            Connection::Disconnected => col
                .child(line(Shape::Ring, c(MUTED), "Your T3 Code is not connected".into()))
                .child(act("t3-connect", "Connect", |s, window, cx| s.connect_by_hand(window, cx))),
            #[cfg(feature = "automation")]
            Connection::Failed { reason } => col
                .child(line(Shape::Ring, c(MUTED), reason.clone()))
                .child(act("t3-retry", "Try again", |s, _, cx| s.retry_t3(cx))),
            _ => col.child(line(Shape::Ring, c(MUTED), "Checking T3 Code…".into())),
        }
    }

    /// The one web view, made on first use; the connect screen and the own-thread pane share it.
    pub fn web_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<&mut ThreadView, String> {
        if self.thread_view.is_none() {
            let view = ThreadView::new(&self.cfg.data_dir, window, cx).map_err(|e| e.to_string())?;
            view.native.set_background(c(GROUND), cx);
            self.thread_view = Some(view);
        }
        self.thread_view.as_mut().ok_or_else(|| "no web view".into())
    }

    fn ask_answer_buttons(&self, prefix: &'static str, ask: &Ask, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let (yes, no) = self.ask_answers(ask);
        let (accept, dismiss) = (ask.id.clone(), ask.id.clone());
        (
            button(format!("{prefix}-accept-{}", ask.id), yes, Kind::Primary, false, cx.listener(move |s, _, _, cx| s.resolve_ask(accept.clone(), AskOutcome::Accepted, cx))),
            button(format!("{prefix}-dismiss-{}", ask.id), no, Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.resolve_ask(dismiss.clone(), AskOutcome::Dismissed, cx))),
        )
    }

    /// An open ask: in the Inbox ("slot"), or in its thread's drawer ("pane"), which leaves out the thread's title.
    pub(crate) fn render_ask(&self, ask: Ask, place: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let asker = self.member(&ask.from);
        let card = self.card(&ask.card_id);
        let context = card.filter(|_| place == "slot").map(|c| {
            let pr = live_prs(&c).into_iter().find(|p| p.state == PrState::Open).map(|p| format!(", PR #{}", p.number)).unwrap_or_default();
            format!("{}{pr}", c.title)
        });
        let answerable = self.ask_for_me(&ask);
        let withdrawable = ask.from == self.my_id();
        let withdraw = ask.id.clone();
        inbox_card(format!("{place}-ask-{}", ask.id))
            .child(inbox_head(avatar(asker, 20.).into_any_element(), self.ask_line(&ask), &ask.at))
            .children(context.map(|t| div().text_size(px(12.)).text_color(c(MUTED)).child(t)))
            .when(!ask.note.is_empty(), |d| d.child(div().child(ask.note.clone())))
            .children(self.render_ask_proof(&ask, place, cx))
            .when(answerable || withdrawable, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .when(answerable, |d| {
                            let (accept, dismiss) = self.ask_answer_buttons(place, &ask, cx);
                            d.child(accept).child(dismiss)
                        })
                        .when(withdrawable, |d| {
                            d.child(button(format!("{place}-withdraw-{}", ask.id), "Withdraw", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.resolve_ask(withdraw.clone(), AskOutcome::Withdrawn, cx))))
                        }),
                )
            })
            .test_support()
            .into_any_element()
    }

    /// Asking for a review on my own thread, or leaving a note on a teammate's.
    fn render_ask_form(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Div {
        let mine = card.owner_id == self.my_id();
        let to = self.asking.clone().flatten();
        let label = if mine { "Ask for a review".to_string() } else { format!("Note for {}", self.name_of(&card.owner_id)) };
        let choices = mine.then(|| {
            let mut people: Vec<(String, Option<String>)> = vec![("Anyone".into(), None)];
            people.extend(self.people().into_iter().filter(|m| m.id != card.owner_id).map(|m| (m.name, Some(m.id))));
            div().flex().flex_wrap().gap(px(6.)).children(people.into_iter().map(|(name, id)| {
                let kind = if id == to { Kind::Primary } else { Kind::Secondary };
                let el = format!("ask-to-{}", id.as_deref().unwrap_or("anyone"));
                button(el, name, kind, false, cx.listener(move |s, _, _, cx| {
                    s.asking = Some(id.clone());
                    cx.notify()
                }))
            }))
        });
        let empty = blank(&self.inputs.note, cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(h_label(label))
            .children(choices)
            .child(text_input("in-note", &self.inputs.note))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("ask-send", "Send", Kind::Primary, !mine && empty, cx.listener(|s, _, _, cx| s.send_ask(cx))))
                    .child(button("ask-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.asking = None;
                        cx.notify()
                    }))),
            )
    }

    fn pane_status(&self, card: &ThreadCard) -> Div {
        let mine = self.drives(card);
        let who = if mine { "Yours".into() } else { format!("{}'s", self.name_of(card.driver())) };
        let whose = match self.parent_title(card) {
            Some(p) => format!("{who}, under {p}"),
            None => who,
        };
        status_line(status_of(card), mine, 12., 9.).child(div().min_w_0().truncate().text_color(c(MUTED)).child(whose))
    }

    fn pane_history(&self, card_id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let history = self.history_of(card_id);
        let shown = if self.history_all { 0 } else { history.len().saturating_sub(5) };
        if history.is_empty() {
            return None;
        }
        let toggle = (history.len() > 5).then(|| {
            link("history-all", if self.history_all { "Show fewer" } else { "Show all" }, cx.listener(|s, _, _, cx| {
                s.history_all = !s.history_all;
                cx.notify()
            }))
        });
        Some(
            div()
                .id("pane-history")
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().flex().items_center().child(h_label("History")).child(div().flex_1()).children(toggle))
                .children(self.history_rows(&history[shown..]))
                .test_support()
                .into_any_element(),
        )
    }

    /// The board's T3 Code project under the board name. Only the board owner can change it.
    pub(crate) fn render_board_project(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.board.as_ref().and_then(|b| b.project.as_ref()).map(|p| p.title.clone());
        let owner = self.is_board_owner();
        let line = div()
            .id("board-project")
            .mt(px(2.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(c(MUTED))
            .child(div().min_w_0().truncate().child(match &current {
                Some(t) => format!("Project: {t}"),
                None => "Project: any".into(),
            }))
            .when(owner && !self.projects.is_empty(), |d| {
                d.child(link("board-project-change", if self.board_project_open { "Cancel" } else { "Change" }, cx.listener(|s, _, _, cx| {
                    s.board_project_open = !s.board_project_open;
                    cx.notify()
                })))
            })
            .test_support();
        let list = (owner && self.board_project_open).then(|| {
            scroll_box("board-project-options", 200.)
                .child(menu_row("board-project-none", 6.).child("Any project").on_click(cx.listener(|s, _, _, cx| s.set_board_project(None, cx))).test_support())
                .children(self.projects.iter().enumerate().map(|(i, p)| {
                    let p = p.clone();
                    menu_row(format!("board-project-opt-{i}"), 6.).child(p.name.clone()).on_click(cx.listener(move |s, _, _, cx| s.set_board_project(Some(p.clone()), cx))).test_support()
                }))
        });
        div().flex().flex_col().gap(px(4.)).child(line).children(list)
    }

    /// Other open branches whose open PRs change the same files as this card's: (their title, the files).
    pub fn collisions_for(&self, card_id: &str) -> Vec<(String, Vec<String>)> {
        self.board.as_ref().map(|b| self.collisions_in(&collisions_of(b), card_id)).unwrap_or_default()
    }

    pub(crate) fn collisions_in(&self, all: &[Collision], card_id: &str) -> Vec<(String, Vec<String>)> {
        let other = |x: &Collision| if x.a == card_id { Some(x.b.clone()) } else { (x.b == card_id).then(|| x.a.clone()) };
        all.iter().filter_map(|x| Some((self.card(&other(x)?).map(|c| c.title).unwrap_or_default(), x.files.clone()))).collect()
    }

    /// Notices sent to a card: new ones first, then newest first.
    pub fn inbox_of(&self, card_id: &str) -> Vec<Notice> {
        self.board.as_ref().map(|b| crate::proposals::inbox(b, card_id)).unwrap_or_default()
    }

    /// A must-review notice waits on the card until it is pulled or skipped.
    pub fn must_review(&self, card_id: &str) -> bool {
        self.board.iter().flat_map(|b| b.notices.values()).any(|n| n.to == card_id && n.state == NoticeState::New && n.kind == NoticeKind::MustReview)
    }

    /// The shared spec of a root thread.
    fn render_spec(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let plan = self.can_plan(card);
        if card.parent_id.is_some() || (card.spec.is_none() && !plan) {
            return None;
        }
        let sid = card.id.clone();
        let head = div()
            .flex()
            .items_center()
            .child(h_label(match &card.spec {
                Some(s) => format!("Shared spec v{}", s.version),
                None => "Shared spec".to_string(),
            }))
            .child(div().flex_1())
            .when(plan && !self.editing_spec, |d| {
                d.child(link("spec-edit", if card.spec.is_some() { "Edit" } else { "Write" }, cx.listener(move |s, _, window, cx| s.start_spec_edit(sid.clone(), window, cx))))
            });
        let body = if plan && self.editing_spec {
            let save = card.id.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(text_area("in-spec", &self.inputs.spec))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button("spec-save", "Save spec", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.save_spec(save.clone(), cx))))
                        .child(button("spec-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                            s.editing_spec = false;
                            cx.notify()
                        }))),
                )
        } else {
            match &card.spec {
                Some(s) => div().child(s.text.clone()),
                None => div().text_color(c(MUTED)).child("Rules every thread below gets when it starts."),
            }
        };
        Some(div().id("spec").flex().flex_col().gap(px(6.)).p(px(12.)).bg(c(PANEL)).border_1().border_color(c(LINE)).rounded(px(10.)).child(head).child(body).test_support().into_any_element())
    }

    /// A notice to a thread. Pull sends it into the thread's own chat; Skip sets it aside. Must review stands out and is
    /// pulled, never skipped.
    pub(crate) fn render_notice(&self, card: &ThreadCard, n: &Notice, cx: &mut Context<Self>) -> AnyElement {
        let can_pull = self.drives(card);
        let can_skip = can_pull || card.owner_id == self.my_id();
        let strong = n.kind == NoticeKind::MustReview;
        let fresh = n.state == NoticeState::New;
        let source = self.board.as_ref().map(|b| crate::proposals::notice_source(b, n)).unwrap_or_default();
        let busy = self.pulling.contains(&n.id);
        let (pull, skip) = (n.id.clone(), n.id.clone());
        let when = match n.state {
            NoticeState::New => ago(&n.at),
            NoticeState::Pulled => "Pulled".into(),
            NoticeState::Skipped => "Skipped".into(),
        };
        inbox_card(format!("notice-{}", n.id))
            .when(!fresh, |d| d.opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(if strong { WARN } else { TEXT })).child(notice_label(n.kind)))
                    .child(div().flex_1())
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(when)),
            )
            .child(div().child(self.board.as_ref().map_or(n.text.clone(), |b| crate::proposals::plain_ids(b, &n.text))))
            .when(!source.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("From {source}"))))
            .when(fresh && strong, |d| {
                d.child(div().text_size(px(11.5)).text_color(c(WARN)).child(if can_pull {
                    "A contract your thread builds against changed. Pull it in; the thread can't be marked done until you do."
                } else {
                    "A contract this thread builds against changed. Its builder pulls it in before it can be marked done."
                }))
            })
            .when(fresh && can_skip, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(can_pull, |d| {
                            d.child(button(format!("notice-pull-{}", n.id), if busy { "Pulling…" } else { "Pull into thread" }, Kind::Primary, busy, cx.listener(move |s, _, _, cx| s.pull_notice(pull.clone(), cx))))
                        })
                        .when(!strong, |d| d.child(button(format!("notice-skip-{}", n.id), "Skip", Kind::Ghost, busy, cx.listener(move |s, _, _, cx| s.skip_notice(skip.clone(), cx))))),
                )
            })
            .test_support()
            .into_any_element()
    }

    pub(crate) fn render_spec_notice(&self, card: &ThreadCard, spec: &Spec, cx: &mut Context<Self>) -> AnyElement {
        let had = card.t3.as_ref().and_then(|t| t.spec_version).unwrap_or(0);
        let busy = self.pulling.contains(&format!("spec:{}", card.id));
        let cid = card.id.clone();
        let body = if had == 0 { "It started before the project had a shared spec.".to_string() } else { format!("It has version {had}.") };
        warn_card(format!("notice-spec-{}", card.id), format!("{}: the spec is now version {}", card.title, spec.version), body)
            .when(self.drives(card), |d| {
                d.child(div().flex().child(button(format!("spec-resend-{}", card.id), if busy { "Sending…" } else { "Send the new spec" }, Kind::Primary, busy, cx.listener(move |s, _, _, cx| s.resend_spec(cid.clone(), cx)))))
            })
            .test_support()
            .into_any_element()
    }

    pub(crate) fn render_same_files(&self, i: usize, card: &ThreadCard, other: &str, files: &[String]) -> AnyElement {
        warn_card(format!("notice-collision-{i}"), format!("{} and {other} change the same files", card.title), files.join(", ")).test_support().into_any_element()
    }

    fn render_fields(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.inputs.edit_title.read(cx).value().trim().to_string();
        let goal = self.inputs.edit_goal.read(cx).value().trim().to_string();
        let dirty = title != card.title || goal != card.goal;
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(block("Title", text_input("in-edit-title", &self.inputs.edit_title)))
            .child(block("Goal", text_area("in-edit-goal", &self.inputs.edit_goal)))
            .when(dirty, |d| d.child(div().flex().child(button("save-edits", "Save changes", Kind::Primary, title.is_empty(), cx.listener(|s, _, _, cx| s.save_edits(cx))))))
    }

    /// The model for new threads: chosen for each thread, unless the person picks one.
    pub(crate) fn model_line(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.picking_model;
        let row = |id: String, label: String, model: Option<crate::t3::Model>, cx: &mut Context<Self>| {
            menu_row(id, 6.)
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.model = model.clone();
                    s.picking_model = false;
                    cx.notify()
                }))
                .test_support()
        };
        let list = open.then(|| {
            let auto = row("model-opt-auto".into(), "Auto".into(), None, cx);
            let rows: Vec<_> = self.models.iter().enumerate().map(|(i, m)| row(format!("model-opt-{i}"), m.label.clone(), Some(m.clone()), cx)).collect();
            scroll_box("model-options", 220.).child(auto).children(rows).test_support()
        });
        let name = match self.picked_model() {
            Some(m) => m.label,
            None => "Auto".into(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().flex().gap(px(4.)).child("Model:").child(div().id("model-name").truncate().child(name).test_support()))
                    .when(!self.models.is_empty(), |d| {
                        d.child(link("pick-model", if open { "Close" } else { "Change" }, cx.listener(|s, _, _, cx| {
                            s.picking_model = !s.picking_model;
                            cx.notify()
                        })))
                    }),
            )
            .children(list)
    }

    /// What the person is doing with the thread right now: a new name, an ask, its summary, who builds it.
    fn render_card_form(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = card.id.clone();
        let col = div().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(10.)).bg(c(GROUND));
        let row = || div().flex().flex_wrap().items_center().gap(px(6.));
        let form = if self.editing {
            col.child(self.render_fields(card, cx))
        } else if self.asking.is_some() {
            col.child(self.render_ask_form(card, cx))
        } else if self.assigning {
            col.child(h_label("Who builds it?")).child(row().children(self.people().into_iter().map(|m| {
                let (cid, mid) = (id.clone(), m.id.clone());
                button(format!("assign-{}", m.id), m.name.clone(), Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.set_assignee(cid.clone(), Some(mid.clone()), cx)))
            }))).child(link("assign-cancel", "Cancel", cx.listener(|s, _, _, cx| {
                s.assigning = false;
                cx.notify()
            })))
        } else if self.nav.attaching {
            self.render_attach(col, cx)
        } else if self.finishing.as_deref() == Some(card.id.as_str()) {
            col.child(block("What got done?", text_input("in-summary", &self.inputs.summary))).children(self.render_finish_results(card, cx)).child(
                row()
                    .child(button("done-confirm", "Mark done", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.finish_card(id.clone(), cx))))
                    .child(button("done-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.finishing = None;
                        cx.notify()
                    }))),
            )
        } else if self.dropping {
            col.child(block("Why drop it?", text_input("in-reason", &self.inputs.reason))).child(
                row()
                    .child(button("drop-confirm", "Drop", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.close_card(id.clone(), CloseAs::Dropped, cx))))
                    .child(button("drop-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.dropping = false;
                        cx.notify()
                    }))),
            )
        } else if self.deleting.as_deref() == Some(card.id.as_str()) {
            col.child("Delete this thread for everyone?").child(
                row()
                    .child(button("delete-confirm", "Delete", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.delete_card(id.clone(), cx))))
                    .child(button("delete-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.deleting = None;
                        cx.notify()
                    }))),
            )
        } else {
            return None;
        };
        Some(form.into_any_element())
    }

    /// Threads this person already has in the engine, to put one of them behind this thread.
    fn render_attach(&self, col: Div, cx: &mut Context<Self>) -> Div {
        let query = self.inputs.search.read(cx).value().to_lowercase();
        let attached: Vec<String> = self.threads_on_board().into_iter().filter_map(|c| c.t3.map(|t| t.thread_id)).collect();
        let matches: Vec<_> = self.attachable_threads().into_iter().filter(|t| !attached.contains(&t.thread_id) && t.title.to_lowercase().contains(query.trim())).take(30).collect();
        let list = scroll_box("thread-list", 280.);
        let list = if matches.is_empty() {
            list.child(div().p(px(10.)).text_color(c(MUTED)).child("No threads match."))
        } else {
            list.children(matches.into_iter().enumerate().map(|(i, t)| {
                let (title, updated) = (t.title.clone(), ago(&t.updated_at));
                menu_row(format!("thread-{i}"), 7.)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex_none().text_size(px(12.)).text_color(c(MUTED)).child(updated))
                    .on_click(cx.listener(move |s, _, _, cx| s.attach(t.clone(), cx)))
                    .test_support()
            }))
        };
        col.child(block("Attach an existing thread", text_input("in-search", &self.inputs.search))).child(list).child(link("attach-cancel", "Cancel", cx.listener(|s, _, _, cx| {
            s.nav.attaching = false;
            cx.notify()
        })))
    }

    /// The panel of a thread: a teammate's summary, or the details of mine. A teammate's chat stays on their machine.
    pub(crate) fn render_card_panel(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Div {
        let mine = self.drives(card);
        let open = card.closed.is_none();
        let name = self.name_of(card.driver());
        let prs: Vec<PullRequest> = card.facts.iter().flat_map(|f| f.pull_requests.iter()).cloned().collect();
        let review = prs.iter().find(|p| p.state == PrState::Open).filter(|_| !mine).cloned();
        let form = self.render_card_form(card, cx);
        let main_action = form.is_none().then(|| {
            let id = card.id.clone();
            let to = card.driver().to_string();
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .when(mine && self.open_thread.is_none() && (open || card.t3.is_some()), |d| {
                    d.child(button("panel-open", if card.t3.is_some() { "Open" } else { "Start" }, Kind::Primary, false, cx.listener(move |s, _, _, cx| s.open_card(id.clone(), cx))))
                })
                .when_some(review, |d, pr| d.child(button("review-pr", format!("Review PR #{}", pr.number), Kind::Primary, false, cx.listener(move |s, _, _, cx| s.open_https(&pr.url, cx)))))
                .when(!mine && open, |d| d.child(button("leave-note", format!("Ask {name}"), Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_ask(Some(to.clone()), window, cx)))))
        });
        let gone = card.t3.as_ref().and_then(|t| self.imp.gone.get(&t.thread_id));
        let notices: Vec<AnyElement> = self.inbox_of(&card.id).iter().map(|n| self.render_notice(card, n, cx)).collect();
        let latest = latest_of(card).filter(|l| !l.trim().is_empty());
        let mut col = div()
            .child(self.pane_status(card))
            .when_some(gone, |d, g| d.child(div().id(SharedString::from(format!("card-gone-{}", card.id))).text_color(c(WARN)).child(if *g == "archived" { "The chat was archived." } else { "The chat was deleted." }).test_support()))
            .when(self.nav.card_menu, |d| d.child(div().id("card-menu").flex().flex_col().p(px(4.)).rounded(px(10.)).bg(c(GROUND)).children(self.card_rows(card, "", cx)).test_support()))
            .children(form)
            .children(main_action);
        if self.must_review(&card.id) {
            col = col.child(div().id("done-blocked").text_size(px(12.)).text_color(c(WARN)).child(crate::app::MUST_REVIEW_FIRST).test_support());
        }
        col = col
            .children(self.asks_on(&card.id).into_iter().map(|a| self.render_ask(a, "pane", cx)))
            .when_some(self.spec_behind(card), |d, spec| d.child(self.render_spec_notice(card, &spec, cx)))
            .children(self.collisions_for(&card.id).into_iter().enumerate().map(|(i, (other, files))| self.render_same_files(i, card, &other, &files)))
            .children(notices)
            .children(self.render_card_questions(card, cx))
            .when(!card.goal.is_empty() && !self.editing, |d| d.child(block("Goal", div().child(card.goal.clone()))))
            .when_some(card.closed.as_ref().and_then(|x| x.reason.clone()), |d, r| d.child(block("Why it was dropped", div().child(r))))
            .when_some(latest, |d, l| d.child(block(if mine { "Latest".to_string() } else { format!("Latest from {name}'s agent") }, div().id("panel-latest").child(l).test_support())))
            .when(!prs.is_empty(), |d| {
                d.child(block(
                    if prs.len() == 1 { "Pull request" } else { "Pull requests" },
                    div().flex().flex_col().gap(px(4.)).children(prs.into_iter().enumerate().map(|(i, pr)| {
                        let url = pr.url.clone();
                        div()
                            .id(SharedString::from(format!("pr-{i}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(div().min_w_0().truncate().child(format!("#{} {}", pr.number, pr.title.unwrap_or_default())))
                            .child(div().flex_none().text_size(px(12.)).text_color(c(MUTED)).child(pr_word(pr.state)))
                            .on_click(cx.listener(move |s, _, _, cx| s.open_https(&url, cx)))
                            .test_support()
                    })),
                ))
            });
        // An open thread has its Context list one click away in the title bar.
        if self.open_thread.is_none() {
            col = col.child(block("Context", self.context_list(card, cx)));
        }
        let toggle = link("card-details", if self.nav.details { "Hide details" } else { "Details" }, cx.listener(|s, _, _, cx| {
            s.nav.details = !s.nav.details;
            cx.notify()
        }));
        col = col.child(div().flex().child(toggle));
        if self.nav.details {
            col = col
                .child(block("Built by", div().id("assignee-row").child(if card.assignee_id.is_some() { name } else { format!("{name}, who made it") }).test_support()))
                .children(self.render_spec(card, cx))
                .children(self.render_scope_picker(card, cx))
                .children(self.render_endpoints(card, cx))
                .children(self.render_proposals(card, cx))
                .children(self.pane_history(&card.id, cx));
        }
        col
    }

    fn render_source_connect(&mut self, sc: SourceConnect, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let adapter = adapter_for(sc.source);
        let display = adapter.display_name();
        let scrim = div()
            .id("source-connect")
            .occlude()
            .absolute()
            .top(px(HEADER_H))
            .left_0()
            .right_0()
            .bottom_0()
            .bg(c(GROUND))
            .flex()
            .flex_col();
        let cancel = button(
            "source-connect-cancel",
            "Cancel",
            Kind::Ghost,
            false,
            cx.listener(|s, _, _, cx| s.cancel_source_connect(cx)),
        );
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(20.))
            .py(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .id("source-connect-title")
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if sc.stage == SourceConnectStage::Discovering {
                        format!("Connecting to {display}…")
                    } else {
                        format!("Sign in to {display}")
                    })
                    .test_support(),
            )
            .child(cancel);

        let body = if sc.stage == SourceConnectStage::Discovering {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(MUTED))
                .child(format!("Preparing {display} sign-in…"))
                .into_any_element()
        } else {
            let view = match self.web_view(window, cx) {
                Ok(view) => view.native.clone().into_any_element(),
                Err(e) => div().p(px(24.)).text_color(c(MUTED)).child(format!("Couldn't show sign-in view: {e}")).into_any_element(),
            };
            div().id("source-connect-view").flex_1().min_h_0().child(view).test_support().into_any_element()
        };
        scrim.child(header).child(body).test_support()
    }

    fn render_room_sign_in(&mut self, rs: RoomSignIn, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scrim = div()
            .id("room-signin-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(c(GROUND))
            .flex()
            .flex_col();
        let cancel = button(
            "room-signin-cancel",
            "Cancel",
            Kind::Ghost,
            false,
            cx.listener(|s, _, _, cx| s.cancel_room_sign_in(cx)),
        );
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(20.))
            .py(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .id("room-signin-title")
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Sign in with GitHub")
                    .test_support(),
            )
            .child(cancel);
        let body = if rs.stage == SourceConnectStage::Discovering {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(MUTED))
                .child("Opening GitHub sign in...")
                .into_any_element()
        } else {
            let view = match self.web_view(window, cx) {
                Ok(view) => view.native.clone().into_any_element(),
                Err(e) => div().p(px(24.)).text_color(c(MUTED)).child(format!("Couldn't show sign in view: {e}")).into_any_element(),
            };
            div().id("room-signin-view").flex_1().min_h_0().child(view).test_support().into_any_element()
        };
        scrim.child(header).child(body).test_support()
    }

    fn render_room_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let custom = self.room_settings_custom;
        let opt_row = |id: &'static str, title: &'static str, desc: &'static str, selected: bool, is_custom: bool| {
            div()
                .id(id)
                .flex()
                .items_start()
                .gap(px(10.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(if selected { c(TEXT) } else { c(LINE) })
                .bg(if selected { c(RAISED) } else { c(GROUND) })
                .cursor_pointer()
                .hover(|s| s.bg(c(RAISED)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.room_settings_custom = is_custom;
                    s.room_settings_error = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .mt(px(3.))
                        .size(px(12.))
                        .flex_none()
                        .rounded_full()
                        .border_1()
                        .border_color(if selected { c(TEXT) } else { c(MUTED) })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| d.child(div().size(px(6.)).rounded_full().bg(c(TEXT)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).child(title))
                        .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(desc)),
                )
                .test_support()
        };
        let status_summary = self.service_config.as_ref().map(|cfg| {
            let auth_word = if cfg.auth_required { "GitHub" } else { "Off" };
            let limits_word = if cfg.limits_enabled {
                let sw = if cfg.limits.max_stored_boards == 1 { "stored board" } else { "stored boards" };
                format!(
                    "{} {}, {} direct, {}",
                    cfg.limits.max_stored_boards,
                    sw,
                    cfg.limits.max_direct_boards,
                    human_size(cfg.limits.max_account_storage_bytes)
                )
            } else {
                "Off".to_string()
            };
            format!("Current room: {}. Sign in: {}. Limits: {}.", self.active_room_url(), auth_word, limits_word)
        });
        div()
            .id("room-settings-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0c0f99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| s.close_room_settings(cx)))
            .child(
                div()
                    .id("room-settings-modal")
                    .w(px(470.))
                    .p(px(22.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Room service"))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(MUTED))
                            .child("Choose where new boards are created. Boards you already joined keep using their own room."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(opt_row(
                                "room-opt-hosted",
                                "Hosted room",
                                "Default CollabCore room. Requires GitHub sign in and includes a free allowance.",
                                !custom,
                                false,
                            ))
                            .child(opt_row(
                                "room-opt-custom",
                                "Use our own room",
                                "Point the app at a room deployed on your own Cloudflare account. Sign in and limits are off by default.",
                                custom,
                                true,
                            )),
                    )
                    .when(custom, |d| {
                        d.child(block("Room address", text_input("in-room-url", &self.inputs.room_url)))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(MUTED))
                                    .child("Deploy your own room using docs/self-hosting.md, then paste its workers.dev or custom domain URL here."),
                            )
                    })
                    .when_some(status_summary, |d, line| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(7.))
                                .bg(c(GROUND))
                                .border_1()
                                .border_color(c(LINE))
                                .flex()
                                .items_start()
                                .gap(px(7.))
                                .text_size(px(11.5))
                                .text_color(c(MUTED))
                                .child(div().mt(px(4.)).flex_none().child(glyph(Shape::Dot, 7., c(TEXT))))
                                .child(div().flex_1().min_w_0().child(line)),
                        )
                    })
                    .when_some(self.room_settings_error.clone(), |d, err| {
                        d.child(
                            div()
                                .id("room-settings-error")
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(7.))
                                .bg(c(RAISED))
                                .border_1()
                                .border_color(c(TEXT))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .text_color(c(TEXT))
                                .child(glyph(Shape::Triangle, 9., c(TEXT)))
                                .child(err)
                                .test_support(),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button(
                                "room-settings-cancel",
                                "Cancel",
                                Kind::Ghost,
                                self.room_settings_busy,
                                cx.listener(|s, _, _, cx| s.close_room_settings(cx)),
                            ))
                            .child(button(
                                "save-room-settings",
                                if self.room_settings_busy { "Checking room..." } else { "Save room" },
                                Kind::Primary,
                                self.room_settings_busy || (custom && blank(&self.inputs.room_url, cx)),
                                cx.listener(|s, _, _, cx| s.save_room_settings(cx)),
                            )),
                    )
                    .test_support(),
            )
            .test_support()
    }

}
