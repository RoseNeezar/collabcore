// Context maps on screen: the map tree in the Context view, a page with its provenance, and the scope picker.
use crate::app::CollabCore;
use crate::board::{ContextMap, MapItem, MapItemKind, MapSource, ThreadCard};
use crate::maps::{cards_using, source_word, tree_rows};
use crate::ui::{GROUND, Kind, LINE, MUTED, RAISED, TEXT, WARN, ago, button, c, chip, h_label, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

fn short(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}

impl CollabCore {
    pub(crate) fn member_name(&self, id: &str) -> String {
        self.member(id).map(|m| m.name.clone()).unwrap_or_else(|| "someone".into())
    }

    /// For a map someone else added: who last refreshed it and when, and that a refresh needs them online.
    /// The cached pages and frames stay readable from the board either way.
    pub(crate) fn map_owner_note(&self, map: &ContextMap) -> Option<String> {
        if map.by == self.my_id() || map.source == MapSource::File {
            return None;
        }
        let name = self.member_name(&map.by);
        let when = map.refreshed_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&chrono::Local).format("%-d %b %H:%M").to_string());
        let head = match when {
            Some(t) => format!("Last refreshed by {name} at {t}."),
            None => format!("Added by {name}, not refreshed yet."),
        };
        let online = self.online.iter().any(|id| id == &map.by);
        Some(if online { format!("{head} Only {name} can refresh it.") } else { format!("{head} Refresh needs {name} online.") })
    }

    /// The "Context maps" section of the board's Context view.
    pub fn render_maps(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.as_ref() else { return div().into_any_element() };
        let owner = self.is_board_owner();
        let mut col = div().id("maps").flex().flex_col().gap(px(12.)).child(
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
                        .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Context maps"))
                        .child(div().text_size(px(12.5)).text_color(c(MUTED)).child("One link to a page tree. Summaries come from your own agent.")),
                )
                .child(button("map-add", "Add a map", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.open_map_form(window, cx)))),
        );

        if self.maps.form_open {
            let model = self.map_model();
            let model_line = match &model {
                Some(m) if self.maps.model.is_none() => format!("Summaries by {} (cheapest)", m.label),
                Some(m) => format!("Summaries by {}", m.label),
                None => "Connect T3 Code to pick a model for summaries".into(),
            };
            let mut form = div()
                .id("map-form")
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(c(LINE))
                .child(h_label("Parent link (Notion page, Google Drive folder or doc, or Figma file)"))
                .child(text_input("in-map-url", &self.inputs.map_url))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().id("map-model").text_size(px(12.)).text_color(c(MUTED)).child(model_line).test_support())
                        .when(!self.models.is_empty(), |d| {
                            d.child(button("map-model-change", "Change", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                s.maps.model_open = !s.maps.model_open;
                                cx.notify();
                            })))
                        }),
                );
            if self.maps.model_open {
                let mut list = div().id("map-model-list").flex().flex_wrap().gap(px(6.));
                for (i, m) in self.models.iter().enumerate() {
                    let pick = m.clone();
                    let kind = if model.as_ref() == Some(m) { Kind::Primary } else { Kind::Secondary };
                    list = list.child(button(format!("map-model-{i}"), m.label.clone(), kind, false, cx.listener(move |s, _, _, cx| s.pick_map_model(pick.clone(), cx))));
                }
                form = form.child(list);
            }
            form = form.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("map-build", "Build map", Kind::Primary, model.is_none(), cx.listener(|s, _, window, cx| {
                        s.build_map(cx);
                        if !s.maps.form_open {
                            s.inputs.map_url.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                    })))
                    .child(button("map-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.maps.form_open = false;
                        cx.notify();
                    }))),
            );
            col = col.child(form);
        }

        // A map that is being built is not on the board yet.
        for (id, what) in self.maps.busy.iter().filter(|(id, _)| !board.maps.contains_key(*id)) {
            col = col.child(div().id(SharedString::from(format!("map-pending-{id}"))).text_size(px(12.5)).text_color(c(MUTED)).child(what.clone()).test_support());
        }
        for (id, err) in self.maps.errors.iter().filter(|(id, _)| !board.maps.contains_key(*id)) {
            col = col.child(div().id(SharedString::from(format!("map-error-{id}"))).text_size(px(12.5)).text_color(c(WARN)).child(err.clone()).test_support());
        }

        if !board.maps.is_empty() {
            // Our own engine is told about the board by itself.
            if let Some(p) = self.maps.pull.as_ref().filter(|_| self.run.cli.is_none()) {
                let reg = self.maps.registered;
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(div().text_size(px(12.)).text_color(c(MUTED)).child(format!("Threads can read full pages from CollabCore at 127.0.0.1:{}.", p.port)))
                        .child(if reg {
                            button("pull-unregister", "Stop letting threads read it", Kind::Ghost, false, cx.listener(|s, _, _, cx| s.register_pull_server(false, cx)))
                        } else {
                            button("pull-register", "Let this project's threads read this board", Kind::Secondary, board.project.is_none(), cx.listener(|s, _, _, cx| s.register_pull_server(true, cx)))
                        }),
                );
            }
        }

        for map in board.maps.values() {
            col = col.child(self.render_map(map, owner, cx));
        }
        col.test_support().into_any_element()
    }

    fn render_map(&self, map: &ContextMap, owner: bool, cx: &mut Context<Self>) -> AnyElement {
        let board = self.board.as_ref().expect("board");
        let mine = map.by == self.my_id();
        let busy = self.maps.busy.get(&map.id);
        let refreshed = match (&map.refreshed_at, self.maps.checked.get(&map.id)) {
            (_, Some(t)) => format!("checked {}, no changes", ago(t)),
            (Some(t), None) => format!("refreshed {}", ago(t)),
            (None, None) => "not read yet".into(),
        };
        let screens = matches!(map.source, MapSource::Figma | MapSource::File);
        let noun = if screens { "frames" } else { "pages" };
        let n_files = map.items.values().filter(|i| i.kind == MapItemKind::Attachment).count();
        let files = match n_files {
            0 => String::new(),
            1 => " · 1 attachment".into(),
            n => format!(" · {n} attachments"),
        };
        let meta = format!("{} · {} {noun}{files} · {} · added by {}", source_word(map.source), map.items.len() - n_files, refreshed, self.member_name(&map.by));
        let (mid, mid2) = (map.id.clone(), map.id.clone());
        let mut head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(map.title.clone()))
                    .child(div().id(SharedString::from(format!("map-meta-{}", map.id))).text_size(px(11.5)).text_color(c(MUTED)).child(meta).test_support()),
            );
        let mut actions = div().flex().gap(px(6.));
        if mine && screens {
            let m = map.id.clone();
            actions = actions.child(button(format!("map-add-image-{}", map.id), "Add a screen image", Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.pick_screen_image(Some(m.clone()), cx))));
        }
        if mine && map.source != MapSource::File {
            actions = actions.child(button(
                format!("map-refresh-{}", map.id),
                if busy.is_some() { "Refreshing…" } else { "Refresh" },
                Kind::Secondary,
                busy.is_some(),
                cx.listener(move |s, _, _, cx| s.refresh_map(mid.clone(), cx)),
            ));
        }
        if mine || owner {
            actions = actions.child(button(format!("map-del-{}", map.id), "Remove", Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.delete_map(mid2.clone(), cx))));
        }
        head = head.child(actions);

        let mut card = div()
            .id(SharedString::from(format!("map-{}", map.id)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(c(LINE))
            .when(mine && screens, |d| {
                let m = map.id.clone();
                d.on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                    for p in paths.paths() {
                        let is_image = p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"));
                        if !is_image {
                            s.drop_context_file(p.clone(), cx);
                        } else if let Err(e) = s.add_screen_image(p.clone(), Some(m.clone()), cx) {
                            s.toast(e, cx);
                        }
                    }
                }))
            })
            .child(head);
        if let Some(b) = busy {
            card = card.child(div().text_size(px(12.)).text_color(c(MUTED)).child(b.clone()));
        }
        if let Some(e) = self.maps.errors.get(&map.id) {
            card = card.child(div().id(SharedString::from(format!("map-err-{}", map.id))).text_size(px(12.)).text_color(c(WARN)).child(e.clone()).test_support());
        }
        if let Some((kept, seen)) = self.maps.cut.get(&map.id) {
            card = card.child(
                div()
                    .id(SharedString::from(format!("map-cut-{}", map.id)))
                    .text_size(px(12.))
                    .text_color(c(WARN))
                    .child(format!("Map stopped at {kept} of {seen}+ {noun}. Pages past the limit are not in the map; add a lower page as its own map."))
                    .test_support(),
            );
        }
        if let Some(note) = self.map_owner_note(map) {
            card = card.child(div().id(SharedString::from(format!("map-owner-{}", map.id))).text_size(px(12.)).text_color(c(MUTED)).child(note).test_support());
        }
        let users = cards_using(board, &map.id);
        if !users.is_empty() {
            let names: Vec<String> = users.iter().map(|c| c.title.clone()).collect();
            card = card.child(div().id(SharedString::from(format!("map-used-{}", map.id))).text_size(px(12.)).text_color(c(MUTED)).child(format!("Used by: {}", names.join(", "))).test_support());
        }
        if let Some(other) = map.canonical_of.as_ref().and_then(|o| board.maps.get(o)) {
            card = card.child(div().text_size(px(12.)).text_color(c(TEXT)).child(format!("Main copy. “{}” is the older one.", other.title)));
        }
        if owner {
            for other in board.maps.values().filter(|o| o.id != map.id && map.canonical_of.as_ref() != Some(&o.id)) {
                let (a, b) = (map.id.clone(), other.id.clone());
                card = card.child(button(format!("map-canon-{}-{}", map.id, other.id), format!("Use this over “{}”", short(&other.title, 40)), Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.mark_canonical(a.clone(), Some(b.clone()), cx))));
            }
        }
        let mut rows = div().flex().flex_col();
        for (depth, item) in tree_rows(map) {
            rows = rows.child(self.render_map_row(map, item, depth, cx));
        }
        card.child(rows).test_support().into_any_element()
    }

    fn provenance(&self, map: &ContextMap, item: &MapItem) -> String {
        format!("{} · read {} by {} with {}", source_word(map.source), ago(&item.ingested.at), self.member_name(&item.ingested.by), item.ingested.model)
    }

    fn render_map_row(&self, map: &ContextMap, item: &MapItem, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let open = self.maps.open_item.as_ref().is_some_and(|(m, i)| m == &map.id && i == &item.id);
        let (mid, iid) = (map.id.clone(), item.id.clone());
        let dup = item.duplicate_of.as_ref().and_then(|d| map.items.get(d)).map(|d| format!("Looks like a copy of “{}”", d.title));
        let text = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(if item.kind == MapItemKind::Attachment { c(MUTED) } else { c(TEXT) }).child(item.title.clone()))
            .child(div().text_size(px(12.)).text_color(c(MUTED)).child(if open { item.summary.clone() } else { short(&item.summary, 180) }))
            .child(div().text_size(px(11.)).text_color(c(MUTED)).opacity(0.8).child(self.provenance(map, item)))
            .when_some(dup, |d, t| d.child(div().text_size(px(11.5)).text_color(c(WARN)).child(t)))
            .when(self.maps.stale.get(&map.id).is_some_and(|s| s.contains(&item.id)), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("map-stale-{}", item.id)))
                        .text_size(px(11.5))
                        .text_color(c(WARN))
                        .child("Out of date: the page changed and could not be read again. Refresh to try again.")
                        .test_support(),
                )
            });
        // A frame shows its image next to the text.
        let thumb = (item.kind == MapItemKind::Frame).then(|| match crate::figma::cached_image(&self.cfg.data_dir, &map.id, &item.id, item.hash.as_deref()) {
            Some(p) => div().w(px(44.)).h(px(64.)).flex_none().rounded(px(4.)).overflow_hidden().bg(c(RAISED)).child(img(p).size_full().object_fit(ObjectFit::Contain)),
            None => div().w(px(44.)).h(px(64.)).flex_none().rounded(px(4.)).border_1().border_color(c(LINE)),
        });
        let mut row = div()
            .id(SharedString::from(format!("map-item-{}", item.id)))
            .flex()
            .items_start()
            .gap(px(10.))
            .pl(px(8. + 18. * depth as f32))
            .pr(px(8.))
            .py(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(open, |d| d.bg(c(RAISED)))
            .hover(|s| s.bg(c(RAISED)))
            .on_click(cx.listener(move |s, _, _, cx| s.open_map_item(mid.clone(), iid.clone(), cx)))
            .children(thumb)
            .child(text)
            .test_support()
            .into_any_element();
        if open {
            row = div().flex().flex_col().child(row).child(self.render_page_detail(map, item, depth, cx)).into_any_element();
        }
        row
    }

    fn render_page_detail(&self, map: &ContextMap, item: &MapItem, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let url = item.url.clone();
        let (mid, iid) = (map.id.clone(), item.id.clone());
        let can_send = self.selected.as_deref().and_then(|id| self.card(id)).is_some_and(|c| c.t3.is_some() && self.drives(&c));
        let mut d = div()
            .id("map-page-detail")
            .flex()
            .flex_col()
            .gap(px(6.))
            .ml(px(8. + 18. * depth as f32))
            .mb(px(6.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(c(GROUND))
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("Source: {} · edited {}", if url.is_empty() { "no link" } else { url.as_str() }, ago(&item.edited_at))))
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("Ingested by {} with {} at {}", self.member_name(&item.ingested.by), item.ingested.model, item.ingested.at)))
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(if item.content_id.is_some() { "Full copy stored, encrypted, on the board." } else { "Full copy kept only on the adder's computer." }));
        if !item.contracts.is_empty() {
            let mut chips = div().flex().flex_wrap().gap(px(4.));
            for name in item.contracts.iter().take(24) {
                chips = chips.child(chip(name.clone(), 1.));
            }
            d = d.child(h_label(format!("Contract ({} names)", item.contracts.len()))).child(chips);
        }
        let mut actions = div().flex().gap(px(6.));
        if !url.is_empty() {
            actions = actions.child(button("map-page-open", "Open page", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
        }
        if item.kind == MapItemKind::Frame {
            let (m, i) = (map.id.clone(), item.id.clone());
            actions = actions.child(button("map-page-screen", "Open in Screens", Kind::Secondary, false, cx.listener(move |s, _, _, cx| {
                s.pick_frame(m.clone(), i.clone(), cx);
                s.set_view(crate::app::BoardView::Screens, cx);
            })));
        }
        if can_send {
            actions = actions.child(button("map-page-send", if self.maps.sending_page { "Sending…" } else { "Send to thread" }, Kind::Secondary, self.maps.sending_page, cx.listener(move |s, _, _, cx| s.send_page_to_thread(mid.clone(), iid.clone(), cx))));
        }
        d.child(actions).test_support().into_any_element()
    }

    /// The card panel's "Context" section: the maps and pages this branch covers.
    pub fn render_scope_picker(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        if board.maps.is_empty() {
            return None;
        }
        let can = self.can_plan(card);
        let sources = &card.scope.sources;
        let n = sources.len();
        let summary = format!("Context: {n} source{}", if n == 1 { "" } else { "s" });
        if can && !self.nav.scope_open {
            return Some(
                div()
                    .id("scope")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(12.5)).child(summary))
                    .child(crate::ui::link("scope-edit", "Edit", cx.listener(|s, _, _, cx| {
                        s.nav.scope_open = true;
                        cx.notify()
                    })))
                    .test_support()
                    .into_any_element(),
            );
        }
        let mut col = div().id("scope").flex().flex_col().gap(px(6.)).child(
            div().flex().items_center().justify_between().child(h_label("Context this branch covers")).when(can, |d| {
                d.child(crate::ui::link("scope-edit", "Done", cx.listener(|s, _, _, cx| {
                    s.nav.scope_open = false;
                    cx.notify()
                })))
            }),
        );
        if !can {
            let n = sources.len();
            col = col.child(div().text_size(px(12.)).text_color(c(MUTED)).child(if n == 0 { "Nothing picked yet.".to_string() } else { format!("{n} maps or pages picked.") }));
        }
        for map in board.maps.values() {
            let on = sources.contains(&map.id);
            let picked_pages = sources.iter().filter(|s| s.starts_with(&format!("{}/", map.id))).count();
            if !can && !on && picked_pages == 0 {
                continue;
            }
            let (cid, mid, mid2) = (card.id.clone(), map.id.clone(), map.id.clone());
            let label = if on { format!("✓ {} (all pages)", map.title) } else if picked_pages > 0 { format!("{} ({picked_pages} {})", map.title, if picked_pages == 1 { "page" } else { "pages" }) } else { map.title.clone() };
            let mut row = div().flex().items_center().gap(px(6.));
            row = row.child(if can {
                button(format!("scope-map-{}", map.id), label, if on { Kind::Primary } else { Kind::Secondary }, false, cx.listener(move |s, _, _, cx| s.toggle_scope(cid.clone(), mid.clone(), cx)))
            } else {
                div().text_size(px(12.)).child(label).into_any_element()
            });
            if can {
                row = row.child(button(format!("scope-pages-{}", map.id), "Pick pages", Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.toggle_scope_pages(mid2.clone(), cx))));
            }
            col = col.child(row);
            if can && self.maps.scope_pages.as_deref() == Some(map.id.as_str()) {
                let mut list = div().id("scope-page-list").flex().flex_col().gap(px(2.)).border_1().border_color(c(LINE)).rounded(px(8.)).p(px(4.));
                for (depth, it) in tree_rows(map) {
                    let key = format!("{}/{}", map.id, it.id);
                    let on = sources.contains(&key);
                    let cid = card.id.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("scope-item-{}", it.id)))
                            .pl(px(6. + 14. * depth as f32))
                            .py(px(3.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(c(if on { TEXT } else { MUTED }))
                            .when(on, |d| d.bg(c(RAISED)))
                            .hover(|s| s.bg(c(RAISED)))
                            .child(format!("{} {}", if on { "✓" } else { "·" }, it.title))
                            .on_click(cx.listener(move |s, _, _, cx| s.toggle_scope(cid.clone(), key.clone(), cx)))
                            .test_support(),
                    );
                }
                col = col.child(list);
            }
        }
        Some(col.test_support().into_any_element())
    }
}
