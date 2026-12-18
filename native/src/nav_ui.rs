// The map-first frame: a sidebar with two places (Map, Inbox), the map's own bar (Tree | By person, Sources),
// the Sources drawer grouped by where each item came from, and the header's ⋯ menu for the rarely used actions.
// Old view ids stay on their new homes (view-lanes on "By person", view-for-you/questions/decisions on the Inbox
// tabs, view-context/view-screens in the Sources drawer), so the e2e and muscle memory still find them.
use crate::app::{BoardView, CollabCore};
use crate::board::{ContextItem, ContextSource, MapSource};
use crate::paste::group_of;
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, RAIL_W, HEADER_H, TEXT, button, c, h_label};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Default)]
pub struct NavUi {
    pub sources_open: bool,
    pub header_menu: bool,
    pub card_menu: bool,
    pub scope_open: bool,
    /// The Inbox tab last shown, so "Inbox" reopens where the person left it.
    pub inbox: Option<BoardView>,
}

/// One row of the Sources drawer.
pub struct SourceRow {
    pub id: String,
    pub title: String,
    pub note: String,
}

/// Drawer groups in this order; anything else files under its own name after them.
const ORDER: [&str; 8] = ["Notion", "Google Drive", "Figma", "Linear", "Slack", "GitHub", "Links", "Files"];

pub fn is_inbox(view: BoardView) -> bool {
    matches!(view, BoardView::ForYou | BoardView::Questions | BoardView::Decisions)
}

impl CollabCore {
    /// The board's context grouped by source: pasted links, files and context maps.
    pub fn source_groups(&self) -> Vec<(&'static str, Vec<SourceRow>)> {
        let Some(board) = self.board.as_ref() else { return Vec::new() };
        let mut groups: Vec<(&'static str, Vec<SourceRow>)> = ORDER.iter().map(|g| (*g, Vec::new())).collect();
        let mut push = |group: &'static str, row: SourceRow| {
            if let Some(g) = groups.iter_mut().find(|(name, _)| *name == group) {
                g.1.push(row);
            }
        };
        for item in board.contexts.values() {
            let place = match item.thread_card_id() {
                Some(card) => self.card(card).map(|c| format!("on {}", c.title)).unwrap_or_else(|| "on a thread".into()),
                None => "whole board".into(),
            };
            match item {
                ContextItem::Link { id, title, source, via, .. } => {
                    let how = match via {
                        Some(crate::board::ContextVia::Mcp) => "read with MCP",
                        Some(crate::board::ContextVia::Browser) => "read from Chrome",
                        Some(crate::board::ContextVia::Web) => "read from the web",
                        _ => "link only",
                    };
                    push(group_of(*source), SourceRow { id: id.clone(), title: title.clone(), note: format!("{how} · {place}") });
                }
                ContextItem::File { id, name, .. } => push("Files", SourceRow { id: id.clone(), title: name.clone(), note: place }),
            }
        }
        for map in board.maps.values() {
            let group = match map.source {
                MapSource::Notion => group_of(ContextSource::Notion),
                MapSource::Gdoc => group_of(ContextSource::GoogleDrive),
                MapSource::Figma => group_of(ContextSource::Figma),
                MapSource::File => "Files",
            };
            push(group, SourceRow { id: map.id.clone(), title: map.title.clone(), note: "context map".into() });
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        groups
    }

    /// "Notion 2 · Figma 1 · Links 3", or "Sources" when there is nothing yet.
    pub fn sources_summary(&self) -> String {
        let parts: Vec<String> = self.source_groups().iter().map(|(g, rows)| format!("{g} {}", rows.len())).collect();
        if parts.is_empty() { "Sources".into() } else { parts.join(" · ") }
    }

    pub fn open_inbox(&mut self, cx: &mut Context<Self>) {
        let tab = self.nav.inbox.unwrap_or(BoardView::ForYou);
        self.set_view(tab, cx);
    }

    fn nav_entry(&self, id: &'static str, label: &'static str, on: bool, badge: usize, go: fn(&mut CollabCore, &mut Context<CollabCore>), cx: &mut Context<Self>) -> impl IntoElement {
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
            .on_click(cx.listener(move |s, _, _, cx| go(s, cx)))
            .test_support()
    }

    /// The sidebar's two places.
    pub fn render_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(self.nav_entry("view-map", "Map", !is_inbox(self.view), 0, |s, cx| s.set_view(BoardView::Map, cx), cx))
            .child(self.nav_entry("view-inbox", "Inbox", is_inbox(self.view), self.needs_you_count(), |s, cx| s.open_inbox(cx), cx))
            .into_any_element()
    }

    fn tab(&self, id: &'static str, label: String, on: bool, go: BoardView, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(id)
            .px(px(10.))
            .py(px(5.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_color(c(if on { TEXT } else { MUTED }))
            .when(on, |d| d.bg(c(RAISED)))
            .when(!on, |d| d.hover(|s| s.text_color(c(TEXT))))
            .child(label)
            .on_click(cx.listener(move |s, _, _, cx| s.set_view(go, cx)))
            .test_support()
            .into_any_element()
    }

    /// Inbox: Needs you | Questions | Decisions, above the tab's own page.
    pub fn render_inbox_page(&self, page: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let needs = self.needs_you_count();
        let open_q = self.board.as_ref().map_or(0, crate::ledger::open_count);
        let decisions = self.board.as_ref().map_or(0, |b| b.decisions.len());
        let count = |word: &str, n: usize| if n > 0 { format!("{word} {n}") } else { word.to_string() };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("inbox-tabs")
                    .flex_none()
                    .flex()
                    .gap(px(4.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(c(LINE))
                    .child(self.tab("view-for-you", count("Needs you", needs), self.view == BoardView::ForYou, BoardView::ForYou, cx))
                    .child(self.tab("view-questions", count("Questions", open_q), self.view == BoardView::Questions, BoardView::Questions, cx))
                    .child(self.tab("view-decisions", count("Decisions", decisions), self.view == BoardView::Decisions, BoardView::Decisions, cx))
                    .test_support(),
            )
            .child(div().flex_1().min_h_0().flex().child(page))
            .into_any_element()
    }

    /// Tree | By person, and the Sources pill. Shown on the map and on the by-person view.
    pub fn render_map_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let toggle = |id: &'static str, label: &'static str, on: bool, go: BoardView, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(c(if on { GROUND } else { MUTED }))
                .when(on, |d| d.bg(c(TEXT)))
                .when(!on, |d| d.hover(|s| s.text_color(c(TEXT))))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| s.set_view(go, cx)))
                .test_support()
        };
        div()
            .id("map-bar")
            .occlude()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .child(toggle("map-tree", "Tree", self.view == BoardView::Map, BoardView::Map, cx))
                    .child(toggle("view-lanes", "By person", self.view == BoardView::Lanes, BoardView::Lanes, cx)),
            )
            .child(
                div()
                    .id("sources-pill")
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(if self.nav.sources_open { MUTED } else { LINE }))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .child(self.sources_summary())
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.nav.sources_open = !s.nav.sources_open;
                        cx.notify()
                    }))
                    .test_support(),
            )
            .into_any_element()
    }

    /// The Sources drawer: every source with what came from it, then the full Context page and Screens.
    pub fn render_sources_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let groups = self.source_groups();
        let empty = groups.is_empty();
        let link_row = |id: &'static str, label: String, go: BoardView, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(c(RAISED)))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.nav.sources_open = false;
                    s.set_view(go, cx)
                }))
                .test_support()
        };
        div()
            .absolute()
            .top(px(HEADER_H + 52.))
            .left(px(RAIL_W + 16.))
            .child(
                div()
                    .id("sources-drawer")
                    .occlude()
                    .w(px(360.))
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .p(px(14.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Sources"))
                            .child(button("sources-close", "Close", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                s.nav.sources_open = false;
                                cx.notify()
                            }))),
                    )
                    .when(empty, |d| d.child(div().text_color(c(MUTED)).child("Nothing yet. Paste a link on the map: Notion, Figma, Drive or any page.")))
                    .children(groups.into_iter().map(|(group, rows)| {
                        let key = group.to_lowercase().replace(' ', "-");
                        div()
                            .id(SharedString::from(format!("sources-group-{key}")))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(h_label(format!("{group} · {}", rows.len())))
                            .children(rows.into_iter().map(|r| {
                                div()
                                    .id(SharedString::from(format!("sources-item-{}", r.id)))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(7.))
                                    .bg(c(GROUND))
                                    .child(div().truncate().child(r.title))
                                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(r.note))
                                    .test_support()
                            }))
                            .test_support()
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .border_t_1()
                            .border_color(c(LINE))
                            .pt(px(8.))
                            .child(link_row("view-context", "All context and sharing".into(), BoardView::Context, cx))
                            .child(link_row("view-screens", format!("Screens · {}", self.screen_frames().len()), BoardView::Screens, cx)),
                    )
                    .test_support(),
            )
            .into_any_element()
    }

    /// The header's ⋯ menu: Sync with T3 Code, the board's project, Boards, and the room.
    pub fn render_header_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let on_board = self.board.is_some();
        let room_label = if self.is_using_custom_room() { "Own room" } else { "Room" };
        div()
            .absolute()
            .top(px(HEADER_H - 2.))
            .right(px(12.))
            .child(
                div()
                    .id("header-menu")
                    .occlude()
                    .w(px(280.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(12.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE))
                    .rounded(px(10.))
                    .shadow_lg()
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.nav.header_menu = false;
                        cx.notify()
                    }))
                    .when(on_board, |d| d.child(self.render_board_project(cx)).children(self.render_import_sync(cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .when(on_board, |d| {
                                d.child(button("switch-boards", "Boards", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                    s.nav.header_menu = false;
                                    s.leave_current_room(cx)
                                })))
                            })
                            .child(button("room-settings-btn", room_label, Kind::Ghost, false, cx.listener(|s, _, window, cx| {
                                s.nav.header_menu = false;
                                s.open_room_settings(window, cx)
                            }))),
                    )
                    .test_support(),
            )
            .into_any_element()
    }
}
