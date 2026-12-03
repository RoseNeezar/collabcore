// Screens: first run, board canvas, side panel, new-thread dialog. Colours are the web client's dark tokens.
use crate::app::*;
use crate::board::*;
use crate::t3::T3Status;
use gpui_kit::TestSupportExt;
use gpui_kit::component::ElementExt;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const BG: u32 = 0x131316;
const DOT: u32 = 0x2e2e35;
const CARD: u32 = 0x1c1d21;
const INK: u32 = 0xececf0;
const MUTE: u32 = 0x9a9ca6;
const LINE: u32 = 0x34353c;
const HOVER: u32 = 0x26272c;
const AGENT: u32 = 0x23244a;
const WIRE: u32 = 0xa5a3ff;
const OK: u32 = 0x5cc27a;
const WARN: u32 = 0xe0b050;
const BAD: u32 = 0xff7b72;
const DONE_BG: u32 = 0x24312c;
const PANEL_W: f32 = 440.;

pub fn c(x: u32) -> Hsla {
    rgb(x).into()
}

fn member_color(m: Option<&Member>) -> Hsla {
    m.and_then(|m| u32::from_str_radix(m.color.trim_start_matches('#'), 16).ok()).map(c).unwrap_or(c(0x888888))
}

fn status_color(s: Status) -> u32 {
    match s {
        Status::Working => WIRE,
        Status::InReview => WARN,
        Status::NeedsSomeone => BAD,
        Status::ReadyToFinish | Status::Done => OK,
        _ => MUTE,
    }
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

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
}

fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, kind: Kind, disabled: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let (bg, fg, border) = match kind {
        Kind::Primary => (c(INK), c(BG), c(INK)),
        Kind::Secondary => (c(CARD), c(INK), c(LINE)),
        Kind::Ghost => (transparent_black(), c(INK), transparent_black()),
    };
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px(px(11.))
        .py(px(5.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(13.))
        .line_height(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .when(kind == Kind::Primary, |d| d.hover(|s| s.opacity(0.88)))
                .when(kind != Kind::Primary, |d| d.hover(|s| s.bg(c(HOVER))))
                .on_click(on_click)
        })
        .child(label.into())
        .test_support()
        .into_any_element()
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(4.)).child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUTE)).child(label)).child(control)
}

fn text_input(id: &'static str, state: &Entity<gpui_kit::component::input::InputState>) -> AnyElement {
    div().id(id).w_full().child(Input::new(state)).test_support().into_any_element()
}

fn text_area(id: &'static str, state: &Entity<gpui_kit::component::input::TextareaState>) -> AnyElement {
    div().id(id).w_full().child(Textarea::new(state)).test_support().into_any_element()
}

fn avatar(m: Option<&Member>, size: f32) -> Div {
    let initial = m.and_then(|m| m.name.chars().next()).map(|c| c.to_uppercase().to_string()).unwrap_or("?".into());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(member_color(m))
        .text_color(c(0xffffff))
        .text_size(px(size * 0.45))
        .font_weight(FontWeight::BOLD)
        .child(initial)
}

fn chip() -> Div {
    div().flex().items_center().bg(c(CARD)).border_1().border_color(c(LINE)).rounded(px(12.)).shadow_lg()
}

fn section(title: &'static str) -> Div {
    div().flex().flex_col().gap(px(8.)).child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUTE)).child(title))
}

fn dots(zoom: f32, pan: Point<f32>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let gap = 22. * zoom;
            if gap < 8. {
                return;
            }
            let r = (1.3 * zoom).max(0.7);
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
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
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Render for CollabCore {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_edit_load {
            self.load_edit(window, cx);
        }
        let panel_open = self.selected.as_ref().is_some_and(|id| self.card(id).is_some());
        let vp = window.viewport_size();
        let canvas_size = size(vp.width - if panel_open { px(PANEL_W) } else { px(0.) }, vp.height);
        self.fit_if_needed(Bounds::new(point(px(0.), px(0.)), canvas_size));
        if self.center_selected && panel_open {
            self.center_on_selected(canvas_size);
        }
        let body = if self.me.is_none() {
            self.render_name(cx).into_any_element()
        } else if self.room.is_none() {
            self.render_pick(cx).into_any_element()
        } else if self.board.is_none() {
            div().size_full().flex().items_center().justify_center().text_color(c(MUTE)).child("Opening the board…").into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .child(self.render_canvas(cx))
                .when(panel_open, |d| d.child(self.render_panel(cx)))
                .into_any_element()
        };
        div()
            .id("root")
            .size_full()
            .relative()
            .bg(c(BG))
            .text_color(c(INK))
            .text_size(px(14.))
            .child(body)
            .when(self.dialog.is_some(), |d| d.child(self.render_dialog(cx)))
            .when_some(self.toast.clone(), |d, (text, _)| {
                d.child(
                    div().absolute().bottom(px(76.)).left_0().right_0().flex().justify_center().child(
                        div().id("toast").max_w(px(560.)).px(px(14.)).py(px(9.)).rounded(px(9.)).bg(c(INK)).text_color(c(BG)).shadow_lg().child(text).test_support(),
                    ),
                )
            })
    }
}

impl CollabCore {
    fn first_run_card(&self) -> Div {
        div().w(px(420.)).p(px(24.)).flex().flex_col().gap(px(14.)).bg(c(CARD)).border_1().border_color(c(LINE)).rounded(px(12.)).shadow_lg()
    }

    fn render_name(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.inputs.name.read(cx).value().trim().is_empty();
        div().size_full().relative().flex().items_center().justify_center().child(dots(1., point(0., 0.))).child(
            self.first_run_card()
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Welcome to CollabCore"))
                .child(div().text_color(c(MUTE)).child("Share what your agents are working on with your team. Your chats stay on your machine."))
                .child(field("Your name", text_input("in-name", &self.inputs.name)))
                .child(div().flex().child(button("continue", "Continue", Kind::Primary, empty, cx.listener(|s, _, _, cx| s.submit_name(cx))))),
        )
    }

    fn render_pick(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let no_name = self.inputs.board.read(cx).value().trim().is_empty();
        let no_link = self.inputs.link.read(cx).value().trim().is_empty();
        div().size_full().relative().flex().items_center().justify_center().child(dots(1., point(0., 0.))).child(
            self.first_run_card()
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Pick a board"))
                .child(field("Board name", text_input("in-board", &self.inputs.board)))
                .child(div().flex().child(button("create-board", "Create a board", Kind::Primary, no_name || self.busy, cx.listener(|s, _, _, cx| s.create_board(cx)))))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_color(c(MUTE))
                        .text_size(px(12.5))
                        .child(div().flex_1().h(px(1.)).bg(c(LINE)))
                        .child("or")
                        .child(div().flex_1().h(px(1.)).bg(c(LINE))),
                )
                .child(field("Link from a teammate", text_input("in-link", &self.inputs.link)))
                .child(div().flex().child(button("join-board", "Join with a link", Kind::Secondary, no_link || self.busy, cx.listener(|s, _, _, cx| s.join_board(cx))))),
        )
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self.threads_on_board();
        self.geometry.borrow_mut().cards.clear();
        let edges: Vec<(String, String, Hsla, bool)> = cards
            .iter()
            .filter_map(|c| {
                let parent = c.parent_id.clone().filter(|p| cards.iter().any(|x| &x.id == p))?;
                let dropped = c.closed.as_ref().is_some_and(|x| x.as_ == CloseAs::Dropped);
                Some((parent, c.id.clone(), member_color(self.member(&c.owner_id)), dropped))
            })
            .collect();
        let (zoom, pan) = (self.zoom, self.pan);
        let geometry = self.geometry.clone();
        let geometry_paint = self.geometry.clone();
        let edge_layer = canvas(
            move |bounds, _, _| geometry.borrow_mut().canvas = bounds,
            move |_, _, window, _| {
                let g = geometry_paint.borrow();
                for (parent, child, color, dashed) in &edges {
                    let (Some(pb), Some(cb)) = (g.cards.get(parent), g.cards.get(child)) else { continue };
                    let start = point(pb.center().x, pb.bottom());
                    let tip = point(cb.center().x, cb.top());
                    let arrow = 10. * zoom;
                    let end = point(tip.x, tip.y - px(arrow));
                    let dy = f32::from(end.y - start.y);
                    // React Flow's default bezier control offset.
                    let off = px(if dy >= 0. { 0.5 * dy } else { 0.25 * 25. * (-dy).sqrt() });
                    let mut path = PathBuilder::stroke(px(2.5 * zoom));
                    if *dashed {
                        path = path.dash_array(&[px(3. * zoom), px(7. * zoom)]);
                    }
                    path.move_to(start);
                    path.cubic_bezier_to(end, point(start.x, start.y + off), point(end.x, end.y - off));
                    if let Ok(p) = path.build() {
                        window.paint_path(p, *color);
                    }
                    let mut head = PathBuilder::fill();
                    head.move_to(tip);
                    head.line_to(point(tip.x - px(arrow * 0.6), end.y));
                    head.line_to(point(tip.x + px(arrow * 0.6), end.y));
                    head.close();
                    if let Ok(p) = head.build() {
                        window.paint_path(p, *color);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let mut ordered = cards.clone();
        ordered.sort_by_key(|c| (Some(&c.id) == self.selected.as_ref(), self.drag_pos.as_ref().is_some_and(|d| d.0 == c.id)));
        let card_elements: Vec<AnyElement> = ordered.iter().map(|card| self.render_card(card, cx)).collect();
        div()
            .id("canvas")
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .bg(c(BG))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, _, _| s.gesture = Some(Gesture::Pan { last: e.position, moved: false })))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| s.on_move(e.position, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, window, cx| s.on_up(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, window, cx| s.on_up(window, cx)))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| s.on_scroll(e, cx)))
            .on_pinch(cx.listener(|s, e: &PinchEvent, _, cx| s.zoom_at(e.position, 1. + e.delta, cx)))
            .child(dots(zoom, pan))
            .child(edge_layer)
            .children(card_elements)
            .child(self.render_topbar(cx))
            .child(
                div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(
                    chip().id("tools").occlude().p(px(6.)).child(button("new-thread", "New thread", Kind::Primary, false, cx.listener(|s, _, window, cx| {
                        let parent = s.selected.clone();
                        s.open_dialog(parent, window, cx)
                    }))),
                ),
            )
    }

    fn render_card(&self, card: &ThreadCard, cx: &mut Context<Self>) -> AnyElement {
        let z = self.zoom;
        let s = |v: f32| px(v * z);
        let status = status_of(card);
        let owner = self.member(&card.owner_id);
        let mine = card.owner_id == self.my_id();
        let selected = self.selected.as_ref() == Some(&card.id);
        let done = status == Status::Done;
        let latest = card.facts.as_ref().and_then(|f| f.latest.clone());
        let progress = progress_of(card);
        let (id, id2) = (card.id.clone(), card.id.clone());
        let geometry = self.geometry.clone();
        let (cx0, cy0) = (card.x, card.y);
        div()
            .id(SharedString::from(format!("card-{}", card.id)))
            .absolute()
            .left(px(card.x as f32 * z + self.pan.x))
            .top(px(card.y as f32 * z + self.pan.y))
            .w(s(CARD_W))
            .flex()
            .flex_col()
            .bg(c(if done { DONE_BG } else { CARD }))
            .rounded(s(12.))
            .border_color(c(if selected { WIRE } else if mine { INK } else { LINE }))
            .map(|d| if selected { d.border_2() } else { d.border_1() })
            .when(status == Status::Dropped, |d| d.border_dashed())
            .when(card.closed.is_some(), |d| d.opacity(0.72))
            .shadow_lg()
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
                    .pt(s(9.))
                    .px(s(11.))
                    .pb(s(6.))
                    .child(avatar(owner, 22. * z))
                    .child(div().flex_1().min_w_0().truncate().text_size(s(14.5)).font_weight(FontWeight::SEMIBOLD).when(done, |d| d.line_through()).child(card.title.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(s(5.))
                            .text_size(s(12.))
                            .font_weight(FontWeight(650.))
                            .text_color(c(status_color(status)))
                            .when(status == Status::Working, |d| d.child(div().size(s(6.)).rounded_full().bg(c(WIRE))))
                            .child(status.label()),
                    ),
            )
            .when(!card.goal.is_empty(), |d| d.child(div().mx(s(11.)).mb(s(8.)).line_clamp(2).child(card.goal.clone())))
            .when_some(latest.clone(), |d, l| d.child(div().mx(s(8.)).px(s(10.)).py(s(7.)).rounded(s(9.)).bg(c(AGENT)).line_clamp(2).child(l.text)))
            .child(
                div()
                    .flex()
                    .gap(s(10.))
                    .pt(s(7.))
                    .px(s(11.))
                    .pb(s(9.))
                    .text_size(s(12.))
                    .text_color(c(MUTE))
                    .child(owner.map(|m| m.name.clone()).unwrap_or("Someone".into()))
                    .when_some(progress, |d, p| d.child(p))
                    .child(div().flex_1())
                    .when_some(latest, |d, l| d.child(ago(&l.at))),
            )
            .on_prepaint(move |bounds, _, _| {
                geometry.borrow_mut().cards.insert(id2, bounds);
            })
            .test_support()
            .into_any_element()
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.board.as_ref();
        let count = self.threads_on_board().len();
        let mut people: Vec<&Member> = board.map(|b| b.members.values().collect()).unwrap_or_default();
        people.sort_by_key(|m| (!self.online.contains(&m.id), m.name.to_lowercase()));
        let me = self.me.clone();
        let t3 = match &self.t3_status {
            T3Status::Connected => div().flex().items_center().gap(px(6.)).child(div().size(px(8.)).rounded_full().bg(c(OK))).child("T3 Code connected"),
            status => {
                let (text, label, id) = match status {
                    T3Status::NeedsAuth if self.signing_in => ("Waiting for T3 Code…", "Cancel", "t3-cancel"),
                    T3Status::NeedsAuth => ("T3 Code not connected", "Connect", "t3-connect"),
                    _ => ("T3 Code not connected", "Try again", "t3-retry"),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(8.)).rounded_full().bg(c(WARN)))
                    .child(text)
                    .child(button(id, label, Kind::Secondary, false, cx.listener(|s, _, _, cx| if s.signing_in { s.cancel_sign_in() } else { s.connect_t3(cx) })))
            }
        };
        div()
            .absolute()
            .top(px(14.))
            .left(px(14.))
            .right(px(14.))
            .flex()
            .justify_between()
            .items_start()
            .gap(px(12.))
            .child(
                chip()
                    .id("board-chip")
                    .occlude()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(8.))
                    .child(div().id("board-name").text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(board.map(|b| b.name.clone()).unwrap_or_default()).test_support())
                    .child(div().text_color(c(MUTE)).child(if self.live {
                        format!("{count} thread{}", if count == 1 { "" } else { "s" })
                    } else {
                        "Reconnecting…".into()
                    })),
            )
            .child(
                chip()
                    .id("people-chip")
                    .occlude()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .child(div().flex().items_center().children(people.into_iter().enumerate().map(|(i, m)| {
                        let online = self.online.contains(&m.id);
                        div()
                            .relative()
                            .when(i > 0, |d| d.ml(px(-6.)))
                            .rounded_full()
                            .border_2()
                            .border_color(c(CARD))
                            .when(!online, |d| d.opacity(0.4))
                            .child(avatar(Some(m), 26.))
                            .when(online, |d| d.child(div().absolute().right(px(-2.)).bottom(px(-2.)).size(px(9.)).rounded_full().bg(c(OK)).border_2().border_color(c(CARD))))
                    })))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(me.map(|m| m.name).unwrap_or_default()))
                    .child(div().text_size(px(13.)).text_color(c(MUTE)).child(t3))
                    .child(button("share-link", if self.copied { "Link copied" } else { "Share link" }, Kind::Primary, false, cx.listener(|s, _, _, cx| s.copy_link(cx)))),
            )
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.selected.clone().and_then(|id| self.card(&id)).expect("panel needs a card");
        let status = status_of(&card);
        let owner = self.member(&card.owner_id);
        let mine = card.owner_id == self.my_id();
        let who = if mine { "Your thread".to_string() } else { format!("{}'s thread", owner.map(|m| m.name.as_str()).unwrap_or("Someone")) };
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(avatar(owner, 22.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(who))
            .child(div().px(px(7.)).py(px(1.)).border_1().border_color(c(LINE)).rounded(px(6.)).text_size(px(12.)).text_color(c(status_color(status))).child(status.label()))
            .child(div().flex_1())
            .child(button("panel-close", "Close", Kind::Ghost, false, cx.listener(|s, _, window, cx| s.select(None, Some(window), cx))));
        let mut body = div().id("panel-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(20.)).p(px(16.)).text_size(px(13.5));
        if mine {
            body = body.child(self.render_fields(&card, cx));
        } else {
            body = body
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(card.title.clone()))
                .child(if card.goal.is_empty() {
                    div().text_color(c(MUTE)).child("No goal written.")
                } else {
                    div().text_size(px(15.)).child(card.goal.clone())
                })
                .when_some(card.closed.as_ref().filter(|c| c.as_ == CloseAs::Dropped).and_then(|c| c.reason.clone()), |d, r| d.child(div().text_color(c(MUTE)).child(format!("Dropped because: {r}"))));
        }
        let prs = card.facts.as_ref().map(|f| f.pull_requests.clone()).unwrap_or_default();
        if !prs.is_empty() {
            body = body.child(
                section("Pull requests").when_some(progress_of(&card), |d, p| d.child(div().text_color(c(MUTE)).child(p))).children(prs.into_iter().enumerate().map(|(i, pr)| {
                    let url = pr.url.clone();
                    let (label, color) = match pr.state {
                        PrState::Merged => ("merged", OK),
                        PrState::Open => ("open", WARN),
                        PrState::Closed => ("closed", MUTE),
                    };
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .id(SharedString::from(format!("pr-{i}")))
                                .cursor_pointer()
                                .text_color(c(WIRE))
                                .hover(|s| s.underline())
                                .child(format!("#{} {}", pr.number, pr.title.unwrap_or_default()))
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                        .child(div().text_color(c(color)).child(label))
                })),
            );
        }
        let latest = card.facts.as_ref().and_then(|f| f.latest.clone());
        body = body.child(section("Latest").child(match latest {
            Some(l) => div().id("panel-latest").px(px(10.)).py(px(8.)).rounded(px(9.)).bg(c(AGENT)).child(format!("{} · {}", l.text, ago(&l.at))).into_any_element(),
            None => div().text_color(c(MUTE)).child(if card.t3.is_some() { "Nothing yet." } else { "Not started yet." }).into_any_element(),
        }));
        if mine {
            body = body.child(self.render_t3_section(&card, cx));
            if status == Status::ReadyToFinish {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .p(px(10.))
                        .rounded(px(9.))
                        .bg(c(DONE_BG))
                        .child(div().flex_1().child("Looks finished. Mark done?"))
                        .child(button("banner-done", "Mark done", Kind::Primary, false, cx.listener(|s, _, _, cx| s.close_card(CloseAs::Done, cx)))),
                );
            }
            body = body.child(self.render_actions(&card, cx));
        }
        div().id("panel").occlude().w(px(PANEL_W)).flex_none().h_full().flex().flex_col().bg(c(CARD)).border_l_1().border_color(c(LINE)).child(bar).child(body)
    }

    fn render_fields(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.inputs.edit_title.read(cx).value().trim().to_string();
        let goal = self.inputs.edit_goal.read(cx).value().trim().to_string();
        let dirty = title != card.title || goal != card.goal;
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(field("Title", text_input("in-edit-title", &self.inputs.edit_title)))
            .child(field("Goal", text_area("in-edit-goal", &self.inputs.edit_goal)))
            .when(dirty, |d| d.child(div().flex().child(button("save-edits", "Save changes", Kind::Primary, title.is_empty(), cx.listener(|s, _, _, cx| s.save_edits(cx))))))
    }

    fn render_t3_section(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let s = section("T3 Code");
        if card.t3.is_some() {
            return s.child(div().flex().child(button("open-in-t3", "Open in T3 Code", Kind::Primary, false, cx.listener(|s, _, _, cx| s.open_in_t3(cx)))));
        }
        if self.t3_status != T3Status::Connected {
            return s.child(div().text_color(c(MUTE)).child("Connect T3 Code (top right) to start or attach a thread."));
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
                let projects: Vec<(String, String)> = self.projects.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
                let models: Vec<(String, String)> = self.models.iter().map(|m| (format!("{}/{}", m.instance_id, m.model), m.label.clone())).collect();
                s.child(self.picker_field(Picker::Project, "Project", project.map(|p| p.name).unwrap_or_default(), projects, cx))
                    .child(self.picker_field(Picker::Model, "Model", model.as_ref().map(|m| m.label.clone()).unwrap_or_default(), models, cx))
                    .child(div().text_color(c(MUTE)).text_size(px(12.5)).child("The goal and what it is part of become the first message."))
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
                let matches: Vec<_> = self.threads.iter().filter(|t| !attached.contains(&t.thread_id) && t.title.to_lowercase().contains(query.trim())).take(30).cloned().collect();
                let list = div().id("thread-list").flex().flex_col().max_h(px(280.)).overflow_y_scroll().border_1().border_color(c(LINE)).rounded(px(8.));
                let list = if matches.is_empty() {
                    list.child(div().p(px(10.)).text_color(c(MUTE)).child("No threads match."))
                } else {
                    list.children(matches.into_iter().enumerate().map(|(i, t)| {
                        let updated = ago(&t.updated_at);
                        let title = t.title.clone();
                        div()
                            .id(SharedString::from(format!("thread-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(10.))
                            .py(px(7.))
                            .when(i > 0, |d| d.border_t_1().border_color(c(LINE)))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(HOVER)))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(div().flex_none().text_size(px(12.)).text_color(c(MUTE)).child(updated))
                            .on_click(cx.listener(move |s, _, _, cx| s.attach(t.clone(), cx)))
                            .test_support()
                    }))
                };
                s.child(field("Find a thread", text_input("in-search", &self.inputs.search))).child(list)
            }
        }
    }

    fn picker_field(&self, which: Picker, label: &'static str, value: String, options: Vec<(String, String)>, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.picker == Some(which);
        let prefix = if which == Picker::Project { "project" } else { "model" };
        let trigger = div()
            .id(SharedString::from(format!("pick-{prefix}")))
            .flex()
            .items_center()
            .px(px(9.))
            .py(px(7.))
            .bg(c(CARD))
            .border_1()
            .border_color(c(if open { WIRE } else { LINE }))
            .rounded(px(8.))
            .cursor_pointer()
            .child(div().flex_1().truncate().child(value))
            .child(div().text_color(c(MUTE)).child(if open { "▴" } else { "▾" }))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.picker = if s.picker == Some(which) { None } else { Some(which) };
                cx.notify()
            }))
            .test_support();
        let list = open.then(|| {
            div().id(SharedString::from(format!("{prefix}-options"))).flex().flex_col().max_h(px(220.)).overflow_y_scroll().border_1().border_color(c(LINE)).rounded(px(8.)).children(
                options.into_iter().enumerate().map(|(i, (key, label))| {
                    div()
                        .id(SharedString::from(format!("{prefix}-opt-{i}")))
                        .px(px(10.))
                        .py(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(HOVER)))
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            match which {
                                Picker::Project => s.project = Some(key.clone()),
                                Picker::Model => s.model = s.models.iter().find(|m| format!("{}/{}", m.instance_id, m.model) == key).cloned(),
                            }
                            s.picker = None;
                            cx.notify()
                        }))
                        .test_support()
                }),
            )
        });
        field(label, div().flex().flex_col().gap(px(4.)).child(trigger).children(list))
    }

    fn render_actions(&self, card: &ThreadCard, cx: &mut Context<Self>) -> impl IntoElement {
        let row = div().flex().flex_wrap().items_center().gap(px(8.)).pt(px(12.)).border_t_1().border_color(c(LINE));
        let row = if card.closed.is_some() {
            row.child(button("reopen", "Reopen", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.reopen(cx))))
        } else if self.dropping {
            row.child(div().w_full().child(field("Why drop it?", text_input("in-reason", &self.inputs.reason))))
                .child(button("drop-confirm", "Drop thread", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.close_card(CloseAs::Dropped, cx))))
                .child(button("drop-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                    s.dropping = false;
                    cx.notify()
                })))
        } else {
            row.child(button("mark-done", "Mark done", Kind::Primary, false, cx.listener(|s, _, _, cx| s.close_card(CloseAs::Done, cx))))
                .child(button("drop", "Drop", Kind::Secondary, false, cx.listener(|s, _, window, cx| {
                    s.dropping = true;
                    s.inputs.reason.update(cx, |r, cx| r.focus(window, cx));
                    cx.notify()
                })))
        };
        let id = card.id.clone();
        row.child(div().flex_1()).child(button("new-child", "New child thread", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_dialog(Some(id.clone()), window, cx))))
    }

    fn render_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let parent = self.dialog.clone().flatten().and_then(|id| self.card(&id)).map(|c| c.title);
        let empty = self.inputs.title.read(cx).value().trim().is_empty();
        div()
            .id("scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0a0a0d99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.dialog = None;
                cx.notify()
            }))
            .child(
                div()
                    .id("new-thread-dialog")
                    .w(px(440.))
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .bg(c(CARD))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("New thread"))
                    .child(field("Title", text_input("in-title", &self.inputs.title)))
                    .child(field("Goal", text_area("in-goal", &self.inputs.goal)))
                    .child(div().text_size(px(12.5)).text_color(c(MUTE)).child(match parent {
                        Some(p) => format!("Part of: {p}"),
                        None => "Part of: nothing (top level)".into(),
                    }))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("dlg-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                s.dialog = None;
                                cx.notify()
                            })))
                            .child(button("dlg-add", "Add to board", Kind::Primary, empty, cx.listener(|s, _, window, cx| s.add_card(window, cx)))),
                    ),
            )
    }

    fn on_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let zoom = self.zoom;
        match &mut self.gesture {
            Some(Gesture::Pan { last, moved }) => {
                let d = pos - *last;
                if !*moved && f32::from(d.x.abs() + d.y.abs()) < 3. {
                    return;
                }
                *moved = true;
                self.pan.x += f32::from(d.x);
                self.pan.y += f32::from(d.y);
                *last = pos;
            }
            Some(Gesture::Card { id, start, origin, moved }) => {
                let d = pos - *start;
                if !*moved && f32::from(d.x.abs() + d.y.abs()) < 3. {
                    return;
                }
                *moved = true;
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
        if e.modifiers.platform || e.modifiers.control {
            self.zoom_at(e.position, (1. + d.y * 0.01).clamp(0.5, 1.5), cx);
        } else {
            self.pan.x += d.x;
            self.pan.y += d.y;
            cx.notify();
        }
    }

    fn zoom_at(&mut self, pos: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let origin = self.geometry.borrow().canvas.origin;
        let p = point(f32::from(pos.x - origin.x), f32::from(pos.y - origin.y));
        let zoom = (self.zoom * factor).clamp(0.2, 2.);
        let k = zoom / self.zoom;
        self.pan = point(p.x - (p.x - self.pan.x) * k, p.y - (p.y - self.pan.y) * k);
        self.zoom = zoom;
        cx.notify();
    }
}
