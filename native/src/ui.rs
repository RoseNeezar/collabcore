// Screens: first run, then the board frame: header, rail, one of For you / Map / Lanes, and the selected thread's pane.
use crate::app::*;
use crate::board::*;
use crate::context_adapter::{MENU_SOURCES, McpSupport, adapter_for};
use crate::sharing::FetchAvailability;
use crate::webview::ThreadView;
use gpui_kit::TestSupportExt;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::{ActiveTheme, ElementExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;

pub(crate) const GROUND: u32 = 0x15171c;
pub(crate) const PANEL: u32 = 0x1b1e25;
pub(crate) const RAISED: u32 = 0x232732;
pub(crate) const LINE: u32 = 0x2e3340;
pub(crate) const TEXT: u32 = 0xeceae4;
pub(crate) const MUTED: u32 = 0x9aa1ae;
const DOT: u32 = 0x252933;
/// Warnings: shared files, must-review notices.
pub(crate) const WARN: u32 = 0xe0a458;
const HEADER_H: f32 = 40.;
const RAIL_W: f32 = 248.;

pub fn c(x: u32) -> Hsla {
    rgb(x).into()
}

fn member_color(m: Option<&Member>) -> Hsla {
    m.and_then(|m| u32::from_str_radix(m.color.trim_start_matches('#'), 16).ok()).map(c).unwrap_or(c(MUTED))
}

/// Dark initials on the light member colours; light ones on the darker colours older identities picked.
fn ink_on(bg: Hsla) -> Hsla {
    if bg.l > 0.55 { c(GROUND) } else { c(TEXT) }
}

fn mono(cx: &App) -> SharedString {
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

pub fn headline(n: usize) -> String {
    const WORDS: [&str; 10] = ["", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
    match n {
        0 => "Nothing needs you right now".into(),
        1 => "One thing needs you".into(),
        2..=9 => format!("{} things need you", WORDS[n]),
        _ => format!("{n} things need you"),
    }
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

fn status_ink(s: Status) -> Hsla {
    c(if matches!(s, Status::NotStarted | Status::Done | Status::Dropped) { MUTED } else { TEXT })
}

fn polygon(window: &mut Window, pts: &[Point<Pixels>], color: Hsla) {
    let mut p = PathBuilder::fill();
    p.add_polygon(pts, true);
    if let Ok(p) = p.build() {
        window.paint_path(p, color);
    }
}

fn stroke(window: &mut Window, pts: &[Point<Pixels>], width: Pixels, dash: Option<Pixels>, color: Hsla) {
    let mut p = PathBuilder::stroke(width);
    if let Some(d) = dash {
        p = p.dash_array(&[d, d]);
    }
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
                Shape::Check => stroke(window, &[point(o.x + s * 0.08, o.y + s * 0.55), point(o.x + s * 0.4, o.y + s * 0.85), point(o.x + s * 0.95, o.y + s * 0.18)], w, None, color),
                Shape::Dash => window.paint_quad(fill(Bounds::new(point(o.x, mid.y - w / 2.), size(s, w)), color)),
            }
        },
    )
    .size(px(d))
    .flex_none()
}

fn status_line(s: Status, mine: bool, text: f32, d: f32) -> Div {
    div().flex().items_center().gap(px(d * 0.9)).text_size(px(text)).text_color(status_ink(s)).child(glyph(shape_of(s), d, status_ink(s))).child(status_word(s, mine))
}

fn live_prs(card: &ThreadCard) -> Vec<PullRequest> {
    card.facts.iter().flat_map(|f| f.pull_requests.iter()).filter(|p| p.state != PrState::Closed).cloned().collect()
}

fn pr_word(s: PrState) -> &'static str {
    match s {
        PrState::Open => "open",
        PrState::Merged => "merged",
        PrState::Closed => "closed",
    }
}

fn pr_chip(card: &ThreadCard) -> Option<String> {
    match live_prs(card).as_slice() {
        [] => None,
        [p] => Some(format!("PR #{} {}", p.number, pr_word(p.state))),
        _ => progress_of(card),
    }
}

fn latest_of(card: &ThreadCard) -> Option<String> {
    card.facts.as_ref().and_then(|f| f.latest.as_ref()).map(|l| l.text.clone())
}

fn ring(color: Hsla) -> Vec<BoxShadow> {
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

fn say(text: String, mono: &SharedString, z: f32) -> Div {
    div().p(px(8. * z)).rounded(px(6. * z)).bg(c(GROUND)).font_family(mono.clone()).text_size(px(11.5 * z)).line_height(relative(1.5)).child(text)
}

pub(crate) fn chip(text: impl Into<SharedString>, z: f32) -> Div {
    div().flex_none().px(px(6. * z)).py(px(2. * z)).rounded(px(5. * z)).border_1().border_color(c(LINE)).text_size(px(11.5 * z)).text_color(c(MUTED)).child(text.into())
}

fn blank(input: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> bool {
    input.read(cx).value().trim().is_empty()
}

pub(crate) fn scroll_box(id: impl Into<SharedString>, max_h: f32) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).flex().flex_col().max_h(px(max_h)).overflow_y_scroll().border_1().border_color(c(LINE)).rounded(px(8.))
}

fn menu_row(id: impl Into<SharedString>, py: f32) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).px(px(10.)).py(px(py)).cursor_pointer().hover(|s| s.bg(c(RAISED)))
}

pub(crate) fn modal_card(title: &'static str, w: f32, pad: f32, gap: f32, title_size: f32) -> Div {
    div().w(px(w)).p(px(pad)).flex().flex_col().gap(px(gap)).bg(c(PANEL)).border_1().border_color(c(LINE)).rounded(px(12.)).shadow_lg().child(div().text_size(px(title_size)).font_weight(FontWeight::SEMIBOLD).child(title))
}

/// A small muted text action that brightens on hover.
fn link(id: &'static str, label: &'static str, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).cursor_pointer().text_size(px(11.5)).text_color(c(MUTED)).hover(|s| s.text_color(c(TEXT))).child(label).on_click(on_click).test_support()
}

pub(crate) fn text_input(id: &'static str, state: &Entity<gpui_kit::component::input::InputState>) -> AnyElement {
    div().id(id).w_full().child(Input::new(state)).test_support().into_any_element()
}

fn text_area(id: &'static str, state: &Entity<gpui_kit::component::input::TextareaState>) -> AnyElement {
    div().id(id).w_full().child(Textarea::new(state)).test_support().into_any_element()
}

fn avatar(m: Option<&Member>, size: f32) -> Div {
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

fn dots(zoom: f32, pan: Point<f32>) -> impl IntoElement {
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

/// The pane keeps the mock's width on a large window and gives some back to the centre on a small one.
fn pane_width(window_w: f32, mine: bool) -> f32 {
    let (full, least) = if mine { (456., 360.) } else { (400., 320.) };
    (window_w * 0.32).clamp(least, full)
}

// What For you lists, in this order.

#[derive(Clone, Copy, PartialEq)]
pub enum Group {
    NeedsYou,
    AssignedToYou,
    NeedsSomeone,
    Landing,
    InReview,
    Working,
    Idle,
}

impl Group {
    const ALL: [Group; 7] = [Group::NeedsYou, Group::AssignedToYou, Group::NeedsSomeone, Group::Landing, Group::InReview, Group::Working, Group::Idle];

    pub fn name(self) -> &'static str {
        match self {
            Group::NeedsYou => "Needs you",
            Group::AssignedToYou => "Assigned to you",
            Group::NeedsSomeone => "Needs someone",
            Group::Landing => "Landing",
            Group::InReview => "In review",
            Group::Working => "Working",
            Group::Idle => "Idle",
        }
    }

    fn shape(self) -> Shape {
        match self {
            Group::NeedsYou | Group::NeedsSomeone => Shape::Triangle,
            Group::Landing => Shape::Half,
            Group::InReview => Shape::Diamond,
            Group::Working | Group::AssignedToYou => Shape::Dot,
            Group::Idle => Shape::Ring,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Open,
    View,
    Finish,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::Open => "Open thread",
            Act::View => "View",
            Act::Finish => "Mark done",
        }
    }
}

pub struct Row {
    pub card: ThreadCard,
    pub reason: String,
    pub act: Act,
    /// Set on rows that are an open ask waiting on me.
    pub ask: Option<Ask>,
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

    fn long(self) -> &'static str {
        match self {
            Presence::You => "You",
            Presence::Here => "Here now",
            Presence::Away => "Away",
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

    /// One person's threads: open ones first, then in board order.
    pub fn threads_of(&self, id: &str) -> Vec<ThreadCard> {
        let mut cards: Vec<ThreadCard> = self.threads_on_board().into_iter().filter(|c| c.driver() == id).collect();
        cards.sort_by(|a, b| (a.closed.is_some(), a.y, a.x).partial_cmp(&(b.closed.is_some(), b.y, b.x)).unwrap_or(std::cmp::Ordering::Equal));
        cards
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

    pub fn asks_to(&self, member: &str) -> Vec<Ask> {
        self.open_asks(|a| a.to.as_deref() == Some(member))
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

    /// One entry as a sentence: about "this thread" in a card's history, naming the thread in Today.
    pub fn history_line(&self, e: &HistoryEntry, on_board: bool) -> String {
        let by = self.name_of(&e.by);
        let title = self.card(&e.card_id).map(|c| c.title).unwrap_or("a removed thread".into());
        let (this, it) = if on_board { (title.clone(), title.clone()) } else { ("this thread".to_string(), "it".to_string()) };
        let on = |s: String, prep: &str| if on_board { format!("{s} {prep}{title}") } else { s };
        match &e.event {
            HistoryEvent::Created => format!("{by} started {this}"),
            HistoryEvent::Linked => format!("{by} connected {it} to T3 Code"),
            HistoryEvent::Closed { as_: CloseAs::Done } => format!("{by} marked {it} done"),
            HistoryEvent::Closed { as_: CloseAs::Dropped } => format!("{by} dropped {it}"),
            HistoryEvent::Reopened => format!("{by} reopened {it}"),
            HistoryEvent::Goal => on(format!("{by} changed the goal"), "of "),
            HistoryEvent::Asked { to: Some(to) } if self.is_note(&e.by, Some(to), &e.card_id) => on(format!("{by} left {} a note", self.name_of(to)), "on "),
            HistoryEvent::Asked { to: Some(to) } => on(format!("{by} asked {} to review", self.name_of(to)), ""),
            HistoryEvent::Asked { to: None } => on(format!("{by} asked for a review"), "of "),
            HistoryEvent::Answered { as_, from, to } => {
                let note = self.is_note(from, to.as_deref(), &e.card_id);
                let from = self.name_of(from);
                let s = match (as_, note) {
                    (AskOutcome::Accepted, false) => format!("{by} accepted {from}'s ask"),
                    (AskOutcome::Accepted, true) => format!("{by} read {from}'s note"),
                    (AskOutcome::Dismissed, false) => format!("{by} passed on {from}'s ask"),
                    (AskOutcome::Dismissed, true) => format!("{by} dismissed {from}'s note"),
                    (AskOutcome::Withdrawn, false) => format!("{by} withdrew an ask"),
                    (AskOutcome::Withdrawn, true) => format!("{by} withdrew a note"),
                };
                on(s, "on ")
            }
            HistoryEvent::Pr { number, state: PrState::Merged } => on(format!("PR #{number} merged"), "on "),
            HistoryEvent::Pr { number, .. } => on(format!("{by}'s agent opened PR #{number}"), "for "),
            HistoryEvent::ContextAdded { label } => {
                if e.card_id.is_empty() {
                    format!("{by} added {label} to the board")
                } else {
                    format!("{by} added {label} to {this}")
                }
            }
            HistoryEvent::ContextRemoved { label } => {
                if e.card_id.is_empty() {
                    format!("{by} removed {label} from the board")
                } else {
                    format!("{by} removed {label} from {this}")
                }
            }
        }
    }

    /// A card's history, oldest first.
    pub fn history_of(&self, card_id: &str) -> Vec<HistoryEntry> {
        self.board.iter().flat_map(|b| b.history.iter()).filter(|e| e.card_id == card_id).cloned().collect()
    }

    /// Today's board history, newest first.
    pub fn today(&self) -> Vec<HistoryEntry> {
        let today = chrono::Local::now().date_naive();
        let local = |iso: &str| chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.with_timezone(&chrono::Local).date_naive());
        self.board.iter().flat_map(|b| b.history.iter().rev()).filter(|e| local(&e.at) == Some(today)).cloned().collect()
    }

    pub fn for_you(&self) -> Vec<(Group, Vec<Row>)> {
        let mut groups: Vec<(Group, Vec<Row>)> = Group::ALL.iter().map(|g| (*g, vec![])).collect();
        let asks = self.asks_for_me();
        let asked: Vec<String> = asks.iter().map(|a| a.card_id.clone()).collect();
        for ask in asks {
            if let Some(card) = self.card(&ask.card_id) {
                let reason = format!("{}, {}", self.ask_line(&ask), ago(&ask.at));
                groups[0].1.push(Row { card, reason, act: Act::View, ask: Some(ask) });
            }
        }
        for card in self.threads_on_board().into_iter().filter(|c| !asked.contains(&c.id)) {
            let mine = self.drives(&card);
            let owner = self.name_of(card.driver());
            let whose = if mine { "Yours".to_string() } else { owner.clone() };
            let look = if mine { Act::Open } else { Act::View };
            let assigned = mine && card.owner_id != self.my_id();
            let (group, reason, act) = match status_of(&card) {
                Status::NeedsSomeone if mine => (Group::NeedsYou, "Your agent is waiting on an answer".to_string(), Act::Open),
                Status::NotStarted if assigned => (Group::AssignedToYou, format!("{} assigned this to you", self.name_of(&card.owner_id)), Act::Open),
                Status::NeedsSomeone if self.presence(card.driver()) == Presence::Away => (Group::NeedsSomeone, format!("{owner} is away"), Act::View),
                Status::NeedsSomeone => (Group::NeedsSomeone, format!("{owner}'s agent is waiting on {owner}"), Act::View),
                Status::ReadyToFinish if mine => (Group::Landing, "Yours, every PR is merged".to_string(), Act::Finish),
                Status::ReadyToFinish => (Group::Landing, owner, Act::View),
                Status::InReview => (Group::InReview, whose, look),
                Status::Working => (Group::Working, whose, look),
                Status::Idle => (Group::Idle, whose, look),
                _ => continue,
            };
            groups[group as usize].1.push(Row { card, reason, act, ask: None });
        }
        let recency = |c: &ThreadCard| c.facts.as_ref().and_then(|f| f.latest.as_ref()).map(|l| l.at.clone()).unwrap_or(c.updated_at.clone());
        for (_, rows) in &mut groups {
            rows.sort_by_key(|r| (r.ask.is_none(), std::cmp::Reverse(r.ask.as_ref().map_or_else(|| recency(&r.card), |a| a.at.clone()))));
        }
        groups.retain(|g| !g.1.is_empty());
        groups
    }

    pub fn needs_you_count(&self) -> usize {
        self.for_you().iter().find(|g| g.0 == Group::NeedsYou).map_or(0, |g| g.1.len())
    }
}

impl Render for CollabCore {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_edit_load {
            self.load_edit(window, cx);
        }
        if let Some((placeholder, url_val, title_val)) = self.pending_form_prefill.take() {
            self.inputs.context_url.update(cx, |s, cx| {
                s.set_placeholder(placeholder, window, cx);
                s.set_value(url_val, window, cx);
                s.focus(window, cx);
            });
            self.inputs.context_title.update(cx, |s, cx| {
                s.set_placeholder("Title (defaults from link)".to_string(), window, cx);
                s.set_value(title_val, window, cx);
            });
        }
        if self.pending_clear_board_input {
            self.pending_clear_board_input = false;
            self.inputs.board.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if let Some(placeholder) = self.pending_picker_focus.take() {
            self.inputs.context_search.update(cx, |s, cx| {
                s.set_placeholder(placeholder, window, cx);
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        }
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
            .when(self.dialog.is_some(), |d| d.child(self.render_dialog(cx)))
            .when_some(self.context_menu.clone(), |d, menu| d.child(self.render_context_menu(menu, window, cx)))
            .when_some(self.context_picker.clone(), |d, picker| d.child(self.render_context_picker(picker, cx)))
            .when_some(self.context_form.clone(), |d, form| d.child(self.render_context_form(form, cx)))
            .when_some(self.source_connect.clone(), |d, sc| d.child(self.render_source_connect(sc, window, cx)))
            .when_some(self.room_sign_in.clone(), |d, rs| d.child(self.render_room_sign_in(rs, window, cx)))
            .when(self.room_settings_open, |d| d.child(self.render_room_settings(cx)))
            .when(self.imp.open, |d| d.child(self.render_import(cx)))
            .when(self.connection.connecting(), |d| d.child(self.render_connect(window, cx)))
            .when_some(self.toast.clone(), |d, (text, _)| {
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
                    .child(div().text_color(c(MUTED)).child("Share what your agents are working on with your team. Your chats stay on your machine."))
                    .child(block("Your name", text_input("in-name", &self.inputs.name)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(button("continue", "Continue", Kind::Primary, blank(&self.inputs.name, cx), cx.listener(|s, _, _, cx| s.submit_name(cx))))
                            .child(button(
                                "open-room-settings",
                                "Use our own room",
                                Kind::Ghost,
                                false,
                                cx.listener(|s, _, window, cx| s.open_room_settings(window, cx)),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_sharing_choice(
        &self,
        id_prefix: &'static str,
        mode: SharingMode,
        selected: bool,
        on_pick: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("{id_prefix}-{}", mode.as_str())))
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
            .on_click(cx.listener(move |s, _, _, cx| on_pick(s, cx)))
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
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).child(mode.label()))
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
                "Saved boards",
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

    fn render_direct_lookup_picker(
        &self,
        id_prefix: &'static str,
        choice: DirectLookupChoice,
        on_pick: impl Fn(&mut Self, DirectLookupChoice, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = [
            (DirectLookupChoice::Default, "default", "Use the default lookup server"),
            (DirectLookupChoice::Custom, "custom", "Use our own"),
            (DirectLookupChoice::None, "none", "None, same network only"),
        ];
        div()
            .id(SharedString::from(format!("{id_prefix}-box")))
            .mt(px(4.))
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(LINE))
            .bg(c(GROUND))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).child("Address lookup for Direct sharing"))
            .children(options.into_iter().map(|(opt, slug, label)| {
                let selected = choice == opt;
                let on_pick = on_pick.clone();
                div()
                    .id(SharedString::from(format!("{id_prefix}-{slug}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if selected { c(TEXT) } else { c(LINE) })
                    .bg(if selected { c(RAISED) } else { c(PANEL) })
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)))
                    .on_click(cx.listener(move |s, _, _, cx| on_pick(s, opt, cx)))
                    .child(
                        div()
                            .size(px(11.))
                            .flex_none()
                            .rounded_full()
                            .border_1()
                            .border_color(if selected { c(TEXT) } else { c(MUTED) })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |d| d.child(div().size(px(5.)).rounded_full().bg(c(TEXT)))),
                    )
                    .child(div().text_size(px(12.)).text_color(c(TEXT)).child(label))
                    .test_support()
            }))
            .when(choice == DirectLookupChoice::Custom, |d| {
                d.child(
                    div()
                        .mt(px(2.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(11.)).text_color(c(MUTED)).child("Lookup server (host:port)"))
                        .child(text_input("in-direct-lookup", &self.inputs.direct_lookup_server)),
                )
            })
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(c(MUTED))
                    .child("Used only to find your network address. No board or file content ever goes there."),
            )
            .test_support()
            .into_any_element()
    }

    fn render_pick(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let stored_enabled = self.stored_mode_enabled();
        let mode_choices: Vec<SharingMode> =
            [SharingMode::None, SharingMode::Direct, SharingMode::Stored].into_iter().filter(|m| *m != SharingMode::Stored || stored_enabled).collect();
        let auth_req = self.auth_required();
        let session = self.current_session().cloned();
        let needs_sign_in_to_create = auth_req && session.is_none();
        let usage_text = if let (Some(usage), Some(cfg)) = (&self.account_usage, &self.service_config) {
            if cfg.limits_enabled {
                Some(format!(
                    "{} of {} stored boards, {} of {} direct boards, {} of {} stored",
                    usage.stored_boards,
                    cfg.limits.max_stored_boards,
                    usage.direct_boards,
                    cfg.limits.max_direct_boards,
                    human_size(usage.storage_bytes),
                    human_size(cfg.limits.max_account_storage_bytes),
                ))
            } else {
                None
            }
        } else {
            None
        };
        let room_label = if self.is_using_custom_room() {
            format!("Own room: {}", self.active_room_url())
        } else {
            "Hosted room".to_string()
        };
        div()
            .id("pick-screen")
            .size_full()
            .relative()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .py(px(28.))
            .child(dots(1., point(0., 0.)))
            .children(self.render_import_offer(cx))
            .child(
                modal_card("Pick a board", 480., 22., 12., 18.)
                    .flex_none()
                    .my_auto()
                    .children(self.render_saved_boards_block(cx))
                    .when(auth_req, |d| {
                        let card = match session {
                            Some(sess) => div()
                                .id("account-status-card")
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
                                        .justify_between()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(7.))
                                                .min_w_0()
                                                .child(glyph(Shape::Dot, 8., c(TEXT)))
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(c(TEXT))
                                                        .truncate()
                                                        .child(format!("Signed in as {} (@{})", sess.account.name, sess.account.login)),
                                                ),
                                        )
                                        .child(button(
                                            "sign-out-btn",
                                            "Sign out",
                                            Kind::Ghost,
                                            false,
                                            cx.listener(|s, _, _, cx| s.sign_out_room(cx)),
                                        )),
                                )
                                .when_some(usage_text.clone(), |d, line| {
                                    d.child(div().id("account-usage-line").text_size(px(11.5)).text_color(c(MUTED)).child(line).test_support())
                                })
                                .test_support(),
                            None => div()
                                .id("account-status-card")
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(8.))
                                .bg(c(GROUND))
                                .border_1()
                                .border_color(c(LINE))
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT))
                                        .child(glyph(Shape::Ring, 8., c(TEXT)))
                                        .child("Not signed in"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(c(MUTED))
                                        .child("Sign in to create a board on this room. Joining with a link works without signing in."),
                                )
                                .child(div().flex().child(button(
                                    "sign-in-btn",
                                    "Sign in with GitHub",
                                    Kind::Primary,
                                    self.room_sign_in.is_some(),
                                    cx.listener(|s, _, window, cx| s.start_room_sign_in(window, cx)),
                                )))
                                .test_support(),
                        };
                        d.child(card)
                    })
                    .when_some(self.limit_notice.as_ref(), |d, notice| d.child(self.render_limit_notice(notice, cx)))
                    .child(block("Board name", text_input("in-board", &self.inputs.board)))
                    .child(block(
                        "Content sharing",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .children(mode_choices.into_iter().map(|m| {
                                self.render_sharing_choice(
                                    "sharing-opt",
                                    m,
                                    self.create_sharing_mode == m,
                                    move |s, cx| {
                                        s.create_sharing_mode = m;
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }))
                            .when(self.create_sharing_mode == SharingMode::Direct, |d| {
                                d.child(self.render_direct_lookup_picker(
                                    "direct-lookup-opt",
                                    self.create_direct_lookup,
                                    |s, opt, cx| {
                                        s.create_direct_lookup = opt;
                                        cx.notify();
                                    },
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(MUTED))
                                    .child("You can turn sharing on later, but you can't switch modes once set."),
                            ),
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(button(
                                "create-board",
                                "Create a board",
                                Kind::Primary,
                                blank(&self.inputs.board, cx) || self.busy || needs_sign_in_to_create,
                                cx.listener(|s, _, _, cx| s.create_board(cx)),
                            ))
                            .child(button("import-open", "Import from T3 Code", Kind::Secondary, self.busy || self.imp.run.is_some(), cx.listener(|s, _, window, cx| s.open_import(window, cx)))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_color(c(MUTED))
                            .text_size(px(12.5))
                            .child(div().flex_1().h(px(1.)).bg(c(LINE)))
                            .child("or")
                            .child(div().flex_1().h(px(1.)).bg(c(LINE))),
                    )
                    .child(block("Link from a teammate", text_input("in-link", &self.inputs.link)))
                    .child(div().flex().child(button(
                        "join-board",
                        "Join with a link",
                        Kind::Secondary,
                        blank(&self.inputs.link, cx) || self.busy,
                        cx.listener(|s, _, _, cx| s.join_board(cx)),
                    )))
                    .child(
                        div()
                            .pt(px(6.))
                            .border_t_1()
                            .border_color(c(LINE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(room_label))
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
    }

    /// The window's title bar: AppKit draws the traffic lights over its left end, and pressing anywhere else moves the window.
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on_board = self.board.is_some();
        let room_btn_label = if self.is_using_custom_room() { "Own room" } else { "Room" };
        div()
            .id("header")
            .flex_none()
            .h(px(HEADER_H))
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.))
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
            .child(div().w(px(52.)))
            .child(div().flex().items_center().text_color(c(MUTED)).font_weight(FontWeight::MEDIUM).child("CollabCore").child(crate::update::version_label()))
            .child(
                div()
                    .id("header-actions")
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .min_w(px(52.))
                    .children(self.render_update_control(cx))
                    .when(on_board, |d| {
                        d.child(div().id("here-now").text_size(px(12.)).text_color(c(MUTED)).child(self.here_now()).test_support())
                            .child(button(
                                "switch-boards",
                                "Boards",
                                Kind::Ghost,
                                false,
                                cx.listener(|s, _, _, cx| s.leave_current_room(cx)),
                            ))
                            .child(button(
                                "share-link",
                                if self.copied { "Link copied" } else { "Copy invite link" },
                                Kind::Secondary,
                                false,
                                cx.listener(|s, _, _, cx| s.copy_link(cx)),
                            ))
                    })
                    .child(button(
                        "room-settings-btn",
                        room_btn_label,
                        Kind::Ghost,
                        false,
                        cx.listener(|s, _, window, cx| s.open_room_settings(window, cx)),
                    )),
            )
    }

    fn render_board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let card = self.selected.clone().and_then(|id| self.card(&id));
        let vp = window.viewport_size();
        let pane_w = card.as_ref().map(|card| pane_width(f32::from(vp.width), self.drives(card)));
        let centre = match self.view {
            BoardView::ForYou => self.render_for_you(cx).into_any_element(),
            BoardView::Lanes => self.render_lanes(cx).into_any_element(),
            BoardView::Context => self.render_context_view(cx).into_any_element(),
            BoardView::Decisions => self.render_decisions(cx),
            BoardView::Screens => self.render_screens(cx),
            BoardView::Questions => self.render_questions(cx),
            BoardView::Map => {
                let canvas = size(vp.width - px(RAIL_W + pane_w.unwrap_or(0.)), vp.height - px(HEADER_H));
                if self.fit_if_needed(vp, Bounds::new(point(px(0.), px(0.)), canvas)) {
                    cx.notify();
                }
                if self.center_selected && card.is_some() {
                    self.center_on_selected(canvas);
                }
                self.render_canvas(cx).into_any_element()
            }
        };
        let pane = match card.zip(pane_w) {
            Some((card, w)) if self.drives(&card) => Some(self.render_own_pane(card, px(w), window, cx).into_any_element()),
            Some((card, w)) => Some(self.render_team_pane(card, px(w), cx).into_any_element()),
            None if self.view == BoardView::ForYou => Some(self.render_today(px(pane_width(f32::from(vp.width), false)), cx)),
            None => None,
        };
        let offline_banner = (!self.live).then(|| {
            let queued = self.pending_ops.len();
            let msg = if queued == 0 {
                "Offline. Reconnecting in the background. Edits you make here will sync when you're back.".to_string()
            } else {
                format!(
                    "Offline. {queued} change{} queued and will sync when you're back.",
                    if queued == 1 { "" } else { "s" }
                )
            };
            div()
                .id("offline-banner")
                .flex_none()
                .px(px(14.))
                .py(px(8.))
                .bg(c(PANEL))
                .border_b_1()
                .border_color(c(LINE))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(c(TEXT))
                .child(glyph(Shape::Ring, 9., c(TEXT)))
                .child(msg)
                .test_support()
        });
        let expiry_banner = self.board_expiry.as_ref().filter(|e| e.warning).map(|exp| {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let left_ms = exp.expires_at.saturating_sub(now_ms);
            let left_days = (left_ms + 86_399_999) / 86_400_000;
            let when = if left_ms < 86_400_000 {
                "less than a day".to_string()
            } else if left_days == 1 {
                "1 day".to_string()
            } else {
                format!("{left_days} days")
            };
            div()
                .id("expiry-banner")
                .flex_none()
                .px(px(14.))
                .py(px(8.))
                .bg(c(PANEL))
                .border_b_1()
                .border_color(c(LINE))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(c(TEXT))
                        .child(glyph(Shape::Triangle, 9., c(TEXT)))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Inactive board:"))
                        .child(format!(
                            "This board and its stored files will be removed in {when} unless there is activity."
                        )),
                )
                .child(button(
                    "expiry-keep-active",
                    "Keep active",
                    Kind::Secondary,
                    false,
                    cx.listener(|s, _, _, cx| s.keep_board_active(cx)),
                ))
                .test_support()
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(offline_banner)
            .children(expiry_banner)
            .child(div().flex_1().min_h_0().flex().child(self.render_rail(cx)).child(centre).children(pane))
            .into_any_element()
    }

    /// Time on the left in mono, as in the mock, then the sentence.
    fn history_rows(&self, entries: &[HistoryEntry], on_board: bool, cx: &App) -> Vec<AnyElement> {
        let mono = mono(cx);
        entries
            .iter()
            .map(|e| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().w(px(44.)).flex_none().font_family(mono.clone()).text_size(px(11.5)).line_height(px(18.)).text_color(c(MUTED)).child(clock(&e.at)))
                    .child(div().flex_1().min_w_0().line_height(px(18.)).child(self.history_line(e, on_board)))
                    .into_any_element()
            })
            .collect()
    }

    fn render_today(&self, width: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let today = self.today();
        let empty = today.is_empty();
        div()
            .id("today")
            .w(width)
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(c(LINE))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Today"))
            .when(empty, |d| d.child(div().text_color(c(MUTED)).child("Nothing has happened on the board yet today.")))
            .children(self.history_rows(&today, true, cx))
            .test_support()
            .into_any_element()
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.board.as_ref().map(|b| b.name.clone()).unwrap_or_default();
        let n = self.threads_on_board().len();
        let status_row = if self.live {
            div()
                .id("rail-status")
                .mt(px(2.))
                .text_size(px(12.))
                .text_color(c(MUTED))
                .child(format!("{n} thread{} on this board", if n == 1 { "" } else { "s" }))
                .test_support()
        } else {
            let queued = self.pending_ops.len();
            let word = if queued == 0 {
                "Offline".to_string()
            } else {
                format!("Offline, {queued} queued")
            };
            div()
                .id("rail-status")
                .mt(px(3.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c(TEXT))
                .child(glyph(Shape::Ring, 8., c(TEXT)))
                .child(word)
                .test_support()
        };
        let shared_ctx = self.board.as_ref().map(|b| b.board_contexts().len()).unwrap_or(0);
        let nav = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(self.nav_item(BoardView::Map, "view-map", "Map", 0, 0, cx))
            .child(self.nav_item(BoardView::Lanes, "view-lanes", "Lanes", 0, 0, cx))
            .child(self.nav_item(BoardView::ForYou, "view-for-you", "For you", self.needs_you_count(), 0, cx))
            .child(self.nav_item(BoardView::Context, "view-context", "Context", 0, shared_ctx, cx))
            .child(self.nav_item(BoardView::Screens, "view-screens", "Screens", 0, self.screen_frames().len(), cx))
            .child(self.nav_item(BoardView::Questions, "view-questions", "Questions", 0, self.board.as_ref().map_or(0, crate::ledger::open_count), cx))
            .child(self.nav_item(BoardView::Decisions, "view-decisions", "Decisions", 0, self.board.as_ref().map_or(0, |b| b.decisions.len()), cx));
        let people: Vec<AnyElement> = self.people().iter().map(|m| self.rail_person(m, cx)).collect();
        div()
            .id("rail")
            .w(px(RAIL_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            .px(px(12.))
            .py(px(16.))
            .border_r_1()
            .border_color(c(LINE))
            .child(
                div()
                    .px(px(10.))
                    .child(div().id("board-name").text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).truncate().child(name).test_support())
                    .child(status_row)
                    .child(self.render_board_project(cx))
                    .children(self.render_import_sync(cx)),
            )
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(h_label("People").px(px(10.)))
                    .child(div().id("people").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(10.)).children(people))
                    // Anyone but the lead may leave; their open questions go to the lead.
                    .children((self.live && self.board.is_some() && !self.is_board_owner()).then(|| {
                        button("leave-board", "Leave this board", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.leave_board(cx))).into_any_element()
                    })),
            )
            .child(self.render_t3_status(cx))
    }

    fn nav_item(&self, view: BoardView, id: &'static str, label: &'static str, badge: usize, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.view == view;
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .h(px(32.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_color(c(if on { TEXT } else { MUTED }))
            .when(on, |d| d.bg(c(RAISED)))
            .when(!on, |d| d.hover(|s| s.text_color(c(TEXT))))
            .child(label)
            .when(badge > 0, |d| d.child(div().px(px(7.)).rounded(px(9.)).bg(c(TEXT)).text_color(c(GROUND)).text_size(px(11.5)).font_weight(FontWeight::BOLD).child(badge.to_string())))
            .when(badge == 0 && count > 0, |d| d.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(count.to_string())))
            .on_click(cx.listener(move |s, _, _, cx| s.set_view(view, cx)))
            .test_support()
    }

    fn rail_person(&self, m: &Member, cx: &mut Context<Self>) -> AnyElement {
        let threads = self.threads_of(&m.id);
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(10.))
                    .child(avatar(Some(m), 20.))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(m.name.clone()))
                    .when(self.board.as_ref().and_then(|b| b.owner_id.as_deref()) == Some(m.id.as_str()), |d| {
                        d.child(div().id(SharedString::from(format!("board-owner-{}", m.id))).flex_none().text_size(px(11.5)).text_color(c(MUTED)).child("owner").test_support())
                    })
                    .child(div().flex_none().text_size(px(11.5)).text_color(c(MUTED)).child(self.presence(&m.id).short())),
            )
            .when(self.is_board_owner() && m.id != self.my_id(), |d| {
                let id = m.id.clone();
                d.child(
                    div()
                        .id(SharedString::from(format!("reset-identity-{}", m.id)))
                        .pl(px(38.))
                        .pr(px(10.))
                        .text_size(px(11.5))
                        .text_color(c(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(c(TEXT)))
                        .child("Reset identity")
                        .on_click(cx.listener(move |s, _, _, cx| s.reset_member_identity(id.clone(), cx)))
                        .test_support(),
                )
            })
            .children(threads.into_iter().map(|card| {
                let status = status_of(&card);
                let selected = self.selected.as_ref() == Some(&card.id);
                let id = card.id.clone();
                div()
                    .id(SharedString::from(format!("rail-{}", card.id)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .pl(px(38.))
                    .pr(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(c(RAISED)))
                    .when(!selected, |d| d.hover(|s| s.bg(c(PANEL))))
                    .child(glyph(shape_of(status), 9., status_ink(status)))
                    .child(div().min_w_0().truncate().when(card.closed.is_some(), |d| d.text_color(c(MUTED))).child(card.title.clone()))
                    .on_click(cx.listener(move |s, _, window, cx| s.select(Some(id.clone()), Some(window), cx)))
                    .test_support()
            }))
            .into_any_element()
    }

    fn render_t3_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let col = div().id("t3-status").flex().flex_col().gap(px(8.)).px(px(10.)).text_size(px(12.)).text_color(c(MUTED));
        let line = |shape, ink, text: String| div().flex().items_start().gap(px(8.)).child(div().flex_none().pt(px(4.)).child(glyph(shape, 9., ink))).child(div().id("t3-line").child(text).test_support());
        let act = |id: &'static str, label: &'static str, f: fn(&mut CollabCore, &mut Window, &mut Context<CollabCore>)| {
            div().flex().child(button(id, label, Kind::Secondary, false, cx.listener(move |s, _, window, cx| f(s, window, cx))))
        };
        match &self.connection {
            Connection::Connected { can_launch: true } => col.child(line(Shape::Dot, c(TEXT), "Your T3 Code is connected".into())),
            Connection::Connected { can_launch: false } => col
                .child(line(Shape::Dot, c(TEXT), "Connected, read only. Reconnect with a higher level to launch threads.".into()))
                .child(act("t3-reconnect", "Reconnect", |s, window, cx| s.connect_t3(window, cx))),
            Connection::Checking => col.child(line(Shape::Ring, c(MUTED), "Checking T3 Code…".into())),
            Connection::Disconnected => col
                .child(line(Shape::Ring, c(MUTED), "Your T3 Code is not connected".into()))
                .child(act("t3-connect", "Connect", |s, window, cx| s.connect_t3(window, cx))),
            Connection::NeedsLink { .. } | Connection::Pairing | Connection::AwaitingApproval => col.child(line(Shape::Ring, c(MUTED), "Connecting to T3 Code…".into())),
            Connection::Failed { reason } => col
                .child(line(Shape::Ring, c(MUTED), reason.clone()))
                .child(act("t3-retry", "Try again", |s, _, cx| s.retry_t3(cx))),
        }
    }

    /// The one web view, made on first use; the connect screen and the own-thread pane share it.
    pub fn web_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<&mut ThreadView, String> {
        if self.thread_view.is_none() {
            let view = ThreadView::new(&self.cfg.t3_origin, &self.cfg.data_dir, window, cx).map_err(|e| e.to_string())?;
            view.native.set_background(c(GROUND), cx);
            self.thread_view = Some(view);
        }
        self.thread_view.as_mut().ok_or_else(|| "no web view".into())
    }

    /// The connect screen: a link from T3 Code signs CollabCore's web view in, then T3 Code's own approval page asks
    /// what CollabCore may do. Covers everything under the title bar.
    fn render_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scrim = div().id("connect").occlude().absolute().top(px(HEADER_H)).left_0().right_0().bottom_0().bg(c(GROUND)).flex().flex_col();
        let cancel = button("connect-cancel", "Cancel", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.cancel_connect(cx)));
        if self.connection == Connection::AwaitingApproval {
            let view = match self.web_view(window, cx) {
                Ok(view) => view.native.clone().into_any_element(),
                Err(e) => div().p(px(24.)).text_color(c(MUTED)).child(format!("Couldn't show T3 Code here: {e}")).into_any_element(),
            };
            return scrim
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(20.))
                        .py(px(12.))
                        .border_b_1()
                        .border_color(c(LINE))
                        .child(div().id("connect-title").text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Choose what CollabCore may do, then approve.").test_support())
                        .child(cancel),
                )
                .child(div().id("connect-view").flex_1().min_h_0().child(view).test_support());
        }
        let pairing = self.connection == Connection::Pairing;
        let error = match &self.connection {
            Connection::NeedsLink { error } => error.clone(),
            _ => None,
        };
        let empty = blank(&self.inputs.t3_link, cx);
        scrim.items_center().justify_center().child(dots(1., point(0., 0.))).child(
            modal_card("Connect your T3 Code", 460., 24., 14., 20.)
                .child(div().text_color(c(MUTED)).child("In T3 Code, open Settings → Sharing & access → Authorized clients → Create link. Then paste the link here."))
                .child(text_input("in-t3-link", &self.inputs.t3_link))
                .when_some(error, |d, e| d.child(div().id("connect-error").text_color(c(TEXT)).child(e).test_support()))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("t3-link-connect", if pairing { "Connecting…" } else { "Connect" }, Kind::Primary, empty || pairing, cx.listener(|s, _, window, cx| s.submit_link(window, cx))))
                        .child(cancel),
                ),
        )
    }

    fn render_for_you(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.for_you();
        let needs = groups.iter().find(|g| g.0 == Group::NeedsYou).map_or(0, |g| g.1.len());
        let mono = mono(cx);
        let empty = groups.is_empty().then(|| {
            let any = !self.threads_on_board().is_empty();
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.))
                .child(div().text_color(c(MUTED)).child(if any { "Nothing is moving on the board right now." } else { "No threads on this board yet." }))
                .child(button("new-thread-empty", "New thread", Kind::Primary, false, cx.listener(|s, _, window, cx| s.open_dialog(None, window, cx))))
        });
        let groups: Vec<AnyElement> = groups.into_iter().map(|(g, rows)| self.render_group(g, rows, &mono, cx)).collect();
        div().id("for-you").flex_1().min_w_0().h_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .gap(px(28.))
                .px(px(40.))
                .py(px(28.))
                .child(div().id("headline").text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.25)).child(headline(needs)).test_support())
                .children(empty)
                .children(groups),
        )
        .test_support()
    }

    fn render_group(&self, g: Group, rows: Vec<Row>, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let n = rows.len();
        div()
            .id(SharedString::from(format!("group-{}", g.name().to_lowercase().replace(' ', "-"))))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pb(px(8.))
                    .child(glyph(g.shape(), 9., c(TEXT)))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(g.name()))
                    .child(div().text_color(c(MUTED)).child(n.to_string())),
            )
            .children(rows.into_iter().map(|row| {
                let who = row.ask.as_ref().map_or(&row.card.owner_id, |a| &a.from);
                let owner = self.member(who);
                let (id, act) = (row.card.id.clone(), row.act);
                let open = id.clone();
                let kind = if g == Group::NeedsYou { Kind::Primary } else { Kind::Secondary };
                let row_id = row.ask.as_ref().map_or(format!("fy-{id}"), |a| format!("fy-ask-{}", a.id));
                let note = row.ask.as_ref().map(|a| a.note.clone()).filter(|n| !n.is_empty());
                let answer = row.ask.as_ref().map(|ask| {
                    let (accept, dismiss) = self.ask_answer_buttons("fy", ask, cx);
                    div().flex_none().flex().gap(px(8.)).child(accept).child(dismiss)
                });
                div()
                    .id(SharedString::from(row_id))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(c(LINE))
                    .child(avatar(owner, 20.))
                    .child(
                        div()
                            .id(SharedString::from(format!("fy-open-{id}")))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(5.))
                                    .min_w_0()
                                    .child(div().flex_shrink_0().max_w(relative(0.7)).truncate().font_weight(FontWeight::SEMIBOLD).child(row.card.title.clone()))
                                    .child(div().flex_1().min_w_0().truncate().text_color(c(MUTED)).child(row.reason.clone())),
                            )
                            .when_some(note, |d, n| d.child(div().py(px(2.)).child(n)))
                            .when_some(latest_of(&row.card), |d, l| d.child(div().truncate().font_family(mono.clone()).text_size(px(11.5)).line_height(relative(1.5)).text_color(c(MUTED)).child(l)))
                            .on_click(cx.listener(move |s, _, window, cx| s.select(Some(open.clone()), Some(window), cx))),
                    )
                    .when_some(pr_chip(&row.card), |d, t| d.child(chip(t, 1.)))
                    .when(self.new_notices(&row.card.id) > 0, |d| {
                        let strong = self.must_review(&row.card.id);
                        d.child(
                            div()
                                .id(SharedString::from(format!("fy-notices-{}", row.card.id)))
                                .child(chip(format!("{} new{}", self.new_notices(&row.card.id), if strong { ", must review" } else { "" }), 1.).when(strong, |c2| c2.border_color(c(WARN)).text_color(c(WARN))))
                                .test_support(),
                        )
                    })
                    .map(|d| match answer {
                        Some(answer) => d.child(answer),
                        None => d.child(button(
                            format!("fy-act-{id}"),
                            act.label(),
                            kind,
                            false,
                            cx.listener(move |s, _, window, cx| match act {
                                Act::Finish => {
                                    s.select(Some(id.clone()), Some(window), cx);
                                    s.start_finish(id.clone(), window, cx)
                                }
                                Act::Open | Act::View => s.select(Some(id.clone()), Some(window), cx),
                            }),
                        )),
                    })
                    .test_support()
            }))
            .test_support()
            .into_any_element()
    }

    fn render_lanes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = mono(cx);
        let lanes: Vec<AnyElement> = self.people().into_iter().map(|m| self.render_lane(m, &mono, cx)).collect();
        div().id("lanes").flex_1().min_w_0().h_full().overflow_scroll().child(div().flex().items_start().gap(px(12.)).p(px(16.)).children(lanes)).test_support()
    }

    fn render_lane(&self, m: Member, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let cards = self.threads_of(&m.id);
        let none = cards.is_empty();
        let cards: Vec<AnyElement> = cards.into_iter().map(|card| self.render_lane_card(card, mono, cx)).collect();
        div()
            .id(SharedString::from(format!("lane-{}", m.id)))
            .flex_1()
            .min_w(px(180.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(2.))
                    .pb(px(8.))
                    .border_b_2()
                    .border_color(member_color(Some(&m)))
                    .child(div().flex().items_center().gap(px(8.)).child(avatar(Some(&m), 20.)).child(div().min_w_0().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(m.name.clone())))
                    .child(div().text_size(px(12.)).text_color(c(MUTED)).child(self.presence(&m.id).long())),
            )
            .children(self.asks_to(&m.id).into_iter().map(|ask| self.render_ask(ask, "slot", cx)))
            .children(cards)
            .when(none, |d| d.child(div().px(px(2.)).text_size(px(12.)).text_color(c(MUTED)).child("No threads yet.")))
            .test_support()
            .into_any_element()
    }

    fn ask_answer_buttons(&self, prefix: &'static str, ask: &Ask, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let (yes, no) = self.ask_answers(ask);
        let (accept, dismiss) = (ask.id.clone(), ask.id.clone());
        (
            button(format!("{prefix}-accept-{}", ask.id), yes, Kind::Primary, false, cx.listener(move |s, _, window, cx| s.resolve_ask(accept.clone(), AskOutcome::Accepted, window, cx))),
            button(format!("{prefix}-dismiss-{}", ask.id), no, Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.resolve_ask(dismiss.clone(), AskOutcome::Dismissed, window, cx))),
        )
    }

    /// An open ask in a dashed outline in the asker's colour: the slot at the top of the asked person's lane
    /// ("slot"), or on the thread's pane ("pane"), which leaves out the thread's title.
    fn render_ask(&self, ask: Ask, place: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let asker = self.member(&ask.from);
        let card = self.card(&ask.card_id);
        let verb = if self.is_note(&ask.from, ask.to.as_deref(), &ask.card_id) { "Left" } else { "Asked" };
        let context = match (place, card.as_ref()) {
            ("slot", Some(c)) => {
                let pr = live_prs(c).into_iter().find(|p| p.state == PrState::Open).map(|p| format!(", PR #{}", p.number)).unwrap_or_default();
                format!("{}{pr}. {verb} {}.", c.title, ago(&ask.at))
            }
            _ => format!("{verb} {}.", ago(&ask.at)),
        };
        let answerable = self.ask_for_me(&ask);
        let withdrawable = ask.from == self.my_id();
        let withdraw = ask.id.clone();
        div()
            .id(SharedString::from(format!("{place}-ask-{}", ask.id)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(member_color(asker))
            .child(div().flex().items_center().gap(px(8.)).child(avatar(asker, 20.)).child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(self.ask_line(&ask))))
            .child(div().text_size(px(12.)).text_color(c(MUTED)).child(context))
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
                            d.child(button(format!("{place}-withdraw-{}", ask.id), "Withdraw", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.resolve_ask(withdraw.clone(), AskOutcome::Withdrawn, window, cx))))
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

    /// The bar on a card naming each open ask: filled when it waits on me, outlined otherwise.
    fn ask_bars(&self, card_id: &str, z: f32) -> Vec<AnyElement> {
        self.asks_on(card_id)
            .into_iter()
            .map(|ask| {
                let for_me = self.ask_for_me(&ask);
                div()
                    .px(px(8. * z))
                    .py(px(5. * z))
                    .rounded(px(6. * z))
                    .text_size(px(12. * z))
                    .line_height(px(16. * z))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .map(|d| if for_me { d.bg(c(TEXT)).text_color(c(GROUND)) } else { d.border_1().border_color(c(LINE)).text_color(c(MUTED)) })
                    .child(self.ask_line(&ask))
                    .into_any_element()
            })
            .collect()
    }

    fn card_frame(&self, id: String, card: &ThreadCard, color: Hsla, z: f32) -> Stateful<Div> {
        let selected = self.selected.as_ref() == Some(&card.id);
        div()
            .id(SharedString::from(id))
            .flex()
            .flex_col()
            .gap(px(8. * z))
            .p(px(12. * z))
            .bg(c(PANEL))
            .rounded(px(10. * z))
            .border_1()
            .border_color(if selected { color } else { c(LINE) })
            .when(selected, |d| d.shadow(ring(color)))
            .when(card.closed.is_some(), |d| d.opacity(0.6))
    }

    fn render_lane_card(&self, card: ThreadCard, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let status = status_of(&card);
        let owner = member_color(self.member(&card.owner_id));
        let id = card.id.clone();
        self.card_frame(format!("lane-card-{}", card.id), &card, owner, 1.)
            .cursor_pointer()
            .child(div().font_weight(FontWeight::SEMIBOLD).line_clamp(2).text_ellipsis().child(card.title.clone()))
            .child(status_line(status, self.drives(&card), 12., 9.))
            .when_some(latest_of(&card), |d, l| d.child(say(l, mono, 1.).line_clamp(3).text_ellipsis()))
            .when_some(pr_chip(&card), |d, t| d.child(div().flex().flex_wrap().gap(px(4.)).child(chip(t, 1.))))
            .children(self.card_badges(&card, 1.))
            .on_click(cx.listener(move |s, _, window, cx| s.select(Some(id.clone()), Some(window), cx)))
            .test_support()
            .into_any_element()
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self.threads_on_board();
        {
            let mut g = self.geometry.borrow_mut();
            g.cards.clear();
            g.zoom = self.zoom;
        }
        let mut kids: HashMap<String, usize> = HashMap::new();
        for card in &cards {
            if let Some(p) = card.parent_id.as_ref().filter(|p| cards.iter().any(|x| &x.id == *p)) {
                *kids.entry(p.clone()).or_default() += 1;
            }
        }
        // (parent, child, child owner's colour, dropped, parent has several children)
        let edges: Vec<(String, String, Hsla, bool, bool)> = cards
            .iter()
            .filter_map(|card| {
                let parent = card.parent_id.clone().filter(|p| kids.contains_key(p))?;
                let shared = kids[&parent] > 1;
                Some((parent, card.id.clone(), member_color(self.member(&card.owner_id)), status_of(card) == Status::Dropped, shared))
            })
            .collect();
        let (zoom, pan) = (self.zoom, self.pan);
        let geometry = self.geometry.clone();
        let geometry_paint = self.geometry.clone();
        let edge_layer = canvas(
            move |bounds, _, _| geometry.borrow_mut().canvas = bounds,
            move |_, _, window, _| {
                let g = geometry_paint.borrow();
                let width = px(2. * zoom);
                for (parent, child, color, dashed, shared) in &edges {
                    let (Some(pb), Some(cb)) = (g.cards.get(parent), g.cards.get(child)) else { continue };
                    let start = point(pb.center().x, pb.bottom());
                    let end = point(cb.center().x, cb.top());
                    let drop = px(20. * zoom);
                    let bus = if end.y - drop > start.y { end.y - drop } else { start.y + (end.y - start.y) / 2. };
                    let dash = dashed.then(|| px(4. * zoom));
                    let trunk = if *shared { c(LINE) } else { *color };
                    stroke(window, &[start, point(start.x, bus), point(end.x, bus)], width, dash, trunk);
                    stroke(window, &[point(end.x, bus), end], width, dash, *color);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let people = self.board.as_ref().map_or(0, |b| b.members.len());
        let label = format!("{} thread{}, {people} {}", cards.len(), if cards.len() == 1 { "" } else { "s" }, if people == 1 { "person" } else { "people" });
        let mut ordered = cards.clone();
        ordered.sort_by_key(|c| (Some(&c.id) == self.selected.as_ref(), self.drag_pos.as_ref().is_some_and(|d| d.0 == c.id)));
        let mono = mono(cx);
        let card_elements: Vec<AnyElement> = ordered.iter().map(|card| self.render_card(card, &mono, cx)).collect();
        div()
            .id("canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(c(GROUND))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, _, _| s.gesture = Some(Gesture::Pan { last: e.position, moved: false })))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| s.on_move(e.position, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, window, cx| s.on_up(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, window, cx| s.on_up(window, cx)))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| s.on_scroll(e, cx)))
            .on_pinch(cx.listener(|s, e: &PinchEvent, _, cx| s.zoom_at(e.position, 1. + e.delta, cx)))
            .child(dots(zoom, pan))
            .child(edge_layer)
            .children(card_elements)
            .child(div().absolute().top(px(14.)).left(px(16.)).child(h_label(label)))
            .child(
                div()
                    .absolute()
                    .bottom(px(18.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(div().id("tools").occlude().flex().child(button("new-thread", "New thread", Kind::Primary, false, cx.listener(|s, _, window, cx| {
                        let parent = s.selected.clone();
                        s.open_dialog(parent, window, cx)
                    })))),
            )
            .test_support()
    }

    fn render_card(&self, card: &ThreadCard, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let z = self.zoom;
        let s = |v: f32| px(v * z);
        let status = status_of(card);
        let owner = self.member(&card.owner_id);
        let (id, id2) = (card.id.clone(), card.id.clone());
        let geometry = self.geometry.clone();
        let (cx0, cy0) = (card.x, card.y);
        self.card_frame(format!("card-{}", card.id), card, member_color(owner), z)
            .absolute()
            .left(px(card.x as f32 * z + self.pan.x))
            .top(px(card.y as f32 * z + self.pan.y))
            .w(s(CARD_W))
            .when(status == Status::Dropped, |d| d.border_dashed())
            .text_size(s(13.))
            .line_height(s(18.))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                s.gesture = Some(Gesture::Card { id: id.clone(), start: e.position, origin: (cx0, cy0), moved: false });
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(s(8.))
                    .child(avatar(owner, 20. * z))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).when(status == Status::Done, |d| d.line_through()).child(card.title.clone())),
            )
            .child(
                status_line(status, self.drives(card), 12. * z, 9. * z)
                    .child(div().flex_1())
                    .child(div().text_color(c(MUTED)).child(self.name_of(card.driver()))),
            )
            .when_some(card.t3.as_ref().and_then(|t| self.imp.gone.get(&t.thread_id)), |d, g| {
                d.child(div().id(SharedString::from(format!("card-gone-{}", card.id))).text_color(c(WARN)).child(if *g == "archived" { "Archived in T3 Code" } else { "Deleted in T3 Code" }).test_support())
            })
            .when_some(latest_of(card), |d, l| d.child(say(l, mono, z).line_clamp(3).text_ellipsis()))
            .children(self.ask_bars(&card.id, z))
            .children(self.card_question_line(card, z))
            .when_some(pr_chip(card), |d, t| d.child(div().flex().child(chip(t, z).line_height(s(16.)))))
            .children(self.card_badges(card, z))
            .on_prepaint(move |bounds, _, _| {
                geometry.borrow_mut().cards.insert(id2, bounds);
            })
            .test_support()
            .into_any_element()
    }

    fn pane_status(&self, card: &ThreadCard, mine: bool) -> Div {
        let who = if mine { "Yours".into() } else { format!("{}'s", self.name_of(card.driver())) };
        let whose = match self.parent_title(card) {
            Some(p) => format!("{who}, part of {p}"),
            None => who,
        };
        status_line(status_of(card), mine, 12., 9.).child(div().min_w_0().truncate().text_color(c(MUTED)).child(whose))
    }

    fn pane_history(&self, card_id: &str, collapsible: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let history = self.history_of(card_id);
        let limit = if collapsible && !self.history_all { 3 } else if collapsible { history.len() } else { 20 };
        let shown = &history[history.len().saturating_sub(limit)..];
        if shown.is_empty() {
            return None;
        }
        let rows = self.history_rows(shown, false, cx);
        let toggle = (collapsible && history.len() > 3).then(|| {
            link(
                "history-all",
                if self.history_all { "Show fewer" } else { "Show all" },
                cx.listener(|s, _, _, cx| {
                    s.history_all = !s.history_all;
                    cx.notify()
                }),
            )
        });
        let box_ = div().id("pane-history").flex().flex_col().gap(px(6.));
        let el = if collapsible {
            box_.child(div().flex().items_center().child(h_label("History")).child(div().flex_1()).children(toggle)).children(rows).test_support().into_any_element()
        } else {
            block("History", box_.children(rows).test_support()).into_any_element()
        };
        Some(el)
    }

    /// Owner, title and Close at the top of a thread's pane; my own linked thread also gets Open in T3 Code.
    fn pane_top(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(avatar(self.member(&card.owner_id), 20.))
            .child(div().flex_1().min_w_0().truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(card.title.clone()))
            .when(self.drives(card) && card.t3.is_some(), |d| d.child(button("open-in-t3", "Open in T3 Code", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.open_in_t3(cx)))))
            .child(button("panel-close", "Close", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.select(None, Some(window), cx))))
    }

    /// My own thread: what the team sees on top, then T3 Code's own thread page (or how to start one) below.
    fn render_own_pane(&mut self, card: ThreadCard, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = mono(cx);
        let prs = live_prs(&card);
        let team = div()
            .id("team-sees")
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(LINE))
            .rounded(px(10.))
            .child(
                div().flex().items_center().child(h_label("What the team sees")).child(div().flex_1()).child(link(
                    "edit-card",
                    if self.editing { "Done editing" } else { "Edit" },
                    cx.listener(|s, _, _, cx| {
                        s.editing = !s.editing;
                        cx.notify()
                    }),
                )),
            )
            .map(|d| if self.editing { d.child(self.render_fields(&card, cx)) } else if card.goal.is_empty() { d.child(div().text_color(c(MUTED)).child("No goal written.")) } else { d.child(div().child(card.goal.clone())) })
            .when_some(latest_of(&card), |d, l| d.child(say(l, &mono, 1.).line_clamp(3).text_ellipsis()))
            .when(!prs.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children(prs.into_iter().enumerate().map(|(i, pr)| {
                    let url = pr.url.clone();
                    chip(format!("PR #{} {}", pr.number, pr_word(pr.state)), 1.)
                        .id(SharedString::from(format!("pr-{i}")))
                        .cursor_pointer()
                        .hover(|s| s.text_color(c(TEXT)))
                        .on_click(cx.listener(move |s, _, _, cx| s.open_https(&url, cx)))
                })))
            })
            .when_some(card.closed.as_ref().filter(|c| c.as_ == CloseAs::Dropped).and_then(|c| c.reason.clone()), |d, r| d.child(div().text_color(c(MUTED)).child(format!("Dropped because: {r}"))))
            .test_support();
        let pane_h = window.viewport_size().height - px(HEADER_H);
        let attached = self.thread_page().is_some();
        let summary_cap = if self.connection.connected() {
            (pane_h * 0.38 - px(90.)).max(px(140.))
        } else {
            (pane_h * 0.62).max(px(220.))
        };
        let head = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .pt(px(16.))
            .pb(px(12.))
            .child(self.pane_top(&card, cx))
            .child(self.pane_status(&card, true))
            .children(self.render_card_questions(&card, cx));
        // Everything between the title and the action row scrolls as one; the actions stay pinned above T3 Code,
        // and the T3 Code view keeps at least 55% of the pane.
        let summary = div()
            .id("pane-summary")
            .min_h_0()
            .overflow_y_scroll()
            .border_t_1()
            .border_color(c(LINE))
            .when(!attached, |d| d.max_h(summary_cap))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .px(px(14.))
                    .pt(px(14.))
                    .pb(px(14.))
                    .child(self.render_plan(&card, cx))
                    .child(team)
                    .child(self.render_thread_context(&card, true, cx))
                    .children(self.asks_on(&card.id).into_iter().map(|a| self.render_ask(a, "pane", cx)))
                    .children(self.pane_history(&card.id, true, cx)),
            )
            .test_support();
        let actions = div()
            .id("pane-actions")
            .flex_none()
            .px(px(14.))
            .py(px(8.))
            .border_t_1()
            .border_b_1()
            .border_color(c(LINE))
            .child(self.render_actions(&card, cx))
            .test_support();
        let modal_open = self.dialog.is_some()
            || self.context_form.is_some()
            || self.context_picker.is_some()
            || self.source_connect.is_some()
            || self.room_sign_in.is_some()
            || self.room_settings_open
            || self.imp.open;
        let below = match self.thread_page() {
            Some(url) => {
                let connecting = self.connection.connecting();
                let view = if modal_open {
                    div().size_full().bg(c(GROUND)).into_any_element()
                } else {
                    match self.web_view(window, cx) {
                        Ok(_) if connecting => div().p(px(16.)).text_color(c(MUTED)).child("Finish connecting T3 Code to see your thread here.").into_any_element(),
                        Ok(view) => {
                            view.load(&url);
                            if view.on_pair_page() {
                                div()
                                    .p(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .text_color(c(MUTED))
                                    .child("Connect T3 Code again to see your thread here.")
                                    .child(div().flex().child(button("pane-connect", "Connect", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.connect_t3(window, cx)))))
                                    .into_any_element()
                            } else {
                                view.native.clone().into_any_element()
                            }
                        }
                        Err(e) => div().p(px(16.)).text_color(c(MUTED)).child(format!("Couldn't show T3 Code here: {e}")).into_any_element(),
                    }
                };
                div()
                    .flex_grow_1()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .justify_between()
                            .px(px(16.))
                            .py(px(10.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(MUTED))
                            .child("Your thread in T3 Code")
                            .child("Only you see this chat"),
                    )
                    .child(self.render_context_strip(&card, cx))
                    .child(div().id("thread-view").flex_1().min_h(pane_h * 0.55).child(view).test_support())
                    .into_any_element()
            }
            None => div().id("pane-body").flex_1().min_h_0().overflow_y_scroll().p(px(16.)).child(self.render_t3_section(cx)).into_any_element(),
        };
        div().id("panel").occlude().w(width).flex_none().h_full().flex().flex_col().border_l_1().border_color(c(LINE)).child(head).child(summary).child(actions).child(below).test_support()
    }

    /// A teammate's thread: only the summary their app shares. Their chat never leaves their machine.
    fn render_team_pane(&self, card: ThreadCard, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name_of(card.driver());
        let mono = mono(cx);
        let prs: Vec<PullRequest> = card.facts.iter().flat_map(|f| f.pull_requests.iter()).cloned().collect();
        let open_pr = prs.iter().find(|p| p.state == PrState::Open).cloned();
        let latest = match latest_of(&card) {
            Some(l) => say(l, &mono, 1.).id("panel-latest").into_any_element(),
            None => div().text_color(c(MUTED)).child(if card.t3.is_some() { "Nothing yet." } else { "Not started yet." }).into_any_element(),
        };
        let body = div()
            .id("panel-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(16.))
            .child(self.pane_top(&card, cx))
            .child(self.pane_status(&card, false))
            .children(self.render_card_questions(&card, cx))
            .child(
                div()
                    .id("pane-notice")
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LINE))
                    .text_size(px(12.))
                    .text_color(c(MUTED))
                    .child(format!("You see {name}'s summary. The chat stays on {name}'s machine."))
                    .test_support(),
            )
            .child(self.render_plan(&card, cx))
            .children(self.asks_on(&card.id).into_iter().map(|a| self.render_ask(a, "pane", cx)))
            .child(block("Goal", if card.goal.is_empty() { div().text_color(c(MUTED)).child("No goal written.") } else { div().child(card.goal.clone()) }))
            .when_some(card.closed.as_ref().filter(|c| c.as_ == CloseAs::Dropped).and_then(|c| c.reason.clone()), |d, r| d.child(block("Dropped because", div().child(r))))
            .child(block(format!("Latest from {name}'s agent"), latest))
            .child(self.render_thread_context(&card, false, cx))
            .when(!prs.is_empty(), |d| {
                let label = if prs.len() == 1 { "Pull request" } else { "Pull requests" };
                d.child(block(
                    label,
                    div().flex().flex_col().gap(px(6.)).children(prs.into_iter().enumerate().map(|(i, pr)| {
                        let url = pr.url.clone();
                        div()
                            .id(SharedString::from(format!("pr-{i}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .p(px(10.))
                            .bg(c(PANEL))
                            .border_1()
                            .border_color(c(LINE))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(RAISED)))
                            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(format!("#{} {}", pr.number, pr.title.unwrap_or_default())))
                            .child(div().flex_none().text_size(px(12.)).text_color(c(MUTED)).child(pr_word(pr.state)))
                            .on_click(cx.listener(move |s, _, _, cx| s.open_https(&url, cx)))
                    })),
                ))
            })
            .children(self.pane_history(&card.id, false, cx));
        let open = card.closed.is_none();
        let owner_id = card.driver().to_string();
        let actions = if self.asking.is_some() {
            Some(div().flex_none().px(px(16.)).pb(px(16.)).child(self.render_ask_form(&card, cx)))
        } else if open || open_pr.is_some() {
            Some(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(16.))
                    .pb(px(16.))
                    .when_some(open_pr, |d, pr| d.child(button("review-pr", format!("Review PR #{}", pr.number), Kind::Primary, false, cx.listener(move |s, _, _, cx| s.open_https(&pr.url, cx)))))
                    .when(open, |d| d.child(button("leave-note", format!("Leave {name} a note"), Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_ask(Some(owner_id.clone()), window, cx))))),
            )
        } else {
            None
        };
        div().id("panel").occlude().w(width).flex_none().h_full().flex().flex_col().border_l_1().border_color(c(LINE)).child(body).children(actions)
    }

    /// The board's T3 Code project under the board name. Only the board owner can change it.
    fn render_board_project(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

    /// "1 of 3 done" over a card's direct children, when it has any.
    pub fn rollup_line(&self, card_id: &str) -> Option<String> {
        let (done, total) = rollup_of(self.board.as_ref()?, card_id);
        (total > 0).then(|| format!("{done} of {total} done"))
    }

    /// Other open branches whose open PRs change the same files as this card's: (their title, the files).
    pub fn collisions_for(&self, card_id: &str) -> Vec<(String, Vec<String>)> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        collisions_of(board)
            .into_iter()
            .filter_map(|x| {
                let other = if x.a == card_id { x.b } else if x.b == card_id { x.a } else { return None };
                Some((self.card(&other).map(|c| c.title).unwrap_or_default(), x.files))
            })
            .collect()
    }

    /// Notices sent to a card: new ones first, then newest first.
    pub fn inbox_of(&self, card_id: &str) -> Vec<Notice> {
        self.board.as_ref().map(|b| crate::proposals::inbox(b, card_id)).unwrap_or_default()
    }

    /// Notices on a card that nobody pulled or skipped yet.
    pub fn new_notices(&self, card_id: &str) -> usize {
        self.board.iter().flat_map(|b| b.notices.values()).filter(|n| n.to == card_id && n.state == NoticeState::New).count()
    }

    /// A must-review notice waits on the card until it is pulled or skipped.
    pub fn must_review(&self, card_id: &str) -> bool {
        self.board.iter().flat_map(|b| b.notices.values()).any(|n| n.to == card_id && n.state == NoticeState::New && n.kind == NoticeKind::MustReview)
    }

    fn card_badges(&self, card: &ThreadCard, z: f32) -> Vec<AnyElement> {
        let mut out = vec![];
        if let Some(line) = self.rollup_line(&card.id) {
            out.push(div().flex().child(chip(line, z)).into_any_element());
        }
        if let Some((other, _)) = self.collisions_for(&card.id).into_iter().next() {
            out.push(div().flex().child(chip(format!("Same files as {other}"), z).text_color(c(WARN))).into_any_element());
        }
        if let Some(spec) = self.spec_behind(card) {
            out.push(div().id(SharedString::from(format!("badge-spec-{}", card.id))).flex().child(chip(format!("Spec changed to v{}", spec.version), z).text_color(c(WARN))).test_support().into_any_element());
        }
        if self.must_review(&card.id) {
            out.push(div().id(SharedString::from(format!("badge-must-{}", card.id))).flex().child(chip("Must review", z).border_color(c(WARN)).text_color(c(WARN))).test_support().into_any_element());
        }
        let fresh = self.new_notices(&card.id);
        if fresh > 0 {
            out.push(div().id(SharedString::from(format!("badge-new-{}", card.id))).flex().child(chip(format!("{fresh} new in inbox"), z).text_color(c(TEXT))).test_support().into_any_element());
        }
        out
    }

    /// Who builds it, the shared spec, the roll-up, file warnings, the inbox and delete. Both panes show it.
    fn render_plan(&self, card: &ThreadCard, cx: &mut Context<Self>) -> AnyElement {
        let plan = self.can_plan(card);
        let id = card.id.clone();
        let who = match card.assignee_id.as_deref() {
            Some(a) => self.name_of(a),
            None => format!("{} (who made it)", self.name_of(&card.owner_id)),
        };
        let mut col = div().id("pane-plan").flex().flex_col().gap(px(10.));
        if let Some(line) = self.rollup_line(&card.id) {
            col = col.child(div().id("rollup").flex().items_center().gap(px(8.)).child(h_label("Branches")).child(div().child(line)).test_support());
        }
        for (i, (other, files)) in self.collisions_for(&card.id).into_iter().enumerate() {
            col = col.child(
                div()
                    .id(SharedString::from(format!("collision-{i}")))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(WARN))
                    .text_color(c(WARN))
                    .child(format!("{other} changes the same files: {}", files.join(", ")))
                    .test_support(),
            );
        }
        if let Some(inbox) = self.render_inbox(card, cx) {
            col = col.child(inbox);
        }
        if let Some(proposals) = self.render_proposals(card, cx) {
            col = col.child(proposals);
        }
        if let Some(scope) = self.render_scope_picker(card, cx) {
            col = col.child(scope);
        }
        if let Some(endpoints) = self.render_endpoints(card, cx) {
            col = col.child(endpoints);
        }
        col = col.child(
            div()
                .id("assignee-row")
                .flex()
                .items_center()
                .gap(px(8.))
                .child(h_label("Built by"))
                .child(div().flex_1().min_w_0().truncate().child(who))
                .when(plan && card.t3.is_none() && card.closed.is_none(), |d| {
                    d.child(link("assign-change", if self.assigning { "Cancel" } else { "Change" }, cx.listener(|s, _, _, cx| {
                        s.assigning = !s.assigning;
                        cx.notify()
                    })))
                })
                .test_support(),
        );
        if plan && self.assigning {
            col = col.child(div().flex().flex_wrap().gap(px(6.)).children(self.people().into_iter().map(|m| {
                let (cid, mid) = (id.clone(), m.id.clone());
                button(format!("assign-{}", m.id), m.name.clone(), Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.set_assignee(cid.clone(), Some(mid.clone()), cx)))
            })));
        }
        if card.parent_id.is_none() && (card.spec.is_some() || plan) {
            let sid = id.clone();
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
                let save = id.clone();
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
                    None => div().text_color(c(MUTED)).child("No spec yet. Every branch gets it when it launches."),
                }
            };
            col = col.child(div().id("spec").flex().flex_col().gap(px(6.)).p(px(12.)).bg(c(PANEL)).border_1().border_color(c(LINE)).rounded(px(10.)).child(head).child(body).test_support());
        }
        if plan {
            col = col.child(if self.deleting.as_deref() == Some(card.id.as_str()) {
                let del = id.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_color(c(MUTED)).child("Delete this card for everyone?"))
                    .child(button("delete-confirm", "Delete", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.delete_card(del.clone(), cx))))
                    .child(button("delete-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.deleting = None;
                        cx.notify()
                    })))
                    .into_any_element()
            } else {
                let del = id.clone();
                div()
                    .flex()
                    .child(link("delete-card", "Delete card", cx.listener(move |s, _, _, cx| {
                        s.deleting = Some(del.clone());
                        cx.notify()
                    })))
                    .into_any_element()
            });
        }
        col.test_support().into_any_element()
    }

    /// A card's inbox. Pull sends a notice into the card's own thread; Skip sets it aside. Must review stands out and
    /// is pulled, never skipped. A newer shared spec (with Resend) and shared-file warnings show on top while they last.
    fn render_inbox(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notices = self.inbox_of(&card.id);
        let collisions = self.collisions_for(&card.id);
        let behind = self.spec_behind(card);
        if notices.is_empty() && collisions.is_empty() && behind.is_none() {
            return None;
        }
        let can_pull = self.drives(card);
        let can_skip = can_pull || card.owner_id == self.my_id();
        let live = |id: String, title: String, body: String| {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(WARN))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(WARN)).child(title))
                .child(div().child(body))
        };
        let mut rows: Vec<AnyElement> = vec![];
        if let Some(spec) = behind {
            let had = card.t3.as_ref().and_then(|t| t.spec_version).unwrap_or(0);
            let busy = self.pulling.contains(&format!("spec:{}", card.id));
            let cid = card.id.clone();
            let body = if had == 0 { "This thread launched before the board had a shared spec.".to_string() } else { format!("This thread has v{had}.") };
            rows.push(
                live(format!("notice-spec-{}", card.id), format!("Spec changed to v{}", spec.version), format!("{body} Resend gives it the new spec."))
                    .when(can_pull, |d| {
                        d.child(div().flex().child(button(format!("spec-resend-{}", card.id), if busy { "Sending…" } else { "Resend" }, Kind::Primary, busy, cx.listener(move |s, _, _, cx| s.resend_spec(cid.clone(), cx)))))
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
        for (i, (other, files)) in collisions.into_iter().enumerate() {
            rows.push(live(format!("notice-collision-{i}"), format!("Same files as {other}"), format!("{other} changes the same files: {}. Agree who changes what before both merge.", files.join(", "))).test_support().into_any_element());
        }
        rows.extend(notices
            .into_iter()
            .map(|n| {
                let strong = n.kind == NoticeKind::MustReview;
                let fresh = n.state == NoticeState::New;
                let source = self.board.as_ref().map(|b| crate::proposals::notice_source(b, &n)).unwrap_or_default();
                let busy = self.pulling.contains(&n.id);
                let (pull, skip) = (n.id.clone(), n.id.clone());
                let when = match n.state {
                    NoticeState::New => ago(&n.at),
                    NoticeState::Pulled => "Pulled".into(),
                    NoticeState::Skipped => "Skipped".into(),
                };
                div()
                    .id(SharedString::from(format!("notice-{}", n.id)))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(if strong { WARN } else { LINE }))
                    .when(strong, |d| d.border_2().bg(c(RAISED)))
                    .when(!fresh, |d| d.opacity(0.6))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().font_weight(if strong { FontWeight::BOLD } else { FontWeight::SEMIBOLD }).text_color(c(if strong { WARN } else { TEXT })).child(notice_label(n.kind)))
                            .child(div().flex_1())
                            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(when)),
                    )
                    .child(div().child(self.board.as_ref().map_or(n.text.clone(), |b| crate::proposals::plain_ids(b, &n.text))))
                    .when(!source.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("From {source}"))))
                    .when(fresh && strong, |d| {
                        d.child(div().text_size(px(11.5)).text_color(c(WARN)).child(if can_pull {
                            "A contract your branch builds against changed. Pull it into the thread; the card can't be marked done until you do."
                        } else {
                            "A contract this branch builds against changed. Its builder pulls it into the thread before the card can be marked done."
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
            }));
        Some(div().id("inbox").flex().flex_col().gap(px(6.)).child(h_label("Inbox")).children(rows).test_support().into_any_element())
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

    fn render_t3_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = div().flex().flex_col().gap(px(12.)).child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Start it in T3 Code"));
        if !self.connection.connected() {
            return s.child(div().text_color(c(MUTED)).child("Connect your T3 Code (bottom left) to start or attach a thread."));
        }
        let tabs = div()
            .flex()
            .gap(px(6.))
            .child(button("tab-launch", "Launch new", if self.tab == Tab::Launch { Kind::Secondary } else { Kind::Ghost }, false, cx.listener(|s, _, _, cx| {
                s.tab = Tab::Launch;
                cx.notify()
            })))
            .child(button("tab-attach", "Attach existing", if self.tab == Tab::Attach { Kind::Secondary } else { Kind::Ghost }, false, cx.listener(|s, _, _, cx| {
                s.tab = Tab::Attach;
                s.picker = None;
                cx.notify()
            })));
        let s = s.child(tabs);
        match self.tab {
            Tab::Launch => {
                let project = self.chosen_project();
                let model = self.chosen_model();
                let projects: Vec<String> = self.projects.iter().map(|p| p.name.clone()).collect();
                let models: Vec<String> = self.models.iter().map(|m| m.label.clone()).collect();
                let fixed = self.board.as_ref().and_then(|b| b.project.as_ref()).is_some();
                s.map(|s| match (fixed, project) {
                    (true, Some(p)) => s.child(block("Project", div().id("board-project-fixed").child(format!("{} (the board's project)", p.name)).test_support())),
                    (_, project) => s.child(self.picker_field(Picker::Project, "Project", project.map(|p| p.name).unwrap_or_default(), projects, cx)),
                })
                    .child(self.picker_field(Picker::Model, "Model", model.as_ref().map(|m| m.label.clone()).unwrap_or_default(), models, cx))
                    .child(div().text_color(c(MUTED)).text_size(px(12.)).child("The goal and what it is part of become the first message."))
                    .child(div().flex().child(button(
                        "launch",
                        if self.busy { "Launching…" } else { "Launch in T3 Code" },
                        Kind::Primary,
                        self.busy || self.chosen_project().is_none() || self.chosen_model().is_none(),
                        cx.listener(|s, _, _, cx| s.launch(cx)),
                    )))
            }
            Tab::Attach => {
                let query = self.inputs.search.read(cx).value().to_lowercase();
                let attached: Vec<String> = self.threads_on_board().into_iter().filter_map(|c| c.t3.map(|t| t.thread_id)).collect();
                let matches: Vec<_> = self.attachable_threads().into_iter().filter(|t| !attached.contains(&t.thread_id) && t.title.to_lowercase().contains(query.trim())).take(30).collect();
                let list = scroll_box("thread-list", 280.);
                let list = if matches.is_empty() {
                    list.child(div().p(px(10.)).text_color(c(MUTED)).child("No threads match."))
                } else {
                    list.children(matches.into_iter().enumerate().map(|(i, t)| {
                        let updated = ago(&t.updated_at);
                        let title = t.title.clone();
                        menu_row(format!("thread-{i}"), 7.)
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(i > 0, |d| d.border_t_1().border_color(c(LINE)))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(div().flex_none().text_size(px(12.)).text_color(c(MUTED)).child(updated))
                            .on_click(cx.listener(move |s, _, _, cx| s.attach(t.clone(), cx)))
                            .test_support()
                    }))
                };
                s.child(block("Find a thread", text_input("in-search", &self.inputs.search))).child(list)
            }
        }
    }

    fn picker_field(&self, which: Picker, label: &'static str, value: String, options: Vec<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.picker == Some(which);
        let prefix = if which == Picker::Project { "project" } else { "model" };
        let trigger = div()
            .id(SharedString::from(format!("pick-{prefix}")))
            .flex()
            .items_center()
            .h(px(30.))
            .px(px(10.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(if open { MUTED } else { LINE }))
            .rounded(px(7.))
            .cursor_pointer()
            .child(div().flex_1().truncate().child(value))
            .child(div().text_color(c(MUTED)).child(if open { "▴" } else { "▾" }))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.picker = if s.picker == Some(which) { None } else { Some(which) };
                cx.notify()
            }))
            .test_support();
        let list = open.then(|| {
            scroll_box(format!("{prefix}-options"), 220.).children(options.into_iter().enumerate().map(|(i, label)| {
                menu_row(format!("{prefix}-opt-{i}"), 6.)
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        match which {
                            Picker::Project => s.project = s.projects.get(i).map(|p| p.id.clone()),
                            Picker::Model => s.model = s.models.get(i).cloned(),
                        }
                        s.picker = None;
                        cx.notify()
                    }))
                    .test_support()
            }))
        });
        block(label, div().flex().flex_col().gap(px(4.)).child(trigger).children(list))
    }

    fn render_actions(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let row = div().flex().flex_wrap().items_center().gap(px(6.));
        let (id, child_of) = (card.id.clone(), card.id.clone());
        let new_child = button("new-child", "New child thread", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_dialog(Some(child_of.clone()), window, cx)));
        if card.closed.is_some() {
            row.child(button("reopen", "Reopen", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.reopen(cx)))).child(new_child)
        } else if self.asking.is_some() {
            row.child(self.render_ask_form(card, cx))
        } else if self.finishing.as_deref() == Some(card.id.as_str()) {
            let done = id.clone();
            row.child(div().w_full().child(block("What got done? Your parent card gets this.", text_input("in-summary", &self.inputs.summary))))
                .children(self.render_finish_results(card, cx))
                .child(button("done-confirm", "Mark done", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.finish_card(done.clone(), cx))))
                .child(button("done-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                    s.finishing = None;
                    cx.notify()
                })))
        } else if self.dropping {
            row.child(div().w_full().child(block("Why drop it?", text_input("in-reason", &self.inputs.reason))))
                .child(button("drop-confirm", "Drop thread", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.close_card(id.clone(), CloseAs::Dropped, cx))))
                .child(button("drop-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                    s.dropping = false;
                    cx.notify()
                })))
        } else {
            let blocked = self.must_review(&card.id);
            row.when(blocked, |r| r.child(div().id("done-blocked").w_full().text_size(px(11.5)).text_color(c(WARN)).child(crate::app::MUST_REVIEW_FIRST).test_support()))
                .child(button("mark-done", "Mark done", Kind::Primary, blocked, cx.listener(move |s, _, window, cx| s.start_finish(id.clone(), window, cx))))
                .child(new_child)
                .child(button("ask-review", "Ask for a review", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.open_ask(None, window, cx))))
                .child(div().flex_1())
                .child(button("drop", "Drop", Kind::Ghost, false, cx.listener(|s, _, window, cx| {
                    s.dropping = true;
                    s.asking = None;
                    s.inputs.reason.update(cx, |r, cx| r.focus(window, cx));
                    cx.notify()
                })))
        }
    }

    fn render_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let parent = self.dialog.clone().flatten().and_then(|id| self.card(&id)).map(|c| c.title);
        div()
            .id("scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0c0f99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.dialog = None;
                cx.notify()
            }))
            .child(
                modal_card("New thread", 440., 20., 12., 17.)
                    .id("new-thread-dialog")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(block("Title", text_input("in-title", &self.inputs.title)))
                    .child(block("Goal", text_area("in-goal", &self.inputs.goal)))
                    .child(div().text_size(px(12.)).text_color(c(MUTED)).child(match parent {
                        Some(p) => format!("Part of: {p}"),
                        None => "Part of: nothing (top level)".into(),
                    }))
                    .child(block(
                        "Who builds it",
                        div().flex().flex_wrap().gap(px(6.)).children(self.people().into_iter().map(|m| {
                            let me = m.id == self.my_id();
                            let on = self.dialog_assignee.as_deref().map_or(me, |a| a == m.id);
                            let pick = m.id.clone();
                            button(format!("dlg-assign-{}", m.id), if me { "Me".to_string() } else { m.name.clone() }, if on { Kind::Secondary } else { Kind::Ghost }, false, cx.listener(move |s, _, _, cx| {
                                s.dialog_assignee = Some(pick.clone());
                                cx.notify()
                            }))
                        })),
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("dlg-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                s.dialog = None;
                                cx.notify()
                            })))
                            .child(button("dlg-add", "Add to board", Kind::Primary, blank(&self.inputs.title, cx), cx.listener(|s, _, _, cx| s.add_card(cx)))),
                    ),
            )
    }

    fn render_context_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<ContextItem> = self.board.as_ref().map(|b| b.board_contexts().into_iter().cloned().collect()).unwrap_or_default();
        let mode = self.board.as_ref().map(|b| b.sharing_mode).unwrap_or(SharingMode::None);
        let lookup_line = (mode == SharingMode::Direct).then(|| {
            let lookup = self.board.as_ref().and_then(|b| b.direct_lookup.as_ref()).cloned().unwrap_or_default();
            format!("Address lookup: {}. No content ever goes there.", lookup.short_label())
        });
        let picked = self.board_sharing_picker;
        let banner_note = self.sharing_banner_note().unwrap_or_else(|| mode.description().to_string());
        div()
            .id("context-view")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(40.))
            .py(px(28.))
            .child(
                div()
                    .max_w(px(640.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child("Board context"))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(c(MUTED))
                                            .child("Shared with every thread on this board. Files stay on one thread."),
                                    ),
                            )
                            .child(button(
                                "board-ctx-add",
                                "Add context",
                                Kind::Secondary,
                                false,
                                cx.listener(|s, _, _, cx| s.toggle_context_menu(ContextMenuTarget::Board, false, cx)),
                            )),
                    )
                    .child(self.render_maps(cx))
                    .child(
                        div()
                            .id("board-sharing-bar")
                            .p(px(12.))
                            .bg(c(PANEL))
                            .border_1()
                            .border_color(c(LINE))
                            .rounded(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT))
                                                    .child(format!("Content sharing: {}", mode.label())),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(c(MUTED))
                                                    .child(banner_note),
                                            )
                                            .when_some(lookup_line, |d, line| {
                                                d.child(
                                                    div()
                                                        .id("board-direct-lookup")
                                                        .text_size(px(11.5))
                                                        .text_color(c(MUTED))
                                                        .child(line)
                                                        .test_support(),
                                                )
                                            }),
                                    )
                                    .when(mode == SharingMode::None && picked.is_none(), |d| {
                                        d.child(button(
                                            "board-sharing-enable",
                                            "Turn on sharing",
                                            Kind::Secondary,
                                            false,
                                            cx.listener(|s, _, _, cx| {
                                                s.board_sharing_picker = Some(SharingMode::Direct);
                                                cx.notify();
                                            }),
                                        ))
                                    }),
                            )
                            .when_some(picked.filter(|_| mode == SharingMode::None), |d, sel| {
                                d.child(
                                    div()
                                        .id("board-sharing-picker")
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.))
                                        .child(self.render_sharing_choice(
                                            "board-sharing-opt",
                                            SharingMode::Direct,
                                            sel == SharingMode::Direct,
                                            |s, cx| {
                                                s.board_sharing_picker = Some(SharingMode::Direct);
                                                cx.notify();
                                            },
                                            cx,
                                        ))
                                        .when(sel == SharingMode::Direct, |d| {
                                            d.child(self.render_direct_lookup_picker(
                                                "board-direct-lookup-opt",
                                                self.upgrade_direct_lookup,
                                                |s, opt, cx| {
                                                    s.upgrade_direct_lookup = opt;
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                        })
                                        .when(self.stored_mode_enabled(), |d| {
                                            d.child(self.render_sharing_choice(
                                                "board-sharing-opt",
                                                SharingMode::Stored,
                                                sel == SharingMode::Stored,
                                                |s, cx| {
                                                    s.board_sharing_picker = Some(SharingMode::Stored);
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                        })
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(c(MUTED))
                                                .child("Once set, this board's sharing mode can't be changed."),
                                        )
                                        .when_some(self.limit_notice.as_ref(), |d, notice| {
                                            d.child(self.render_limit_notice(notice, cx))
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(button(
                                                    "board-sharing-confirm",
                                                    "Set sharing mode",
                                                    Kind::Primary,
                                                    false,
                                                    cx.listener(move |s, _, _, cx| s.set_board_sharing_mode(sel, cx)),
                                                ))
                                                .child(button(
                                                    "board-sharing-cancel",
                                                    "Cancel",
                                                    Kind::Secondary,
                                                    false,
                                                    cx.listener(|s, _, _, cx| {
                                                        s.board_sharing_picker = None;
                                                        cx.notify();
                                                    }),
                                                )),
                                        )
                                        .test_support(),
                                )
                            })
                            .test_support(),
                    )
                    .when(items.is_empty(), |d| {
                        d.child(
                            div()
                                .p(px(16.))
                                .bg(c(PANEL))
                                .border_1()
                                .border_color(c(LINE))
                                .rounded(px(10.))
                                .text_color(c(MUTED))
                                .child("No shared context yet. Add a Notion page, Google Drive file, Figma file, Slack channel, or link to share it with every thread."),
                        )
                    })
                    .when(!items.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .children(items.into_iter().map(|item| self.render_context_row(&item, None, true, "board", cx))),
                        )
                    }),
            )
            .test_support()
    }

    fn render_thread_context(&self, card: &ThreadCard, mine: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<ContextItem> = self
            .board
            .as_ref()
            .map(|b| b.contexts_for_thread(&card.id).into_iter().cloned().collect())
            .unwrap_or_default();
        let card_id = card.id.clone();
        let heading = if mine { "Context for this thread" } else { "Context" };
        let section_id = if mine { "own-context" } else { "team-context" };
        div()
            .id(section_id)
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(h_label(heading))
                    .when(mine, |row| {
                        row.child(
                            div()
                                .id("ctx-add-btn")
                                .flex_none()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(c(LINE))
                                .bg(c(RAISED))
                                .flex()
                                .items_center()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT))
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .hover(|s| s.border_color(c(MUTED)))
                                .child("+ Add context")
                                .on_click(cx.listener(move |s, _, _, cx| s.toggle_context_menu(ContextMenuTarget::Thread(card_id.clone()), false, cx)))
                                .test_support(),
                        )
                    }),
            )
            .when(items.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(MUTED))
                        .child(if mine { "No context yet." } else { "No context attached." }),
                )
            })
            .children(items.into_iter().map(|item| self.render_context_row(&item, Some(card), mine, "pane", cx)))
            .test_support()
    }

    fn render_context_row(&self, item: &ContextItem, card: Option<&ThreadCard>, mine: bool, prefix: &str, cx: &mut Context<Self>) -> AnyElement {
        let id = item.id().to_string();
        let added_by_name = self.name_of(item.added_by());
        let when = clock(item.at());
        let meta = if when.is_empty() {
            added_by_name.clone()
        } else {
            format!("{added_by_name} · {when}")
        };
        let is_owner = mine && item.added_by() == self.my_id();
        let is_shared = item.is_shared();
        let can_share = is_owner && self.can_share_item(item);
        let sharing_busy = self.sharing_context.contains(&id);
        let teammate_fetch = if !is_owner && is_shared {
            Some(self.context_fetch_state(item))
        } else {
            None
        };
        let teammate_ready = matches!(teammate_fetch, Some(FetchAvailability::Ready));
        let teammate_unavail = match &teammate_fetch {
            Some(FetchAvailability::Unavailable(reason)) => Some(reason.clone()),
            _ => None,
        };
        let teammate_can_get = matches!(teammate_fetch, Some(FetchAvailability::Available));
        let teammate_fetching = matches!(teammate_fetch, Some(FetchAvailability::Fetching));
        let fetch_error = (!is_owner && teammate_unavail.is_none())
            .then(|| self.context_fetch_errors.get(&id).cloned())
            .flatten();
        let agent_fetching = is_owner.then(|| self.agent_fetching_context.get(&id).cloned()).flatten();
        let agent_note = is_owner.then(|| self.context_agent_notes.get(&id).cloned()).flatten();
        let local_preview = (is_owner || teammate_ready)
            .then(|| self.local_text_previews.get(&id).cloned())
            .flatten();

        let (subtitle, url_opt, is_mcp_item) = match item {
            ContextItem::Link { source, url, doc_kind, via, scope, .. } => {
                let scope_text = if matches!(scope, ContextScope::Board) {
                    "shared with the board"
                } else {
                    "only this thread"
                };
                let mut parts = vec![source.label().to_string()];
                if let Some(dk) = doc_kind.as_deref().filter(|k| !k.is_empty() && *k != "link") {
                    parts.push(dk.to_string());
                }
                let is_mcp = *via == Some(ContextVia::Mcp);
                if let Some(agent) = agent_fetching.as_deref() {
                    parts.push(format!("reading with {agent}…"));
                } else if is_owner && is_shared {
                    parts.push("shared with team".to_string());
                } else if is_mcp && is_owner {
                    parts.push("synced".to_string());
                } else if teammate_ready {
                    parts.push("saved on your machine".to_string());
                }
                parts.push(scope_text.to_string());
                (parts.join(" · "), Some(url.clone()), is_mcp)
            }
            ContextItem::File { size, .. } => {
                let mut parts = vec![human_size(*size)];
                if is_owner {
                    if is_shared {
                        parts.push("shared with team".to_string());
                    }
                    parts.push("only this thread".to_string());
                } else if teammate_ready {
                    parts.push("saved on your machine".to_string());
                } else {
                    parts.push(format!("on {added_by_name}'s machine"));
                }
                (parts.join(" · "), None, false)
            }
        };
        let can_remove = is_owner;
        let can_refresh = is_owner && matches!(item, ContextItem::Link { .. }) && (is_mcp_item || self.can_send_to_agent());
        let is_agent_reading = agent_fetching.is_some();
        let refreshing = self.refreshing_context.contains(&id) || is_agent_reading;
        let can_send = mine
            && self.can_send_to_agent()
            && card.is_some_and(|c| {
                c.t3.is_some()
                    && self.pending_send_context.contains(&(c.id.clone(), id.clone()))
                    && (matches!(item, ContextItem::Link { .. }) || self.local_files.contains_key(&id))
            });
        let sending = card.is_some_and(|c| self.sending_context.contains(&(c.id.clone(), id.clone())));
        let title_el = match url_opt {
            Some(url) => div()
                .id(SharedString::from(format!("{prefix}-ctx-open-{id}")))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(item.label().to_string())
                .on_click(cx.listener(move |s, _, _, cx| s.open_https(&url, cx)))
                .into_any_element(),
            None => div().truncate().font_weight(FontWeight::SEMIBOLD).child(item.label().to_string()).into_any_element(),
        };
        let send_card_id = card.map(|c| c.id.clone());
        let send_item_id = id.clone();
        let share_id = id.clone();
        let get_id = id.clone();
        let refresh_id = id.clone();
        let del_id = id.clone();
        let has_actions = can_send || can_share || teammate_can_get || teammate_fetching || can_refresh || can_remove;
        div()
            .id(SharedString::from(format!("{prefix}-ctx-row-{id}")))
            .flex()
            .flex_col()
            .gap(px(5.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .size(px(22.))
                                    .mt(px(1.))
                                    .flex_none()
                                    .rounded(px(5.))
                                    .bg(c(RAISED))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(TEXT))
                                    .child(item.badge()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(title_el)
                                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(subtitle))
                                    .when_some(teammate_unavail, |col, reason| {
                                        col.child(
                                            div()
                                                .id(SharedString::from(format!("ctx-unavail-{id}")))
                                                .text_size(px(11.5))
                                                .text_color(c(MUTED))
                                                .child(reason)
                                                .test_support(),
                                        )
                                    })
                                    .when_some(fetch_error, |col, err| {
                                        col.child(
                                            div()
                                                .id(SharedString::from(format!("ctx-fetch-err-{id}")))
                                                .text_size(px(11.5))
                                                .text_color(c(MUTED))
                                                .child(err)
                                                .test_support(),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(3.))
                            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(meta))
                            .when(has_actions, |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .when(teammate_can_get || teammate_fetching, |row| {
                                            let gid = get_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-get-{gid}")))
                                                    .px(px(8.))
                                                    .py(px(1.))
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(c(LINE))
                                                    .bg(c(RAISED))
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT))
                                                    .when(!teammate_fetching, |el| el.cursor_pointer().hover(|s| s.border_color(c(TEXT))))
                                                    .when(teammate_fetching, |el| el.opacity(0.5))
                                                    .child(if teammate_fetching { "Getting…" } else { "Get" })
                                                    .when(!teammate_fetching, |el| {
                                                        el.on_click(cx.listener(move |s, _, _, cx| s.get_shared_context(gid.clone(), cx)))
                                                    })
                                                    .test_support(),
                                            )
                                        })
                                        .when(can_share && !is_shared, |row| {
                                            let sid = share_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-share-{sid}")))
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(c(LINE))
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT))
                                                    .when(!sharing_busy, |el| el.cursor_pointer().hover(|s| s.bg(c(RAISED))))
                                                    .when(sharing_busy, |el| el.opacity(0.5))
                                                    .child(if sharing_busy { "Sharing…" } else { "Share with team" })
                                                    .when(!sharing_busy, |el| {
                                                        el.on_click(cx.listener(move |s, _, _, cx| s.share_context(sid.clone(), cx)))
                                                    })
                                                    .test_support(),
                                            )
                                        })
                                        .when(can_share && is_shared, |row| {
                                            let sid = share_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-unshare-{sid}")))
                                                    .text_size(px(11.5))
                                                    .text_color(c(MUTED))
                                                    .cursor_pointer()
                                                    .hover(|s| s.text_color(c(TEXT)))
                                                    .child("Stop sharing")
                                                    .on_click(cx.listener(move |s, _, _, cx| s.unshare_context(sid.clone(), cx)))
                                                    .test_support(),
                                            )
                                        })
                                        .when(can_send, |row| {
                                            let cid = send_card_id.clone().unwrap_or_default();
                                            let iid = send_item_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-send-{iid}")))
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(c(LINE))
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT))
                                                    .when(!sending, |el| el.cursor_pointer().hover(|s| s.bg(c(RAISED))))
                                                    .when(sending, |el| el.opacity(0.5))
                                                    .child(if sending { "Sending…" } else { "Send to agent" })
                                                    .when(!sending, |el| {
                                                        el.on_click(cx.listener(move |s, _, _, cx| s.send_context_to_agent(cid.clone(), iid.clone(), cx)))
                                                    })
                                                    .test_support(),
                                            )
                                        })
                                        .when(can_refresh, |row| {
                                            let rid = refresh_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-refresh-{rid}")))
                                                    .text_size(px(11.5))
                                                    .text_color(c(MUTED))
                                                    .when(!refreshing, |el| el.cursor_pointer().hover(|s| s.text_color(c(TEXT))))
                                                    .when(refreshing, |el| el.opacity(0.5))
                                                    .child(if is_agent_reading {
                                                        "Reading…"
                                                    } else if refreshing {
                                                        "Refreshing…"
                                                    } else {
                                                        "Refresh"
                                                    })
                                                    .when(!refreshing, |el| {
                                                        el.on_click(cx.listener(move |s, _, _, cx| s.refresh_context(rid.clone(), cx)))
                                                    })
                                                    .test_support(),
                                            )
                                        })
                                        .when(can_remove, |row| {
                                            let rid = del_id.clone();
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!("ctx-del-{rid}")))
                                                    .text_size(px(11.5))
                                                    .text_color(c(MUTED))
                                                    .cursor_pointer()
                                                    .hover(|s| s.text_color(c(TEXT)))
                                                    .child("Remove")
                                                    .on_click(cx.listener(move |s, _, _, cx| s.remove_context(rid.clone(), cx)))
                                                    .test_support(),
                                            )
                                        }),
                                )
                            }),
                    ),
            )
            .when_some(local_preview.filter(|_| !is_agent_reading), |col, preview| {
                col.child(
                    div()
                        .id(SharedString::from(format!("ctx-preview-{id}")))
                        .pl(px(30.))
                        .text_size(px(11.5))
                        .text_color(c(TEXT))
                        .opacity(0.75)
                        .truncate()
                        .child(preview)
                        .test_support(),
                )
            })
            .when_some(agent_note, |col, note| {
                col.child(
                    div()
                        .id(SharedString::from(format!("ctx-agent-note-{id}")))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(c(GROUND))
                        .border_1()
                        .border_color(c(LINE))
                        .text_size(px(11.5))
                        .text_color(c(MUTED))
                        .child(note.message)
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn render_context_strip(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<ContextItem> = self
            .board
            .as_ref()
            .map(|b| b.contexts_for_thread(&card.id).into_iter().cloned().collect())
            .unwrap_or_default();
        let card_id = card.id.clone();
        div()
            .id("context-strip")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .py(px(7.))
            .bg(c(PANEL))
            .border_t_1()
            .border_b_1()
            .border_color(c(LINE))
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .overflow_hidden()
                    .children(items.into_iter().map(|item| {
                        let id = item.id().to_string();
                        let badge = item.badge();
                        let label = item.label().to_string();
                        let url_opt = match item {
                            ContextItem::Link { url, .. } => Some(url),
                            ContextItem::File { .. } => None,
                        };
                        div()
                            .id(SharedString::from(format!("ctx-chip-{id}")))
                            .min_w_0()
                            .max_w(px(124.))
                            .flex_shrink(1.)
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(c(GROUND))
                            .border_1()
                            .border_color(c(LINE))
                            .text_size(px(11.5))
                            .text_color(c(TEXT))
                            .when_some(url_opt, |el, url| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(c(RAISED)))
                                    .on_click(cx.listener(move |s, _, _, cx| s.open_https(&url, cx)))
                            })
                            .child(div().flex_none().text_size(px(10.)).font_weight(FontWeight::BOLD).text_color(c(MUTED)).child(badge))
                            .child(div().min_w_0().truncate().child(label))
                            .test_support()
                    })),
            )
            .child(
                div()
                    .id("ctx-strip-add")
                    .flex_none()
                    .whitespace_nowrap()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(c(LINE))
                    .text_size(px(11.5))
                    .text_color(c(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)).text_color(c(TEXT)))
                    .child("+ Add context")
                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_context_menu(ContextMenuTarget::Thread(card_id.clone()), true, cx)))
                    .test_support(),
            )
            .test_support()
    }

    fn render_context_menu(&self, menu: ContextMenu, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let pane_w = pane_width(f32::from(vp.width), true);
        let card_for_file = match &menu.target {
            ContextMenuTarget::Thread(id) => Some(id.clone()),
            ContextMenuTarget::Board => None,
        };
        let mut card_el = div()
            .id("ctx-menu")
            .occlude()
            .w(px(252.))
            .p(px(6.))
            .bg(c(RAISED))
            .border_1()
            .border_color(c(LINE))
            .rounded(px(10.))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for source in MENU_SOURCES {
            let adapter = adapter_for(source);
            let target = menu.target.clone();
            let connected = self.is_source_connected(source);
            let status_el: Option<AnyElement> = match adapter.mcp_support() {
                McpSupport::Supported { .. } if connected => Some(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .text_color(c(TEXT))
                        .child(glyph(Shape::Dot, 6., c(TEXT)))
                        .child("Connected")
                        .into_any_element(),
                ),
                McpSupport::Supported { .. } => Some(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .text_color(c(MUTED))
                        .child(glyph(Shape::Ring, 6., c(MUTED)))
                        .child("Connect")
                        .into_any_element(),
                ),
                McpSupport::AgentMcp if source != ContextSource::Link => Some(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(c(MUTED))
                        .child(if self.can_send_to_agent() { "Via agent" } else { "Link" })
                        .into_any_element(),
                ),
                McpSupport::AgentMcp => None,
            };
            card_el = card_el.child(
                div()
                    .id(adapter.menu_id())
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(c(TEXT))
                    .hover(|s| s.bg(c(LINE)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .rounded(px(5.))
                                    .bg(c(PANEL))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(TEXT))
                                    .child(adapter.badge()),
                            )
                            .child(div().truncate().child(adapter.menu_label())),
                    )
                    .when_some(status_el, |d, st| d.child(st))
                    .on_click(cx.listener(move |s, _, w, cx| s.choose_context_source(source, target.clone(), w, cx)))
                    .test_support(),
            );
        }

        if let Some(cid) = card_for_file {
            card_el = card_el.child(
                div()
                    .id("ctx-menu-file")
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(c(TEXT))
                    .hover(|s| s.bg(c(LINE)))
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(5.))
                            .bg(c(PANEL))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(TEXT))
                            .child("↑"),
                    )
                    .child("Upload a file")
                    .on_click(cx.listener(move |s, _, _, cx| s.pick_context_file(cid.clone(), cx)))
                    .test_support(),
            );
        }

        let card_el = card_el.test_support();
        let positioned = match menu.target {
            ContextMenuTarget::Thread(_) => {
                let top = if menu.from_strip {
                    (f32::from(vp.height) * 0.40).max(HEADER_H + 140.)
                } else {
                    HEADER_H + 190.
                };
                div().absolute().top(px(top)).right(px(pane_w + 10.)).child(card_el)
            }
            ContextMenuTarget::Board => div().absolute().top(px(HEADER_H + 80.)).left(px(RAIL_W + 450.)).child(card_el),
        };
        div()
            .id("ctx-menu-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                cx.stop_propagation();
                s.close_context_overlays(cx);
            }))
            .child(positioned)
            .test_support()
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
        let use_link = button(
            "source-connect-link",
            "Use a link instead",
            Kind::Secondary,
            false,
            cx.listener(|s, _, window, cx| s.fallback_source_connect_to_link(window, cx)),
        );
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
            .child(div().flex().items_center().gap(px(8.)).child(use_link).child(cancel));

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

    fn render_context_picker(&self, picker: ContextPicker, cx: &mut Context<Self>) -> impl IntoElement {
        let adapter = adapter_for(picker.source);
        let display = adapter.display_name();
        let source = picker.source;
        let busy = picker.loading || picker.picking.is_some();
        let scope_btn = |id: &'static str, label: &'static str, active: bool, whole: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(30.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(c(if active { TEXT } else { LINE }))
                .when(active, |d| d.bg(c(RAISED)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(if active { TEXT } else { MUTED }))
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, _, cx| s.set_picker_scope(whole, cx)))
                .child(label)
                .test_support()
        };

        let list_el = if picker.loading && picker.hits.is_empty() {
            div()
                .id("ctx-picker-loading")
                .p(px(16.))
                .text_size(px(12.5))
                .text_color(c(MUTED))
                .child(format!("Loading from {display}…"))
                .test_support()
                .into_any_element()
        } else if picker.hits.is_empty() {
            div()
                .id("ctx-picker-empty")
                .p(px(16.))
                .text_size(px(12.5))
                .text_color(c(MUTED))
                .child("No matching items found.")
                .test_support()
                .into_any_element()
        } else {
            let picking_id = picker.picking.clone();
            div()
                .flex()
                .flex_col()
                .children(picker.hits.iter().enumerate().map(|(i, hit)| {
                    let h = hit.clone();
                    let is_picking = picking_id.as_deref() == Some(hit.id.as_str());
                    menu_row(SharedString::from(format!("ctx-pick-{i}")), 8.)
                        .when(i > 0, |d| d.border_t_1().border_color(c(LINE)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).child(hit.title.clone()))
                                .when_some(hit.subtitle.clone(), |d, sub| {
                                    d.child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(sub))
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(c(MUTED))
                                .child(if is_picking { "Adding…".to_string() } else { hit.doc_kind.clone() }),
                        )
                        .when(picking_id.is_none(), |d| {
                            d.on_click(cx.listener(move |s, _, _, cx| s.pick_context_hit(h.clone(), cx)))
                        })
                        .test_support()
                }))
                .into_any_element()
        };

        div()
            .id("ctx-picker-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0c0f99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| s.close_context_overlays(cx)))
            .child(
                div()
                    .id("ctx-picker")
                    .w(px(480.))
                    .p(px(20.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .size(px(24.))
                                            .flex_none()
                                            .rounded(px(6.))
                                            .bg(c(RAISED))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c(TEXT))
                                            .child(adapter.badge()),
                                    )
                                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(format!("Add from {display}"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(link("ctx-picker-link", "Paste a link", cx.listener(|s, _, w, cx| s.picker_fallback_to_link(None, Some(w), cx))))
                                    .child(link("ctx-picker-disconnect", "Disconnect", cx.listener(move |s, _, _, cx| s.disconnect_context_source(source, cx)))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(text_input("in-context-search", &self.inputs.context_search)))
                            .child(button(
                                "ctx-picker-search",
                                if picker.loading { "Searching…" } else { "Search" },
                                Kind::Secondary,
                                busy,
                                cx.listener(|s, _, _, cx| s.search_context_picker(cx)),
                            )),
                    )
                    .when_some(picker.error.clone(), |d, err| {
                        let reason_for_link = err.clone();
                        d.child(
                            div()
                                .id("ctx-picker-error")
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(7.))
                                .bg(c(GROUND))
                                .border_1()
                                .border_color(c(LINE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(c(MUTED)).child(err))
                                .child(button(
                                    "ctx-picker-fallback",
                                    "Paste a link",
                                    Kind::Secondary,
                                    false,
                                    cx.listener(move |s, _, w, cx| s.picker_fallback_to_link(Some(reason_for_link.clone()), Some(w), cx)),
                                ))
                                .test_support(),
                        )
                    })
                    .child(scroll_box("ctx-picker-list", 240.).child(list_el).test_support())
                    .map(|d| {
                        if picker.thread_id.is_some() {
                            d.child(block(
                                "Applies to",
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(scope_btn("ctx-picker-scope-thread", "Only this thread", !picker.whole_board, false))
                                    .child(scope_btn("ctx-picker-scope-board", "Whole board", picker.whole_board, true)),
                            ))
                        } else {
                            d.child(div().text_size(px(12.)).text_color(c(MUTED)).child("Shared with every thread on this board."))
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(button("ctx-picker-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.close_context_overlays(cx)))),
                    )
                    .test_support(),
            )
            .test_support()
    }

    fn render_context_form(&self, form: ContextForm, cx: &mut Context<Self>) -> impl IntoElement {
        let adapter = adapter_for(form.source);
        let raw_url = self.inputs.context_url.read(cx).value().trim().to_string();
        let valid_url = is_https_url(&raw_url);
        let detected = valid_url.then(|| ContextSource::from_url(&raw_url));
        let expected = (form.source != ContextSource::Link).then_some(form.source);
        let mismatch = match (expected, detected) {
            (Some(expected), Some(got)) if got != expected => {
                Some(format!("This link looks like {}, not {}. It will be saved as {}.", got.label(), expected.label(), got.label()))
            }
            _ => None,
        };
        let will_fetch = detected.is_some_and(|s| self.is_source_connected(s));
        let agent_hint = (!will_fetch).then(|| self.agent_hint_for_form(&form)).flatten();
        let default_title = if valid_url && blank(&self.inputs.context_title, cx) {
            let d = default_title_for_url(&raw_url);
            (!d.is_empty()).then_some(d)
        } else {
            None
        };
        let scope_btn = |id: &'static str, label: &'static str, active: bool, whole: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(30.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(c(if active { TEXT } else { LINE }))
                .when(active, |d| d.bg(c(RAISED)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(if active { TEXT } else { MUTED }))
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, _, cx| s.set_context_scope(whole, cx)))
                .child(label)
                .test_support()
        };
        div()
            .id("ctx-form-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0c0f99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| s.close_context_overlays(cx)))
            .child(
                div()
                    .id("ctx-form")
                    .w(px(440.))
                    .p(px(20.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .size(px(24.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .bg(c(RAISED))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(TEXT))
                                    .child(adapter.badge()),
                            )
                            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(adapter.form_heading())),
                    )
                    .when_some(form.fallback_reason.clone(), |d, reason| {
                        d.child(
                            div()
                                .id("ctx-fallback-reason")
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(7.))
                                .bg(c(GROUND))
                                .border_1()
                                .border_color(c(LINE))
                                .text_size(px(12.))
                                .text_color(c(MUTED))
                                .child(reason)
                                .test_support(),
                        )
                    })
                    .child(block("Link", text_input("in-context-url", &self.inputs.context_url)))
                    .when_some(mismatch, |d, warn| {
                        d.child(
                            div()
                                .id("ctx-host-warn")
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(7.))
                                .bg(c(GROUND))
                                .border_1()
                                .border_color(c(LINE))
                                .text_size(px(12.))
                                .text_color(c(MUTED))
                                .child(warn)
                                .test_support(),
                        )
                    })
                    .child(block("Title", text_input("in-context-title", &self.inputs.context_title)))
                    .when(will_fetch, |d| {
                        d.child(div().text_size(px(11.5)).text_color(c(MUTED)).child("Title and content will be fetched automatically."))
                    })
                    .when(!will_fetch, |d| {
                        d.when_some(agent_hint, |d, hint| {
                            d.child(
                                div()
                                    .id("ctx-agent-hint")
                                    .text_size(px(11.5))
                                    .text_color(c(MUTED))
                                    .child(hint)
                                    .test_support(),
                            )
                        })
                        .when_some(default_title, |d, dt| {
                            d.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("Defaults to: {dt}")))
                        })
                    })
                    .map(|d| {
                        if form.thread_id.is_some() {
                            d.child(block(
                                "Applies to",
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(scope_btn("ctx-scope-thread", "Only this thread", !form.whole_board, false))
                                    .child(scope_btn("ctx-scope-board", "Whole board", form.whole_board, true)),
                            ))
                        } else {
                            d.child(div().text_size(px(12.)).text_color(c(MUTED)).child("Shared with every thread on this board."))
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("ctx-form-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.close_context_overlays(cx))))
                            .child(button(
                                "ctx-form-submit",
                                if form.resolving { "Fetching…" } else { "Add context" },
                                Kind::Primary,
                                !valid_url || form.resolving,
                                cx.listener(|s, _, _, cx| s.submit_context_link(cx)),
                            )),
                    )
                    .test_support(),
            )
            .test_support()
    }

    fn on_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let zoom = self.zoom;
        let past = |d: Point<Pixels>, moved: &mut bool| {
            if !*moved && f32::from(d.x.abs() + d.y.abs()) < 3. {
                return false;
            }
            *moved = true;
            true
        };
        match &mut self.gesture {
            Some(Gesture::Pan { last, moved }) => {
                let d = pos - *last;
                if !past(d, moved) {
                    return;
                }
                self.hand_moved = true;
                self.pan.x += f32::from(d.x);
                self.pan.y += f32::from(d.y);
                *last = pos;
            }
            Some(Gesture::Card { id, start, origin, moved }) => {
                let d = pos - *start;
                if !past(d, moved) {
                    return;
                }
                self.drag_pos = Some((id.clone(), origin.0 + f64::from(f32::from(d.x) / zoom), origin.1 + f64::from(f32::from(d.y) / zoom)));
            }
            None => return,
        }
        cx.notify();
    }

    fn on_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Pan { moved: false, .. }) => self.select(None, Some(window), cx),
            Some(Gesture::Card { id, moved: false, .. }) => self.select(Some(id), Some(window), cx),
            Some(Gesture::Card { id, moved: true, .. }) => {
                if let Some((_, x, y)) = self.drag_pos.take() {
                    let mut patch = serde_json::Map::new();
                    patch.insert("x".into(), x.round().into());
                    patch.insert("y".into(), y.round().into());
                    patch.insert("updatedAt".into(), crate::t3::now_iso().into());
                    let op = Op::CardPatch { id, patch };
                    if self.send(op.clone(), cx)
                        && let Some(b) = self.board.as_mut()
                    {
                        apply_op(b, &op);
                    }
                }
            }
            _ => {}
        }
        self.drag_pos = None;
        cx.notify();
    }

    fn on_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => point(f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => point(l.x * 20., l.y * 20.),
        };
        self.hand_moved = true;
        if e.modifiers.platform || e.modifiers.control {
            self.zoom_at(e.position, (1. + d.y * 0.01).clamp(0.5, 1.5), cx);
        } else {
            self.pan.x += d.x;
            self.pan.y += d.y;
            cx.notify();
        }
    }

    fn zoom_at(&mut self, pos: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        self.hand_moved = true;
        let origin = self.geometry.borrow().canvas.origin;
        let p = point(f32::from(pos.x - origin.x), f32::from(pos.y - origin.y));
        let zoom = (self.zoom * factor).clamp(0.2, 2.);
        let k = zoom / self.zoom;
        self.pan = point(p.x - (p.x - self.pan.x) * k, p.y - (p.y - self.pan.y) * k);
        self.zoom = zoom;
        cx.notify();
    }
}
