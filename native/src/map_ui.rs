// A context map on screen: its pages or frames in the drawer, a page with its provenance, and the scope picker.
use crate::app::CollabCore;
use crate::board::{ContextMap, MapItem, MapItemKind, MapSource, ThreadCard, is_https_url};
use crate::maps::{cards_using, source_word, tree_rows};
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, TEXT, WARN, ago, button, c, chip, h_label};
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

    /// The page trees that are being read and have no map on the board yet, and those that failed.
    pub(crate) fn render_new_maps(&self) -> Vec<AnyElement> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        let new = |id: &String| !board.maps.contains_key(id) && !self.paste.maps.iter().any(|(m, _)| m == id);
        let line = |id: String, ink: u32, text: &String| {
            div()
                .id(ElementId::Name(id.into()))
                .occlude()
                .max_w(px(620.))
                .px(px(12.))
                .py(px(9.))
                .rounded(px(9.))
                .bg(c(PANEL))
                .border_1()
                .border_color(c(LINE))
                .shadow_lg()
                .text_color(c(ink))
                .child(text.clone())
                .test_support()
                .into_any_element()
        };
        let busy = self.maps.busy.iter().filter(|(id, _)| new(id)).map(|(id, what)| line(format!("map-pending-{id}"), TEXT, what));
        let failed = self.maps.errors.iter().filter(|(id, _)| new(id)).map(|(id, e)| line(format!("map-error-{id}"), WARN, e));
        busy.chain(failed).collect()
    }

    /// A page tree or a design file in the drawer: where it came from, how new it is, and what is in it.
    pub(crate) fn render_map(&self, map: &ContextMap, cx: &mut Context<Self>) -> Div {
        let Some(board) = self.board.as_ref() else { return div() };
        let (mine, owner) = (map.by == self.my_id(), self.is_board_owner());
        let busy = self.maps.busy.get(&map.id);
        let refreshed = match (&map.refreshed_at, self.maps.checked.get(&map.id)) {
            (_, Some(t)) => format!("checked {}, no changes", ago(t)),
            (Some(t), None) => format!("read {}", ago(t)),
            (None, None) => "not read yet".into(),
        };
        let screens = matches!(map.source, MapSource::Figma | MapSource::File);
        let n_files = map.items.values().filter(|i| i.kind == MapItemKind::Attachment).count();
        let n = map.items.len() - n_files;
        let noun = match (screens, n) {
            (true, 1) => "screen",
            (true, _) => "screens",
            (false, 1) => "page",
            (false, _) => "pages",
        };
        let files = match n_files {
            0 => String::new(),
            1 => " · 1 attachment".into(),
            n => format!(" · {n} attachments"),
        };
        let who = if mine { "you".into() } else { self.member_name(&map.by) };
        let meta = format!("{} · {n} {noun}{files} · {refreshed} · added by {who}", source_word(map.source));
        let line = |name: &str, ink: u32, text: String| div().id(SharedString::from(format!("{name}-{}", map.id))).text_size(px(12.)).text_color(c(ink)).child(text).test_support();
        let mut actions = div().flex().flex_wrap().gap(px(6.));
        if is_https_url(&map.url) {
            let url = map.url.clone();
            actions = actions.child(button(format!("map-open-{}", map.id), "Open page", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.open_https(&url, cx))));
        }
        if mine && map.source != MapSource::File {
            let id = map.id.clone();
            let label = if busy.is_some() { "Reading…" } else { "Refresh" };
            actions = actions.child(button(format!("map-refresh-{}", map.id), label, Kind::Secondary, busy.is_some(), cx.listener(move |s, _, _, cx| s.refresh_map(id.clone(), cx))));
        }
        if mine && screens {
            let id = map.id.clone();
            actions = actions.child(button(format!("map-add-image-{}", map.id), "Add an image", Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.pick_screen_image(Some(id.clone()), cx))));
        }
        if mine || owner {
            let id = map.id.clone();
            actions = actions.child(button(format!("map-del-{}", map.id), "Remove", Kind::Ghost, false, cx.listener(move |s, _, _, cx| {
                s.delete_map(id.clone(), cx);
                s.close_drawer(cx)
            })));
        }
        let others = board.maps.values().filter(|o| owner && o.id != map.id && o.source == map.source && !screens && map.canonical_of.as_ref() != Some(&o.id));
        let canon = others.map(|other| {
            let (a, b) = (map.id.clone(), other.id.clone());
            button(format!("map-canon-{}-{}", map.id, other.id), format!("Use this over “{}”", short(&other.title, 40)), Kind::Ghost, false, cx.listener(move |s, _, _, cx| s.mark_canonical(a.clone(), Some(b.clone()), cx)))
        });
        let canon: Vec<AnyElement> = canon.collect();
        let used: Vec<String> = cards_using(board, &map.id).iter().map(|c| c.title.clone()).collect();
        let main_copy = map.canonical_of.as_ref().and_then(|o| board.maps.get(o));
        div()
            .child(line("map-meta", MUTED, meta))
            .children(busy.map(|b| div().text_size(px(12.)).text_color(c(MUTED)).child(b.clone())))
            .children(self.maps.errors.get(&map.id).map(|e| line("map-err", WARN, e.clone())))
            .children(self.maps.cut.get(&map.id).map(|(kept, seen)| line("map-cut", WARN, format!("Stopped at {kept} of {seen}+ {noun}. Paste the link of a lower page to add the rest."))))
            .children(self.map_owner_note(map).map(|n| line("map-owner", MUTED, n)))
            .when(!used.is_empty(), |d| d.child(line("map-used", MUTED, format!("Used by {}", used.join(", ")))))
            .children(main_copy.map(|o| div().text_size(px(12.)).child(format!("Main copy. “{}” is the older one.", o.title))))
            .child(actions)
            .children(canon.into_iter().map(|b| div().flex().child(b)))
            .child(div().flex().flex_col().mx(px(-8.)).children(tree_rows(map).into_iter().map(|(depth, item)| self.render_map_row(map, item, depth, cx))))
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
            Some(p) => div().w(px(64.)).h(px(48.)).flex_none().rounded(px(4.)).overflow_hidden().bg(c(RAISED)).child(img(p).size_full().object_fit(ObjectFit::Contain)),
            None => div().w(px(64.)).h(px(48.)).flex_none().rounded(px(4.)).border_1().border_color(c(LINE)),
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
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("Read {} by {} with {}", ago(&item.ingested.at), self.member_name(&item.ingested.by), item.ingested.model)))
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(if item.content_id.is_some() { "The full copy is on the board, encrypted.".into() } else { format!("The full copy is only on the computer of {}.", self.member_name(&item.ingested.by)) }));
        if !item.contracts.is_empty() {
            let mut chips = div().flex().flex_wrap().gap(px(4.));
            for name in item.contracts.iter().take(24) {
                chips = chips.child(chip(name.clone(), 1.));
            }
            d = d.child(h_label("APIs")).child(chips);
        }
        let mut actions = div().flex().gap(px(6.));
        if !url.is_empty() {
            actions = actions.child(button("map-page-open", "Open page", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
        }
        if item.kind == MapItemKind::Frame {
            let (m, i) = (map.id.clone(), item.id.clone());
            actions = actions.child(button("map-page-screen", "Open the screen", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.open_frame(m.clone(), i.clone(), cx))));
        }
        d.child(actions).test_support().into_any_element()
    }

    /// The maps and pages this thread covers.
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
            div().flex().items_center().justify_between().child(h_label("What this thread covers")).when(can, |d| {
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
