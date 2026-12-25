// A screen at full size: the frame image as a canvas with regions on it, the panel beside it, and the region editor.
use crate::app::CollabCore;
use crate::board::{Region, status_of};
use crate::screens::{RegionView, ScreenFrame, ScreenGesture, whole};
use crate::tree;
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, TEXT, WARN, avatar, button, c, chip, glyph, h_label, mono, shape_of, status_line, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const SIDE_W: f32 = 300.;
const INK: u32 = 0x14161b;

fn tint(color: u32, alpha: u8) -> Rgba {
    rgba((color << 8) | alpha as u32)
}

impl CollabCore {
    /// A screen at full size: its image with the parts on it, and beside it the threads, APIs and questions.
    pub(crate) fn render_screen(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_frame_images(cx);
        let frame = self.current_frame();
        div()
            .id("screens")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| s.drop_files(paths.paths(), None, cx)))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(self.render_screen_canvas(frame.as_ref(), cx)))
            .children(frame.map(|f| self.render_screen_side(&f, cx)))
            .test_support()
            .into_any_element()
    }

    fn render_screen_side(&self, f: &ScreenFrame, cx: &mut Context<Self>) -> AnyElement {
        let col = div()
            .id("screen-side")
            .w(px(SIDE_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            .p(px(16.))
            .bg(c(PANEL))
            .border_l_1()
            .border_color(c(LINE))
            .overflow_y_scroll();
        if let Some(editor) = self.render_region_editor(cx) {
            return col.child(editor).test_support().into_any_element();
        }
        let Some(b) = self.board.as_ref() else { return col.into_any_element() };
        let group = |label: &'static str| div().flex().flex_col().gap(px(8.)).child(h_label(label));
        let threads = tree::frame_threads(b, &f.map_id, &f.id);
        let (map, id) = (f.map_id.clone(), f.id.clone());
        let threads = if threads.is_empty() {
            let start = button("screen-start", "Start", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.start_frame(&map, &id, cx)));
            group("Thread").child(div().text_color(c(MUTED)).child("Nobody builds this screen yet.")).when(!f.removed, |d| d.child(div().flex().child(start)))
        } else {
            group(if threads.len() == 1 { "Thread" } else { "Threads" }).children(threads.into_iter().map(|card| {
                let id = card.id.clone();
                div()
                    .id(SharedString::from(format!("screen-thread-{}", card.id)))
                    .flex()
                    .items_start()
                    .gap(px(9.))
                    .p(px(10.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(c(LINE))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)))
                    .child(avatar(self.member(card.driver()), 20.))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(div().line_clamp(2).text_ellipsis().child(card.title.clone())).child(status_line(status_of(&card), self.drives(&card), 12., 8.)))
                    .on_click(cx.listener(move |s, _, _, cx| s.open_card(id.clone(), cx)))
                    .test_support()
            }))
        };
        let endpoints = tree::frame_endpoints(b, &f.map_id, &f.id);
        let questions = tree::frame_questions(b, &f.map_id, &f.id);
        col.child(threads)
            .when(!endpoints.is_empty(), |d| {
                d.child(group("APIs").child(div().id("screen-apis").flex().flex_col().gap(px(5.)).font_family(mono(cx)).text_size(px(12.)).children(endpoints.into_iter().map(|e| div().child(e))).test_support()))
            })
            .when(!questions.is_empty(), |d| {
                d.child(group("Questions").children(questions.into_iter().map(|q| {
                    let id = q.id.clone();
                    div()
                        .id(SharedString::from(format!("screen-question-{}", q.id)))
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(q.ask.quote.clone())
                        .on_click(cx.listener(move |s, _, _, cx| s.show_questions(Some(id.clone()), cx)))
                        .test_support()
                })))
            })
            .when(!f.summary.is_empty(), |d| d.child(group("What it shows").child(div().id("screen-summary").text_color(c(MUTED)).child(f.summary.clone()).test_support())))
            .when(!f.removed && self.may_edit_region(None), |d| d.child(div().text_size(px(12.)).text_color(c(MUTED)).child("Drag on the screen to give one part of it to a thread.")))
            .test_support()
            .into_any_element()
    }

    fn render_screen_canvas(&self, f: Option<&ScreenFrame>, cx: &mut Context<Self>) -> AnyElement {
        let geom = self.screens.geom.clone();
        let probe = canvas(
            move |bounds, window, _| {
                let mut g = geom.borrow_mut();
                if *g != bounds {
                    *g = bounds;
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let can_draw = f.is_some_and(|f| !f.removed) && self.may_edit_region(None);
        let mut area = div()
            .id("screen-canvas")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(c(GROUND))
            .when(can_draw, |d| d.cursor(CursorStyle::Crosshair))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, _, cx| s.screen_mouse_down(e.position, cx)))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| s.screen_mouse_move(e.position, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, window, cx| s.screen_mouse_up(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, window, cx| s.screen_mouse_up(window, cx)))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| s.screen_scroll(e, cx)))
            .child(probe);
        let Some(f) = f else {
            return area
                .child(div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(c(MUTED)).child("This screen is gone from the board."))
                .test_support()
                .into_any_element();
        };
        let cb = *self.screens.geom.borrow();
        let Some(rect) = self.screen_image_rect(self.current_dims(f)) else { return area.test_support().into_any_element() };
        let (ox, oy) = (f32::from(rect.origin.x - cb.origin.x), f32::from(rect.origin.y - cb.origin.y));
        let (w, h) = (f32::from(rect.size.width), f32::from(rect.size.height));
        let frame = match self.frame_png(f) {
            Some(p) => div().absolute().left(px(ox)).top(px(oy)).w(px(w)).h(px(h)).shadow_lg().child(img(p).size_full().object_fit(ObjectFit::Fill)),
            None => div()
                .absolute()
                .left(px(ox))
                .top(px(oy))
                .w(px(w))
                .h(px(h))
                .border_1()
                .border_color(c(LINE))
                .bg(c(PANEL))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(c(MUTED))
                .child("The image is not on this computer yet."),
        };
        area = area.child(frame);
        // A thread that builds the whole screen shows in the panel, not as a frame around everything.
        let on_frame = |r: &&Region| r.map_id == f.map_id && r.frame_id == f.id && !whole(r);
        let mut regions: Vec<RegionView> = self.board.as_ref().map(|b| b.regions.values().filter(on_frame).map(|r| self.region_view(r)).collect()).unwrap_or_default();
        // The small ones on top, so each one can be clicked.
        regions.sort_by(|a, b| (b.region.w * b.region.h).total_cmp(&(a.region.w * a.region.h)));
        for v in &regions {
            area = area.child(self.render_region(v, (ox, oy, w, h), cx));
        }
        for v in &regions {
            let r = &v.region;
            area = area.children(self.region_pins(r, (ox + r.x as f32 * w, oy + r.y as f32 * h, r.w as f32 * w, r.h as f32 * h), cx));
        }
        if let Some(ScreenGesture::Draw { start, cur }) = &self.screens.gesture {
            let (x0, y0) = (f32::from(start.x.min(cur.x) - cb.origin.x), f32::from(start.y.min(cur.y) - cb.origin.y));
            let (x1, y1) = (f32::from(start.x.max(cur.x) - cb.origin.x), f32::from(start.y.max(cur.y) - cb.origin.y));
            area = area.child(div().absolute().left(px(x0)).top(px(y0)).w(px(x1 - x0)).h(px(y1 - y0)).border_2().border_color(c(TEXT)).bg(tint(0xffffff, 0x1c)));
        }
        if f.removed {
            area = area.child(
                div()
                    .id("screen-removed")
                    .absolute()
                    .top(px(10.))
                    .left(px(10.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(WARN))
                    .text_size(px(12.))
                    .text_color(c(WARN))
                    .child("This screen was removed in Figma. This is its last picture.")
                    .test_support(),
            );
        }
        area.test_support().into_any_element()
    }

    fn render_region(&self, v: &RegionView, img: (f32, f32, f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let r = &v.region;
        let rect = match &self.screens.gesture {
            Some(ScreenGesture::Region { id, cur, moved: true, .. }) if id == &r.id => *cur,
            _ => [r.x, r.y, r.w, r.h],
        };
        let (ox, oy, w, h) = img;
        let (x, y) = (ox + rect[0] as f32 * w, oy + rect[1] as f32 * h);
        let (rw, rh) = (rect[2] as f32 * w, rect[3] as f32 * h);
        let selected = self.screens.region.as_deref() == Some(r.id.as_str());
        let editable = self.may_edit_region(r.card_id.as_deref());
        let col = v.color;
        let (id1, id2, id3) = (r.id.clone(), r.id.clone(), r.id.clone());
        let mut label = format!("{} · {}", r.label, v.word);
        if let Some(a) = &v.assignee {
            label.push_str(&format!(" · {a}"));
        }
        let shape = v.status.map(shape_of);
        let chip_el = div()
            .id(SharedString::from(format!("region-chip-{}", r.id)))
            .absolute()
            .left(px(-2.))
            .top(px(-25.))
            .h(px(22.))
            .max_w(px((rw + 140.).max(160.)))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(5.))
            .bg(c(col))
            .text_color(c(INK))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .when(selected, |d| d.border_1().border_color(c(TEXT)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    s.region_mouse_down(id1.clone(), e.position, false);
                }),
            )
            .when_some(shape, |d, sh| d.child(glyph(sh, 9., c(INK))))
            .when(shape.is_none(), |d| d.child(div().size(px(8.)).rounded(px(1.)).border_1().border_color(c(INK))))
            .child(div().truncate().child(label))
            .test_support();
        let mut el = div()
            .id(SharedString::from(format!("region-{}", r.id)))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(rw))
            .h(px(rh))
            .border_color(c(col))
            .bg(tint(col, if selected { 0x40 } else { 0x2a }))
            .when(selected, |d| d.border_3())
            .when(!selected, |d| d.border_2())
            .cursor(if editable { CursorStyle::OpenHand } else { CursorStyle::PointingHand })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    s.region_mouse_down(id2.clone(), e.position, false);
                }),
            )
            // A dark hairline inside the status outline keeps it readable on light screens.
            .child(div().absolute().inset_0().border_1().border_color(tint(0x000000, 0x99)))
            .child(chip_el);
        if selected && editable {
            el = el.child(
                div()
                    .id(SharedString::from(format!("region-size-{}", r.id)))
                    .absolute()
                    .right(px(-6.))
                    .bottom(px(-6.))
                    .size(px(12.))
                    .rounded(px(2.))
                    .bg(c(TEXT))
                    .border_1()
                    .border_color(c(INK))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            s.region_mouse_down(id3.clone(), e.position, true);
                        }),
                    )
                    .test_support(),
            );
        }
        el.test_support().into_any_element()
    }

    fn render_region_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.screens.region.clone()?;
        let b = self.board.as_ref()?;
        let r = b.regions.get(&id)?;
        let v = self.region_view(r);
        let editable = self.may_edit_region(r.card_id.as_deref());
        let frame_gone = !b.maps.get(&r.map_id).is_some_and(|m| m.items.contains_key(&r.frame_id));
        let mut col = div()
            .id("region-editor")
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(c(v.color))
            .bg(c(PANEL));
        let shape = v.status.map(shape_of);
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(12.))
                        .text_color(c(TEXT))
                        .child(div().size(px(10.)).rounded(px(2.)).bg(c(v.color)))
                        .when_some(shape, |d, sh| d.child(glyph(sh, 10., c(TEXT))))
                        .child(div().id("region-status").child(match &v.assignee {
                            Some(a) => format!("{} · {a}", v.word),
                            None => v.word.to_string(),
                        }).test_support()),
                )
                .child(button("region-close", "Close", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.close_region(cx)))),
        );
        let draft = self.screens.draft.as_ref().filter(|d| d.id == id);
        let thread_card = r.card_id.as_deref().and_then(|c| self.card(c)).filter(|c| self.drives(c) && c.t3.is_some());
        if !editable || frame_gone || draft.is_none() {
            col = col.child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(r.label.clone()));
            if let Some(t) = &v.card_title {
                col = col.child(div().text_size(px(12.)).text_color(c(MUTED)).child(format!("Thread: {t}")));
            }
            col = col.child(h_label("APIs it needs"));
            col = col.child(if r.endpoints.is_empty() {
                div().text_size(px(12.)).text_color(c(MUTED)).child("None listed")
            } else {
                div().flex().flex_wrap().gap(px(4.)).children(r.endpoints.iter().map(|e| chip(e.clone(), 1.)))
            });
            if frame_gone {
                col = col.child(div().text_size(px(12.)).text_color(c(WARN)).child("The screen was removed from the file."));
                if editable {
                    col = col.child(button("region-delete", "Delete", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.delete_region(cx))));
                }
            }
        } else if let Some(d) = draft {
            col = col.child(h_label("Label")).child(text_input("in-region-label", &self.inputs.region_label));
            let card_title = d.card_id.as_deref().and_then(|c| self.card(c)).map(|c| format!("{} · {}", c.title, self.member_name(c.driver()))).unwrap_or_else(|| "No thread".into());
            col = col.child(h_label("Thread")).child(button("region-card-pick", card_title, Kind::Secondary, false, cx.listener(|s, _, _, cx| s.toggle_region_cards(cx))));
            if d.picking {
                let mut list = div().id("region-card-list").flex().flex_col().gap(px(2.)).child(
                    div()
                        .id("region-card-none")
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(RAISED)))
                        .text_size(px(12.))
                        .text_color(c(MUTED))
                        .child("No thread")
                        .on_click(cx.listener(|s, _, _, cx| s.pick_region_card(None, cx)))
                        .test_support(),
                );
                let mut cards: Vec<_> = b.cards.values().filter_map(crate::board::ThreadCard::from_json).filter(|c| c.closed.is_none()).collect();
                cards.sort_by(|a, b| a.title.cmp(&b.title));
                for card in cards {
                    let cid = card.id.clone();
                    let on = d.card_id.as_deref() == Some(card.id.as_str());
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("region-card-{}", card.id)))
                            .flex()
                            .justify_between()
                            .gap(px(8.))
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(c(RAISED)))
                            .hover(|s| s.bg(c(RAISED)))
                            .text_size(px(12.))
                            .child(div().truncate().text_color(c(TEXT)).child(card.title.clone()))
                            .child(div().flex_none().text_color(c(MUTED)).child(self.member_name(card.driver())))
                            .on_click(cx.listener(move |s, _, _, cx| s.pick_region_card(Some(cid.clone()), cx)))
                            .test_support(),
                    );
                }
                col = col.child(list);
            }
            col = col.child(h_label("APIs it needs"));
            if !d.endpoints.is_empty() {
                let mut chips = div().flex().flex_wrap().gap(px(4.));
                for (i, e) in d.endpoints.iter().enumerate() {
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("region-ep-del-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(c(LINE))
                            .text_size(px(11.5))
                            .text_color(c(TEXT))
                            .cursor_pointer()
                            .hover(|s| s.border_color(c(MUTED)))
                            .child(e.clone())
                            .child(div().text_color(c(MUTED)).child("×"))
                            .on_click(cx.listener(move |s, _, _, cx| s.remove_region_endpoint(i, cx)))
                            .test_support(),
                    );
                }
                col = col.child(chips);
            }
            col = col.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(div().flex_1().child(text_input("in-region-endpoint", &self.inputs.region_endpoint)))
                    .child(button("region-ep-add", "Add", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.add_region_endpoint(None, window, cx)))),
            );
            let typed = self.inputs.region_endpoint.read(cx).value().to_string();
            let sug = self.endpoint_suggestions(&typed);
            if !sug.is_empty() {
                let mut list = div().flex().flex_wrap().gap(px(4.));
                for (i, n) in sug.into_iter().enumerate() {
                    let name = n.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("region-ep-sug-{i}")))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(c(LINE))
                            .text_size(px(11.5))
                            .text_color(c(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(TEXT)))
                            .child(format!("+ {n}"))
                            .on_click(cx.listener(move |s, _, window, cx| s.add_region_endpoint(Some(name.clone()), window, cx)))
                            .test_support(),
                    );
                }
                col = col.child(div().flex().flex_col().gap(px(4.)).child(div().text_size(px(11.)).text_color(c(MUTED)).child("Found on this board")).child(list));
            }
            let saved_card = r.card_id.as_deref().and_then(|c| self.card(c));
            if let Some(card) = saved_card.filter(|card| r.endpoints.iter().any(|e| !card.scope.endpoints.contains(e))) {
                let _ = card;
                col = col.child(button("region-scope-endpoints", "Give these APIs to the thread", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.region_endpoints_to_scope(cx))));
            }
            col = col.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button("region-save", "Save", Kind::Primary, false, cx.listener(|s, _, _, cx| s.save_region(cx))))
                    .child(button("region-delete", "Delete", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.delete_region(cx)))),
            );
        }
        if thread_card.is_some() {
            col = col.child(button(
                "region-send",
                if self.screens.sending { "Sending…" } else { "Send to thread" },
                Kind::Secondary,
                self.screens.sending,
                cx.listener(|s, _, _, cx| s.send_region_to_thread(cx)),
            ));
        }
        Some(col.test_support().into_any_element())
    }
}
