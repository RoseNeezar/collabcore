//! Import from T3 Code: the offer on the Boards screen, the import sheet, and the sync line on a board.
use crate::app::*;
use crate::import::{Offer, chats_word, status_word};
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, TEXT, WARN, ago, button, c, modal_card, scroll_box, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const PRIVACY: &str = "Your teammates see titles and status. The chat stays on your machine.";
const STAYS: &str = "Chats stay stored in T3 Code. CollabCore shows and drives them, so keep T3 Code installed.";

fn tick(on: bool, enabled: bool) -> Div {
    div()
        .flex_none()
        .size(px(14.))
        .rounded(px(4.))
        .border_1()
        .border_color(c(if on { TEXT } else { LINE }))
        .when(on, |d| d.bg(c(TEXT)))
        .when(!enabled, |d| d.opacity(0.4))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .text_color(c(GROUND))
        .when(on, |d| d.child("✓"))
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(c(MUTED)).child(text.into())
}

fn question(text: &'static str) -> Div {
    div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).child(text)
}

fn row(id: String, enabled: bool) -> Stateful<Div> {
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(7.))
        .border_b_1()
        .border_color(c(LINE))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(c(RAISED))))
}

impl CollabCore {
    /// The question on the Boards screen: bring T3 Code's chats in?
    pub fn render_import_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let offer = self.import_offer()?;
        let text = match offer {
            Offer::Count(n) => format!("You have {} in T3 Code. Bring them into CollabCore?", chats_word(n)),
            Offer::Connect => "Bring your T3 Code chats into CollabCore? First, connect T3 Code.".into(),
        };
        Some(
            div()
                .id("import-offer")
                .w(px(480.))
                .flex_none()
                .mb(px(14.))
                .p(px(18.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .bg(c(PANEL))
                .border_1()
                .border_color(c(LINE))
                .rounded(px(12.))
                .child(div().id("import-offer-text").text_size(px(14.)).child(text).test_support())
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("import-offer-go", "Import", Kind::Primary, false, cx.listener(|s, _, window, cx| s.open_import(window, cx))))
                        .child(button("import-offer-later", "Not now", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.import_not_now(cx)))),
                )
                .test_support()
                .into_any_element(),
        )
    }

    /// On a board with a project: how many chats are new in T3 Code, and the Sync button.
    pub fn render_import_sync(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        board.project.as_ref()?;
        if !self.connection.connected() {
            return None;
        }
        let n = self.new_here().len();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .pt(px(8.))
                .when(n > 0, |d| d.child(div().id("imp-sync-line").text_size(px(12.)).text_color(c(MUTED)).child(if n == 1 { "1 new chat in T3 Code".to_string() } else { format!("{n} new chats in T3 Code") }).test_support()))
                .child(div().flex().child(button("imp-sync", "Sync with T3 Code", Kind::Secondary, self.imp.run.is_some(), cx.listener(|s, _, window, cx| s.open_sync(window, cx)))))
                .into_any_element(),
        )
    }

    pub fn render_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.imp.run.is_some();
        let body = if self.imp.step == 1 { self.render_import_projects(cx) } else { self.render_import_chats(cx) };
        div()
            .id("imp-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0c0f99))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| s.close_import(cx)))
            .child(
                modal_card("Bring in your T3 Code chats", 560., 22., 14., 17.)
                    .id("imp-sheet")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(body)
                    .when_some(self.imp.message.clone(), |d, m| d.child(div().id("imp-message").text_size(px(12.5)).text_color(c(WARN)).child(m).test_support()))
                    .when(running, |d| {
                        let (done, total) = self.imp.run.as_ref().map(|r| (r.done, r.total)).unwrap_or_default();
                        d.child(div().id("imp-progress").text_size(px(12.5)).child(format!("Bringing in {done} of {total}…")).test_support())
                    }),
            )
            .test_support()
            .into_any_element()
    }

    fn render_import_projects(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.import_projects();
        let list = scroll_box("imp-projects", 320.).children(rows.iter().enumerate().map(|(i, p)| {
            let on = self.imp.picked.contains(&p.id);
            let id = p.id.clone();
            row(format!("imp-project-{i}"), true)
                .on_click(cx.listener(move |s, _, _, cx| {
                    if !s.imp.picked.remove(&id) {
                        s.imp.picked.insert(id.clone());
                    }
                    cx.notify()
                }))
                .child(tick(on, true))
                .child(div().flex_1().min_w_0().truncate().child(p.title.clone()))
                .child(muted(format!("{} · {}", chats_word(p.chats), ago(&p.last))))
                .test_support()
        }));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(question("Which T3 Code projects?"))
            .child(if rows.is_empty() { muted("No chats in T3 Code yet.").into_any_element() } else { list.into_any_element() })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("imp-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.close_import(cx))))
                    .child(button("imp-next", "Next", Kind::Primary, self.imp.picked.is_empty(), cx.listener(|s, _, _, cx| {
                        s.import_next();
                        cx.notify()
                    }))),
            )
            .into_any_element()
    }

    fn render_import_chats(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.imp.run.is_some();
        let rows = self.import_chats(cx);
        let count = rows.iter().filter(|r| r.ticked).count();
        let list = scroll_box("imp-chats", 300.).children(rows.into_iter().map(|r| {
            let enabled = r.on.is_none() && !running;
            let id = r.thread.thread_id.clone();
            let detail = match &r.on {
                Some(b) => format!("Already on {b}"),
                None => format!("{} · {}", status_word(&r.thread.status), ago(&r.thread.updated_at)),
            };
            row(format!("imp-chat-{}", r.thread.thread_id), enabled)
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |s, _, _, cx| {
                        if !s.imp.ticked.remove(&id) {
                            s.imp.ticked.insert(id.clone());
                        }
                        cx.notify()
                    }))
                })
                .child(tick(r.ticked, enabled))
                .child(div().flex_1().min_w_0().truncate().when(!enabled, |d| d.text_color(c(MUTED))).child(r.thread.title.clone()))
                .child(muted(detail))
                .test_support()
        }));
        let here_ok = self.can_use_this_board();
        let board_name = self.board.as_ref().map(|b| b.name.clone()).unwrap_or_default();
        let dest = |id: &'static str, label: String, on: bool, here: bool| {
            row(id.into(), !running)
                .border_b_0()
                .rounded(px(7.))
                .when(!running, |d| {
                    d.on_click(cx.listener(move |s, _, _, cx| {
                        s.imp.this_board = here;
                        cx.notify()
                    }))
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(14.))
                        .rounded_full()
                        .border_1()
                        .border_color(c(if on { TEXT } else { LINE }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| d.child(div().size(px(6.)).rounded_full().bg(c(TEXT)))),
                )
                .child(label)
                .test_support()
        };
        let label = if count == 0 { "Import".to_string() } else { format!("Import {}", chats_word(count)) };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(question(if self.imp.sync { "Which new chats?" } else { "Which chats?" }))
            .child(text_input("imp-search", &self.inputs.imp_search))
            .child(list)
            .when(here_ok && !self.imp.sync, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(question("Where should they go?").pb(px(4.)))
                        .child(dest("imp-dest-new", "A new board for each project".into(), !self.imp.this_board, false))
                        .child(dest("imp-dest-here", format!("This board ({board_name})"), self.imp.this_board, true)),
                )
            })
            .child(div().flex().flex_col().gap(px(3.)).child(muted(STAYS)).child(muted(PRIVACY)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(!self.imp.sync, |d| {
                        d.child(button("imp-back", "Back", Kind::Ghost, running, cx.listener(|s, _, _, cx| {
                            s.imp.step = 1;
                            s.imp.message = None;
                            cx.notify()
                        })))
                    })
                    .child(button("imp-cancel", "Cancel", Kind::Ghost, running, cx.listener(|s, _, _, cx| s.close_import(cx))))
                    .child(button("imp-go", label, Kind::Primary, count == 0 || running, cx.listener(|s, _, _, cx| s.start_import(cx)))),
            )
            .into_any_element()
    }
}
