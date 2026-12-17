// The Screens view: a frame list, the frame image as a canvas with regions on it, and the region editor.
use crate::app::CollabCore;
use crate::screens::{RegionView, ScreenFrame, ScreenGesture};
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, TEXT, WARN, button, c, chip, glyph, h_label, shape_of, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const LIST_W: f32 = 264.;
const INK: u32 = 0x14161b;

fn tint(color: u32, alpha: u8) -> Rgba {
    rgba((color << 8) | alpha as u32)
}

impl CollabCore {
    pub fn render_screens(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_frame_images(cx);
        let frames = self.screen_frames();
        let current = self.current_frame();
        let left = div()
            .id("screen-side")
            .w(px(LIST_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(12.))
            .border_r_1()
            .border_color(c(LINE))
            .overflow_y_scroll()
            .children(self.render_region_editor(cx))
            .child(self.render_frame_list(&frames, current.as_ref(), cx))
            .test_support();
        let main = div().flex_1().min_w_0().h_full().flex().flex_col().child(self.render_screen_head(current.as_ref(), cx)).child(self.render_screen_canvas(current.as_ref(), cx));
        div()
            .id("screens")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                for p in paths.paths() {
                    if let Err(e) = s.add_screen_image(p.clone(), None, cx) {
                        s.toast(e, cx);
                    }
                }
            }))
            .child(left)
            .child(main)
            .test_support()
            .into_any_element()
    }

    fn render_frame_list(&self, frames: &[ScreenFrame], current: Option<&ScreenFrame>, cx: &mut Context<Self>) -> AnyElement {
        let board = self.board.as_ref();
        let mut col = div().id("screen-frames").flex().flex_col().gap(px(2.)).child(h_label(format!("Screens · {}", frames.len())).px(px(6.)).pb(px(4.)));
        if frames.is_empty() {
            col = col.child(div().px(px(6.)).text_size(px(12.)).text_color(c(MUTED)).child("No screens yet. Add a Figma map in Context, or add a screen image."));
        }
        for f in frames {
            let on = current.is_some_and(|x| x.key() == f.key());
            let n = board.map_or(0, |b| b.regions.values().filter(|r| r.map_id == f.map_id && r.frame_id == f.id).count());
            let png = self.frame_png(f);
            let thumb = match png {
                Some(p) => div().w(px(34.)).h(px(48.)).flex_none().rounded(px(4.)).overflow_hidden().bg(c(RAISED)).child(img(p).size_full().object_fit(ObjectFit::Contain)),
                None => div().w(px(34.)).h(px(48.)).flex_none().rounded(px(4.)).border_1().border_color(c(LINE)).bg(c(RAISED)),
            };
            let sub = if f.removed {
                "Frame removed".to_string()
            } else if n > 0 {
                format!("{n} region{}", if n == 1 { "" } else { "s" })
            } else {
                f.map_title.clone()
            };
            let (m, i) = (f.map_id.clone(), f.id.clone());
            col = col.child(
                div()
                    .id(SharedString::from(format!("screen-frame-{}-{}", f.map_id, f.id)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(c(RAISED)))
                    .hover(|s| s.bg(c(RAISED)))
                    .on_click(cx.listener(move |s, _, _, cx| s.pick_frame(m.clone(), i.clone(), cx)))
                    .child(thumb)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).truncate().child(f.title.clone()))
                            .child(div().text_size(px(11.5)).text_color(c(if f.removed { WARN } else { MUTED })).truncate().child(sub)),
                    )
                    .test_support(),
            );
        }
        col.into_any_element()
    }

    fn render_screen_head(&self, f: Option<&ScreenFrame>, cx: &mut Context<Self>) -> AnyElement {
        let mut head = div().flex().flex_col().gap(px(6.)).px(px(16.)).py(px(10.)).border_b_1().border_color(c(LINE));
        let row = div().flex().items_center().gap(px(10.));
        let mut title = div().flex().flex_col().gap(px(2.)).min_w_0();
        if let Some(f) = f {
            title = title.child(div().id("screen-title").text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).truncate().child(f.title.clone()).test_support());
            let meta = if f.removed { format!("{} · removed from the file", f.map_title) } else { f.map_title.clone() };
            title = title.child(div().text_size(px(11.5)).text_color(c(MUTED)).truncate().child(meta));
        } else {
            title = title.child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Screens"));
        }
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
        if let Some(url) = f.map(|f| f.url.clone()).filter(|u| !u.is_empty()) {
            actions = actions.child(button("screen-open", "Open in Figma", Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
        }
        actions = actions
            .child(button("screen-zoom-out", "−", Kind::Secondary, f.is_none(), cx.listener(|s, _, _, cx| s.screen_zoom(1. / 1.25, cx))))
            .child(button("screen-fit", "Fit", Kind::Secondary, f.is_none(), cx.listener(|s, _, _, cx| s.screen_fit(cx))))
            .child(button("screen-zoom-in", "+", Kind::Secondary, f.is_none(), cx.listener(|s, _, _, cx| s.screen_zoom(1.25, cx))))
            .child(button("screen-add-image", "Add a screen image", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.pick_screen_image(None, cx))));
        head = head.child(row.child(title.flex_1())).child(actions);
        if let Some(f) = f.filter(|f| !f.summary.is_empty()) {
            head = head.child(div().id("screen-summary").text_size(px(12.)).text_color(c(MUTED)).line_clamp(2).child(f.summary.clone()).test_support());
        }
        if let Some(f) = f.filter(|f| !f.contracts.is_empty()) {
            head = head.child(div().flex().flex_wrap().gap(px(4.)).children(f.contracts.iter().take(12).map(|n| chip(n.clone(), 0.92))));
        }
        let hint = if f.is_none() {
            None
        } else if self.may_edit_region(None) {
            Some("Drag on the screen to draw a region. Scroll to move, hold ⌘ and scroll to zoom. Click a region to open its branch.")
        } else {
            Some("Click a region to open its branch. Scroll to move, hold ⌘ and scroll to zoom.")
        };
        head.children(hint.map(|h| div().text_size(px(11.5)).text_color(c(MUTED)).opacity(0.85).child(h))).into_any_element()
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
                .child(div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(c(MUTED)).child("Pick a screen, or drop a PNG here."))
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
        let regions: Vec<RegionView> = self
            .board
            .as_ref()
            .map(|b| b.regions.values().filter(|r| r.map_id == f.map_id && r.frame_id == f.id).map(|r| self.region_view(r)).collect())
            .unwrap_or_default();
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
                    .child("Frame removed in Figma. This is its last stored image.")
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
                col = col.child(div().text_size(px(12.)).text_color(c(MUTED)).child(format!("Branch: {t}")));
            }
            col = col.child(h_label("Endpoints it needs"));
            col = col.child(if r.endpoints.is_empty() {
                div().text_size(px(12.)).text_color(c(MUTED)).child("None listed")
            } else {
                div().flex().flex_wrap().gap(px(4.)).children(r.endpoints.iter().map(|e| chip(e.clone(), 1.)))
            });
            if frame_gone {
                col = col.child(div().text_size(px(12.)).text_color(c(WARN)).child("The frame was removed from the file."));
                if editable {
                    col = col.child(button("region-delete", "Delete region", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.delete_region(cx))));
                }
            }
        } else if let Some(d) = draft {
            col = col.child(h_label("Label")).child(text_input("in-region-label", &self.inputs.region_label));
            let card_title = d.card_id.as_deref().and_then(|c| self.card(c)).map(|c| format!("{} · {}", c.title, self.member_name(c.driver()))).unwrap_or_else(|| "No branch".into());
            col = col.child(h_label("Branch")).child(button("region-card-pick", card_title, Kind::Secondary, false, cx.listener(|s, _, _, cx| s.toggle_region_cards(cx))));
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
                        .child("No branch")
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
            col = col.child(h_label("Endpoints it needs"));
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
                col = col.child(div().flex().flex_col().gap(px(4.)).child(div().text_size(px(11.)).text_color(c(MUTED)).child("From the board's maps")).child(list));
            }
            let saved_card = r.card_id.as_deref().and_then(|c| self.card(c));
            if let Some(card) = saved_card.filter(|card| r.endpoints.iter().any(|e| !card.scope.endpoints.contains(e))) {
                let _ = card;
                col = col.child(button("region-scope-endpoints", "Add endpoints to the branch scope", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.region_endpoints_to_scope(cx))));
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
