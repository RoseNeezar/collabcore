// The Questions view: every question or request found in the sources, with its proof, what answered it and why.
// Also the pins on screen regions, the open questions in a branch's panel, and the proof under an ask.
use crate::app::{BoardView, CollabCore};
use crate::board::*;
use crate::ledger::{self, QForm, Shown, crop_path, day, flag_word, flags_of, is_open, shown, source_word};
use crate::ui::{GROUND, Kind, LINE, MUTED, PANEL, RAISED, TEXT, WARN, button, c, chip, h_label, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::*;

const GOOD: u32 = 0x7cc49a;
const MAYBE: u32 = 0x8fb3e0;

fn state_color(s: Shown) -> u32 {
    match s {
        Shown::Open => WARN,
        Shown::Possibly => MAYBE,
        Shown::Answered | Shown::Confirmed => GOOD,
        Shown::Superseded => MUTED,
    }
}

fn act(id: String, label: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div().id(ElementId::Name(id.into())).cursor_pointer().text_size(px(12.)).text_color(c(MUTED)).hover(|s| s.text_color(c(TEXT))).child(label.into()).on_click(on_click).test_support().into_any_element()
}

fn pill(text: impl Into<SharedString>, color: u32) -> Div {
    div().flex_none().px(px(7.)).py(px(2.)).rounded(px(5.)).border_1().border_color(c(color)).text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(c(color)).child(text.into())
}

fn quote_el(q: &str) -> Div {
    div().text_size(px(14.)).line_height(px(20.)).text_color(c(TEXT)).child(format!("\u{201c}{q}\u{201d}"))
}

impl CollabCore {
    /// A comment link carries the comment id ("#…" in Figma, "?d=…" in Notion); otherwise it is the page or frame.
    fn link_word(p: &Proof) -> &'static str {
        match p.source {
            ProofSource::Figma if p.url.contains('#') => "Open the comment in Figma",
            ProofSource::Figma => "Open the frame in Figma",
            ProofSource::Notion if p.url.contains("?d=") => "Open the comment in Notion",
            ProofSource::Notion => "Open the page in Notion",
            ProofSource::Linear => "Open the ticket in Linear",
            _ => "Open the link",
        }
    }

    /// Who, when, where, and the link (or the email's Message-ID on the computer that added it).
    fn proof_meta(&self, id: String, p: &Proof, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.)).text_color(c(MUTED)).child(format!("{} \u{b7} {} \u{b7} {}", p.author, day(&p.at), source_word(p.source)));
        if !p.url.is_empty() {
            let url = p.url.clone();
            row = row.child(act(id, Self::link_word(p), cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
        } else if let Some(r) = self.email_ref(p) {
            row = row.child(div().id(SharedString::from(id)).w_full().child(format!("Message {} in {}", r.message_id, r.file)).test_support());
        } else if p.source == ProofSource::Email {
            row = row.child("Email (added by another member)");
        }
        row
    }

    fn picture(&self, id: String, cid: Option<&String>, w: f32) -> Option<AnyElement> {
        let path = cid.and_then(|c| crop_path(&self.cfg.data_dir, c))?;
        let dims = std::fs::read(&path).ok().and_then(|b| crate::figma::png_size(&b)).unwrap_or((1, 1));
        let h = (w * dims.1 as f32 / dims.0.max(1) as f32).clamp(24., 260.);
        Some(div().id(SharedString::from(id)).w(px(w)).h(px(h)).flex_none().rounded(px(6.)).overflow_hidden().border_1().border_color(c(LINE)).bg(c(GROUND)).child(img(path).size_full().object_fit(ObjectFit::Contain)).test_support().into_any_element())
    }

    fn answer_el(&self, item: &LedgerItem, a: &LedgerAnswer, cx: &mut Context<Self>) -> Div {
        let id = &item.id;
        let label = match shown(item) {
            Shown::Possibly => "Possibly answered by",
            Shown::Open => "Partly answered by",
            Shown::Superseded => "Settled by",
            Shown::Confirmed => "Confirmed answer",
            Shown::Answered => "Answered by",
        };
        let mut col = div().flex().flex_col().gap(px(6.)).flex_1().min_w_0().p(px(10.)).rounded(px(8.)).bg(c(GROUND)).child(h_label(label)).child(quote_el(&a.proof.quote)).child(self.proof_meta(format!("q-answer-link-{id}"), &a.proof, cx));
        if let Some(att) = &a.proof.attachment {
            col = col.children(self.picture(format!("q-answer-shot-{id}"), a.proof.crop.as_ref(), 260.));
            col = col.child(div().id(SharedString::from(format!("q-answer-read-{id}"))).text_size(px(12.5)).child(format!("Text in the attachment: \u{201c}{}\u{201d}", att.text)).test_support());
            if !att.summary.is_empty() {
                col = col.child(div().text_size(px(12.)).text_color(c(MUTED)).child(att.summary.clone()));
            }
        }
        // A partial answer: the part of the ask that is still open.
        if !a.left.is_empty() {
            col = col.child(div().id(SharedString::from(format!("q-left-{id}"))).text_size(px(12.5)).text_color(c(WARN)).child(format!("Still open: {}", a.left)).test_support());
        }
        col.child(div().id(SharedString::from(format!("q-why-{id}"))).text_size(px(12.)).text_color(c(MUTED)).child(format!("Why linked: {}", a.why)).test_support())
    }

    fn other_el(&self, n: usize, item: &LedgerItem, o: &LedgerItem, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .p(px(10.))
            .rounded(px(8.))
            .bg(c(GROUND))
            .child(h_label("Another source says"))
            .child(quote_el(&o.ask.quote))
            .child(self.proof_meta(format!("q-other-link-{}-{n}", item.id), &o.ask, cx))
    }

    fn render_item(&self, item: &LedgerItem, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.as_ref() else { return div().into_any_element() };
        let id = item.id.clone();
        let st = shown(item);
        let flags = flags_of(board, item);
        let focused = self.questions.focus.as_deref() == Some(id.as_str());
        let form = self.questions.form.as_ref().filter(|(f, _)| *f == id).map(|(_, k)| k.clone());
        let mut card = div()
            .id(SharedString::from(format!("q-{id}")))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(if focused { TEXT } else if st == Shown::Open { WARN } else { LINE }))
            .rounded(px(10.));
        // State, flags, closed at the source.
        let mut top = div().flex().flex_wrap().items_center().gap(px(6.)).child(pill(st.word(), state_color(st)).id(SharedString::from(format!("q-state-{id}"))).test_support());
        for f in &flags {
            top = top.child(pill(flag_word(*f), WARN));
        }
        top = top.child(div().flex_1());
        if item.closed_in_source {
            top = top.child(chip(format!("Closed in {}", source_word(item.ask.source)), 1.));
        }
        card = card.child(top).child(quote_el(&item.ask.quote).font_weight(FontWeight::SEMIBOLD)).child(self.proof_meta(format!("q-link-{id}"), &item.ask, cx));
        // Where it is: the crop of the frame around the pin.
        if let Some(pic) = self.picture(format!("q-crop-{id}"), item.ask.crop.as_ref(), 200.) {
            let region = item.region_id.as_ref().and_then(|r| board.regions.get(r)).map(|r| format!("On the region \"{}\"", r.label));
            card = card.child(div().flex().items_end().gap(px(10.)).child(pic).child(div().text_size(px(12.)).text_color(c(MUTED)).child(region.unwrap_or_else(|| "Where it is pinned".into()))));
        }
        if let Some(att) = &item.ask.attachment {
            card = card.child(div().text_size(px(12.5)).child(format!("Text in the attachment: \u{201c}{}\u{201d}", att.text)));
        }
        // Who raised it, who owns it.
        let owner = item.owner_id.as_ref().filter(|o| board.members.contains_key(*o) && !board.left.contains(*o)).map(|o| self.name_of(o));
        let mut people = div().flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.)).child(div().id(SharedString::from(format!("q-raised-{id}"))).text_color(c(MUTED)).child(format!("Raised by {}", item.raised_by)).test_support());
        people = people.child(div().id(SharedString::from(format!("q-owner-name-{id}"))).text_color(c(if owner.is_some() { MUTED } else { WARN })).child(match &owner {
            Some(o) => format!("Owner: {o}"),
            None => "No owner".into(),
        }).test_support());
        // Its owner left the board: the lead holds it until someone else owns it.
        if let Some(gone) = item.owner_left.as_ref().filter(|_| is_open(item)) {
            people = people.child(div().id(SharedString::from(format!("q-owner-left-{id}"))).text_color(c(WARN)).child(format!("{} left the board, so this went to the lead to give a new owner.", self.name_of(gone))).test_support());
        }
        if self.is_board_owner() && is_open(item) {
            let oid = id.clone();
            people = people.child(act(format!("q-owner-{id}"), "Change owner", cx.listener(move |s, _, _, cx| {
                s.questions.form = Some((oid.clone(), QForm::Owner));
                cx.notify();
            })));
        }
        card = card.child(people);
        if form == Some(QForm::Owner) {
            let mut row = div().flex().flex_wrap().gap(px(6.));
            for m in board.members.values().filter(|m| !board.left.contains(&m.id)) {
                let (iid, mid) = (id.clone(), m.id.clone());
                row = row.child(button(format!("q-owner-{id}-{}", m.id), m.name.clone(), Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.set_item_owner(iid.clone(), Some(mid.clone()), cx))));
            }
            card = card.child(row);
        }
        // The answer, or both sides of a conflict.
        let others = ledger::companions(board, &id);
        if let Some(a) = &item.answer {
            if flags.contains(&LedgerFlag::Conflict) && !others.is_empty() {
                let mut row = div().id(SharedString::from(format!("q-conflict-{id}"))).flex().gap(px(8.)).child(self.answer_el(item, a, cx));
                for (n, o) in others.iter().enumerate() {
                    row = row.child(self.other_el(n, item, o, cx));
                }
                card = card.child(row.test_support()).child(div().text_size(px(12.)).text_color(c(WARN)).child("These sources disagree, and different people wrote them. The board owner decides; the newest does not win by itself."));
            } else {
                card = card.child(self.answer_el(item, a, cx));
            }
        }
        // An unclear reply: a person picks the question it answers.
        if flags.contains(&LedgerFlag::Ambiguous) && item.candidates.len() > 1 {
            let mut col = div().id(SharedString::from(format!("q-candidates-{id}"))).flex().flex_col().gap(px(6.)).child(h_label("This reply could answer any of these. Pick the right one:"));
            for (n, cid) in item.candidates.iter().enumerate() {
                let Some(other) = board.ledger.get(cid) else { continue };
                let (iid, pick) = (id.clone(), cid.clone());
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().text_size(px(12.5)).child(format!("\u{201c}{}\u{201d} ({})", other.ask.quote, other.ask.author)))
                        .child(button(format!("q-pick-{id}-{n}"), "This one", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.pick_candidate(iid.clone(), pick.clone(), cx)))),
                );
            }
            card = card.child(col.test_support());
        }
        // Two near-duplicate pages: which was edited last, which is the main copy.
        if item.id.starts_with("qd") {
            let main = item.decision_id.as_ref().and_then(|d| board.decisions.get(d)).and_then(|d| d.target.as_ref().map(|t| (t.id.clone(), self.name_of(&d.by))));
            let pages: Vec<(String, Option<&MapItem>)> = item.candidates.iter().map(|p| (p.clone(), ledger::page_item(board, p))).collect();
            let last = pages.iter().filter_map(|(p, i)| i.map(|i| (p.clone(), i.edited_at.clone()))).max_by(|a, b| a.1.cmp(&b.1)).map(|(p, _)| p);
            let mut col = div().id(SharedString::from(format!("q-pages-{id}"))).flex().flex_col().gap(px(6.));
            for (n, (p, it)) in pages.iter().enumerate() {
                let title = it.map(|i| i.title.clone()).unwrap_or_else(|| p.clone());
                let mut row = div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().text_size(px(12.5)).child(format!("{title} \u{b7} edited {}", it.map(|i| day(&i.edited_at)).unwrap_or_default())));
                if last.as_ref() == Some(p) {
                    row = row.child(chip("Edited last", 1.).id(SharedString::from(format!("q-last-{id}"))).test_support());
                }
                if let Some((m, who)) = &main {
                    if m == p {
                        row = row.child(pill(format!("Main copy, picked by {who}"), GOOD).id(SharedString::from(format!("q-main-{id}"))).test_support());
                    }
                }
                if let Some(url) = it.map(|i| i.url.clone()).filter(|u| !u.is_empty()) {
                    row = row.child(act(format!("q-page-link-{id}-{n}"), "Open", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
                }
                if self.is_board_owner() && is_open(item) {
                    let (iid, page) = (id.clone(), p.clone());
                    row = row.child(button(format!("q-canon-{id}-{n}"), "Make main copy", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.pick_canonical(iid.clone(), page.clone(), cx))));
                }
                col = col.child(row);
            }
            if is_open(item) && !self.is_board_owner() {
                col = col.child(div().text_size(px(12.)).text_color(c(MUTED)).child("The board owner picks the main copy."));
            }
            card = card.child(col.test_support());
        }
        // The frame is gone: keep the picture, and let a person close or move it.
        if flags.contains(&LedgerFlag::Orphaned) && is_open(item) {
            let (a, b) = (id.clone(), id.clone());
            card = card.child(div().text_size(px(12.5)).text_color(c(WARN)).child("The frame this was pinned to was removed. The picture shows where it was."));
            card = card.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button(format!("q-close-{id}"), "Close it", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.close_orphan(a.clone(), cx))))
                    .child(button(format!("q-move-{id}"), "Move to a region", Kind::Secondary, false, cx.listener(move |s, _, _, cx| {
                        s.questions.form = Some((b.clone(), QForm::Move));
                        cx.notify();
                    }))),
            );
            if form == Some(QForm::Move) {
                let live = |r: &&Region| board.maps.get(&r.map_id).is_some_and(|m| m.items.contains_key(&r.frame_id));
                let mut row = div().flex().flex_wrap().gap(px(6.));
                for (n, r) in board.regions.values().filter(live).enumerate() {
                    let (iid, rid) = (id.clone(), r.id.clone());
                    row = row.child(button(format!("q-move-{id}-{n}"), r.label.clone(), Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.move_item(iid.clone(), rid.clone(), cx))));
                }
                card = card.child(row);
            }
        }
        // Work marked done while the design still has it open.
        if flags.contains(&LedgerFlag::Mismatch) && ledger::is_ticket(item) {
            // A Linear ticket and the design disagree: both links, and the branch.
            let mut row = div().id(SharedString::from(format!("q-mismatch-{id}"))).flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.5)).text_color(c(WARN)).child("The ticket and the design disagree.");
            if !item.ask.url.is_empty() {
                let url = item.ask.url.clone();
                row = row.child(act(format!("q-ticket-link-{id}"), "Open the ticket in Linear", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
            }
            if let Some(url) = ledger::frame_link(board, item) {
                row = row.child(act(format!("q-frame-link-{id}"), "Open the frame in Figma", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
            }
            if let Some(b) = item.scope.first().and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json) {
                let cid = b.id.clone();
                row = row.child(act(format!("q-branch-{id}"), format!("Open the branch \"{}\"", b.title), cx.listener(move |s, _, window, cx| s.select(Some(cid.clone()), Some(window), cx))));
            }
            card = card.child(row.test_support());
        } else if flags.contains(&LedgerFlag::Mismatch) {
            let branch = ledger::done_card(board, item).or_else(|| item.scope.first().and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json));
            let mut row = div().id(SharedString::from(format!("q-mismatch-{id}"))).flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.5)).text_color(c(WARN));
            if let Some(b) = branch {
                row = row.child(format!("\"{}\" is marked done, but this is still open in the design.", b.title));
                let cid = b.id.clone();
                row = row.child(act(format!("q-branch-{id}"), "Open the branch", cx.listener(move |s, _, window, cx| s.select(Some(cid.clone()), Some(window), cx))));
            }
            card = card.child(row.test_support());
        }
        if flags.contains(&LedgerFlag::Reversed) {
            if let Some(d) = item.decision_id.as_ref().and_then(|d| board.decisions.get(d)) {
                card = card.child(div().id(SharedString::from(format!("q-reverses-{id}"))).text_size(px(12.5)).text_color(c(WARN)).child(format!("May reverse the decision \u{201c}{}\u{201d} ({}, {}).", d.text, self.name_of(&d.by), day(&d.at))).test_support());
            }
        }
        // Actions.
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
        if st == Shown::Possibly && !flags.contains(&LedgerFlag::Ambiguous) {
            let (a, b) = (id.clone(), id.clone());
            actions = actions
                .child(button(format!("q-confirm-{id}"), "Confirm", Kind::Primary, false, cx.listener(move |s, _, _, cx| s.confirm_item(a.clone(), true, cx))))
                .child(button(format!("q-reject-{id}"), "Reject", Kind::Secondary, false, cx.listener(move |s, _, _, cx| s.confirm_item(b.clone(), false, cx))));
        }
        if is_open(item) && !item.id.starts_with("qd") {
            let owner = board.owner_id.clone().filter(|o| o != self.my_id());
            let (a, b) = (id.clone(), id.clone());
            actions = actions
                .child(button(format!("q-ask-{id}"), "Ask about this", Kind::Secondary, false, cx.listener(move |s, _, window, cx| {
                    s.questions.form = Some((a.clone(), QForm::Ask { to: owner.clone(), proposal: false }));
                    s.inputs.q_note.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                })))
                .child(button(format!("q-decide-{id}"), "Settle with a decision", Kind::Ghost, false, cx.listener(move |s, _, window, cx| {
                    s.questions.form = Some((b.clone(), QForm::Decide));
                    s.inputs.q_decision.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                })));
        }
        for card_id in &item.scope {
            if let Some(branch) = self.card(card_id).filter(|b| self.drives(b) && b.t3.is_some()) {
                let (iid, cid) = (id.clone(), branch.id.clone());
                actions = actions.child(button(format!("q-thread-{id}"), format!("Send to {}'s thread", branch.title), Kind::Secondary, self.questions.sending, cx.listener(move |s, _, _, cx| s.send_item_to_thread(iid.clone(), cid.clone(), cx))));
                break;
            }
        }
        let hard = |p: &Proof| p.attachment.as_ref().is_some_and(|a| a.text.contains("[unreadable]"));
        if hard(&item.ask) || item.answer.as_ref().is_some_and(|a| hard(&a.proof)) {
            let a = id.clone();
            let busy = self.questions.reading.is_some();
            actions = actions.child(button(format!("q-reread-{id}"), if busy { "Reading again…" } else { "Read again with a stronger model" }, Kind::Secondary, busy, cx.listener(move |s, _, _, cx| s.read_again(a.clone(), cx))));
        }
        card = card.child(actions);
        match form {
            Some(QForm::Ask { to, proposal }) => {
                let mut who = div().flex().flex_wrap().items_center().gap(px(6.)).child(h_label("Ask"));
                for m in board.members.values().filter(|m| m.id != self.my_id()) {
                    let (iid, mid, picked) = (id.clone(), m.id.clone(), to.as_deref() == Some(m.id.as_str()));
                    let lead = board.owner_id.as_deref() == Some(m.id.as_str());
                    who = who.child(button(format!("q-to-{id}-{}", m.id), if lead { format!("{} (lead)", m.name) } else { m.name.clone() }, if picked { Kind::Primary } else { Kind::Secondary }, false, cx.listener(move |s, _, _, cx| {
                        s.questions.form = Some((iid.clone(), QForm::Ask { to: Some(mid.clone()), proposal }));
                        cx.notify();
                    })));
                }
                let (iid, sid) = (id.clone(), id.clone());
                let toggle = to.clone();
                card = card.child(
                    div()
                        .id("q-ask-form")
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(c(RAISED))
                        .child(who)
                        .child(text_input("in-q-note", &self.inputs.q_note))
                        .child(div().text_size(px(12.)).text_color(c(MUTED)).child("The quote, the link and the picture go with it."))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(button("q-ask-send", if proposal { "Send as a proposal" } else { "Send" }, Kind::Primary, false, cx.listener(move |s, _, window, cx| s.ask_about_item(sid.clone(), window, cx))))
                                .child(button("q-as-proposal", if proposal { "Send as a question instead" } else { "Send as a proposal instead" }, Kind::Ghost, false, cx.listener(move |s, _, _, cx| {
                                    s.questions.form = Some((iid.clone(), QForm::Ask { to: toggle.clone(), proposal: !proposal }));
                                    cx.notify();
                                })))
                                .child(button("q-form-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                    s.questions.form = None;
                                    cx.notify();
                                }))),
                        )
                        .test_support(),
                );
            }
            Some(QForm::Decide) => {
                let sid = id.clone();
                card = card.child(
                    div()
                        .id("q-decide-form")
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(c(RAISED))
                        .child(h_label("What was decided, and where (a meeting, a call, a chat)"))
                        .child(text_input("in-q-decision", &self.inputs.q_decision))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(button("q-decide-save", "Log it", Kind::Primary, false, cx.listener(move |s, _, window, cx| s.settle_with_decision(sid.clone(), window, cx))))
                                .child(button("q-form-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                                    s.questions.form = None;
                                    cx.notify();
                                }))),
                        )
                        .test_support(),
                );
            }
            _ => {}
        }
        card.test_support().into_any_element()
    }

    pub fn render_questions(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.questions_local();
        let Some(board) = self.board.as_ref() else { return div().into_any_element() };
        let all = ledger::listed(board);
        let count = |s: Shown| all.iter().filter(|i| shown(i) == s).count();
        let summary = Shown::ALL.iter().map(|s| format!("{} {}", count(*s), s.word().to_lowercase())).collect::<Vec<_>>().join(" \u{b7} ");
        let busy = self.questions.busy;
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Questions"))
            .child(div().id("q-summary").flex_1().min_w_0().text_size(px(12.5)).text_color(c(MUTED)).child(summary).test_support())
            .child(button("q-add-email", "Add email", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.pick_email_files(cx))))
            .child(button("q-check", if busy { "Checking…" } else { "Check sources" }, Kind::Primary, busy, cx.listener(|s, _, _, cx| s.check_questions(cx))));
        let mut col = div().flex().flex_col().gap(px(12.)).child(head).child(div().text_size(px(12.)).text_color(c(MUTED)).child(format!(
            "Figma and Notion comments and email threads, read newest first. Your own agent reads what is new; {} email file{} added from this computer. Nothing is ever written back to a source.",
            self.questions.local.emails.len(),
            if self.questions.local.emails.len() == 1 { "" } else { "s" }
        )));
        if let Some(e) = &self.questions.error {
            col = col.child(div().id("q-error").p(px(10.)).rounded(px(8.)).border_1().border_color(c(WARN)).text_color(c(WARN)).text_size(px(12.5)).child(e.clone()).test_support());
        }
        if let Some(e) = &self.questions.refused {
            col = col.child(div().id("q-refused").p(px(10.)).rounded(px(8.)).border_1().border_color(c(WARN)).text_color(c(WARN)).text_size(px(12.5)).child(format!("The board refused a change: {e}")).test_support());
        }
        // Filters.
        let mut filters = div().flex().flex_wrap().items_center().gap(px(6.));
        let state_f = self.questions.state_filter;
        filters = filters.child(button("q-filter-all", "All", if state_f.is_none() { Kind::Primary } else { Kind::Secondary }, false, cx.listener(|s, _, _, cx| {
            s.questions.state_filter = None;
            cx.notify();
        })));
        for st in Shown::ALL {
            filters = filters.child(button(format!("q-filter-{}", st.key()), format!("{} {}", st.word(), count(st)), if state_f == Some(st) { Kind::Primary } else { Kind::Secondary }, false, cx.listener(move |s, _, _, cx| {
                s.questions.state_filter = Some(st);
                cx.notify();
            })));
        }
        filters = filters.child(div().w(px(12.)));
        let src_f = self.questions.source_filter;
        filters = filters.child(button("q-source-all", "Every source", if src_f.is_none() { Kind::Primary } else { Kind::Secondary }, false, cx.listener(|s, _, _, cx| {
            s.questions.source_filter = None;
            cx.notify();
        })));
        for src in [ProofSource::Figma, ProofSource::Notion, ProofSource::Email] {
            filters = filters.child(button(format!("q-source-{}", source_word(src).to_lowercase()), source_word(src), if src_f == Some(src) { Kind::Primary } else { Kind::Secondary }, false, cx.listener(move |s, _, _, cx| {
                s.questions.source_filter = Some(src);
                cx.notify();
            })));
        }
        col = col.child(filters);
        if self.is_board_owner() {
            let lead = all.iter().filter(|i| is_open(i) && (i.owner_left.is_some() || flags_of(board, i).iter().any(|f| matches!(f, LedgerFlag::NoOwner | LedgerFlag::Conflict | LedgerFlag::Duplicate)))).count();
            if lead > 0 {
                col = col.child(div().id("q-lead").text_size(px(12.5)).text_color(c(WARN)).child(format!("{lead} open question{} need you as the lead: no owner, an owner who left, sources that disagree, or two copies of a page.", if lead == 1 { "" } else { "s" })).test_support());
            }
        }
        let focus = self.questions.focus.clone().and_then(|f| board.ledger.get(&f).cloned());
        let shown_items: Vec<LedgerItem> = all
            .into_iter()
            .filter(|i| state_f.is_none_or(|s| shown(i) == s) && src_f.is_none_or(|s| i.ask.source == s))
            .filter(|i| focus.as_ref().is_none_or(|f| f.id != i.id))
            .cloned()
            .collect();
        if let Some(f) = focus {
            col = col.child(h_label("From the screen")).child(self.render_item(&f, cx));
        }
        if shown_items.is_empty() && board.ledger.is_empty() {
            col = col.child(div().p(px(16.)).text_color(c(MUTED)).child("No questions yet. Add a Figma or Notion map in Context, or add an email thread, then Check sources."));
        }
        let mut last: Option<Shown> = None;
        for i in &shown_items {
            let st = shown(i);
            if last != Some(st) {
                col = col.child(h_label(st.word()).pt(px(6.)));
                last = Some(st);
            }
            col = col.child(self.render_item(i, cx));
        }
        div()
            .id("questions")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(20.))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                for p in paths.paths() {
                    if let Err(e) = s.add_email_file(p.clone(), cx) {
                        s.toast(e, cx);
                    }
                }
            }))
            .child(col.max_w(px(980.)))
            .test_support()
            .into_any_element()
    }

    pub fn focus_question(&mut self, id: String, cx: &mut Context<Self>) {
        self.questions.focus = Some(id);
        self.questions.state_filter = None;
        self.questions.source_filter = None;
        self.set_view(BoardView::Questions, cx);
        cx.notify();
    }

    /// Open questions of one region as pins along its top edge; a pin opens the question.
    pub fn region_pins(&self, r: &Region, (x, y, rw, _rh): (f32, f32, f32, f32), cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        let mut items: Vec<&LedgerItem> = board.ledger.values().filter(|i| !ledger::is_companion(i) && is_open(i) && i.region_id.as_deref() == Some(r.id.as_str())).collect();
        items.sort_by(|a, b| a.ask.at.cmp(&b.ask.at));
        let per_row = ((rw - 8.) / 24.).floor().max(1.) as usize;
        let mut out: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(n, i)| {
                let id = i.id.clone();
                let color = state_color(shown(i));
                div()
                    .id(SharedString::from(format!("pin-{}", i.id)))
                    .absolute()
                    .left(px(x + 6. + (n % per_row) as f32 * 24.))
                    .top(px(y + 6. + (n / per_row) as f32 * 24.))
                    .size(px(20.))
                    .rounded_full()
                    .bg(c(color))
                    .border_2()
                    .border_color(c(GROUND))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(GROUND))
                    .cursor_pointer()
                    .child("?")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| s.focus_question(id.clone(), cx)))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        // A Linear ticket that disagrees with this region's design.
        if let Some(t) = board.ledger.values().find(|i| ledger::is_ticket(i) && is_open(i) && i.region_id.as_deref() == Some(r.id.as_str())) {
            let id = t.id.clone();
            out.push(
                div()
                    .id(SharedString::from(format!("region-ticket-{}", r.id)))
                    .absolute()
                    .left(px(x + 4.))
                    .top(px(y + 32. + (items.len().saturating_sub(1) / per_row) as f32 * 24.))
                    .max_w(px(rw.max(140.)))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .bg(c(WARN))
                    .text_color(c(GROUND))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child("The ticket and the design disagree")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| s.focus_question(id.clone(), cx)))
                    .test_support()
                    .into_any_element(),
            );
        }
        let done = r.card_id.as_ref().and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json).filter(|c| c.closed.as_ref().is_some_and(|c| c.as_ == CloseAs::Done));
        let mismatch = board.ledger.values().any(|i| i.region_id.as_deref() == Some(r.id.as_str()) && is_open(i) && flags_of(board, i).contains(&LedgerFlag::Mismatch));
        if let (Some(card), true) = (done, mismatch) {
            out.push(
                div()
                    .id(SharedString::from(format!("region-mismatch-{}", r.id)))
                    .absolute()
                    .left(px(x + 4.))
                    .top(px(y + 32. + (items.len().saturating_sub(1) / per_row) as f32 * 24.))
                    .max_w(px(rw.max(140.)))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .bg(c(WARN))
                    .text_color(c(GROUND))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} is done, but questions are open", card.title))
                    .test_support()
                    .into_any_element(),
            );
        }
        out
    }

    /// The open questions inside a branch's own scope, in its panel; the root card also shows the board's count.
    pub fn render_card_questions(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        let items = ledger::open_in_scope(board, &card.id);
        let total = ledger::open_count(board);
        let root = card.parent_id.is_none();
        if items.is_empty() && !(root && total > 0) {
            return None;
        }
        let mut col = div().id("panel-questions").flex().flex_col().gap(px(6.)).child(h_label(format!("Open questions here \u{b7} {}", items.len())));
        let done = card.closed.as_ref().is_some_and(|c| c.as_ == CloseAs::Done);
        if done && !items.is_empty() {
            let frames: Vec<String> = items.iter().filter_map(|i| i.ask.frame_id.as_ref().and_then(|f| board.maps.values().find_map(|m| m.items.get(f))).map(|f| f.url.clone())).filter(|u| !u.is_empty()).collect();
            let mut row = div().id(SharedString::from(format!("panel-mismatch-{}", card.id))).flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.5)).text_color(c(WARN)).child(format!("Marked done, but {} question{} still open in the design.", items.len(), if items.len() == 1 { " is" } else { "s are" }));
            if let Some(url) = frames.first().cloned() {
                row = row.child(act(format!("panel-mismatch-link-{}", card.id), "Open the screen", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
            }
            col = col.child(row.test_support());
        }
        // Linear tickets that disagree with this branch's design, with both links.
        for t in items.iter().filter(|i| ledger::is_ticket(i)) {
            let mut row = div().id(SharedString::from(format!("panel-ticket-{}", t.id))).flex().flex_wrap().items_center().gap(px(8.)).text_size(px(12.5)).text_color(c(WARN)).child(t.ask.quote.clone());
            if !t.ask.url.is_empty() {
                let url = t.ask.url.clone();
                row = row.child(act(format!("panel-ticket-link-{}", t.id), "Open the ticket", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
            }
            if let Some(url) = ledger::frame_link(board, t) {
                row = row.child(act(format!("panel-frame-link-{}", t.id), "Open the frame", cx.listener(move |s, _, _, cx| s.open_external(&url, cx))));
            }
            col = col.child(row.test_support());
        }
        for i in items {
            let id = i.id.clone();
            let st = shown(i);
            col = col.child(
                div()
                    .id(SharedString::from(format!("panel-q-{}", i.id)))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LINE))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(RAISED)))
                    .child(div().flex().items_center().gap(px(6.)).child(pill(st.word(), state_color(st))).child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("{} \u{b7} {}", i.ask.author, day(&i.ask.at)))))
                    .child(div().text_size(px(12.5)).child(format!("\u{201c}{}\u{201d}", i.ask.quote)))
                    .on_click(cx.listener(move |s, _, _, cx| s.focus_question(id.clone(), cx)))
                    .test_support(),
            );
        }
        if root && total > 0 {
            col = col.child(act("panel-all-questions".into(), format!("All open questions on the board: {total}"), cx.listener(|s, _, _, cx| s.set_view(BoardView::Questions, cx))));
        }
        Some(col.p(px(10.)).rounded(px(10.)).bg(c(PANEL)).border_1().border_color(c(LINE)).test_support().into_any_element())
    }

    /// The line on a root card: how many questions on the board are still open.
    pub fn card_question_line(&self, card: &ThreadCard, z: f32) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        let n = if card.parent_id.is_none() { ledger::open_count(board) } else { ledger::open_in_scope(board, &card.id).len() };
        (n > 0).then(|| {
            div()
                .id(SharedString::from(format!("card-questions-{}", card.id)))
                .text_size(px(12. * z))
                .text_color(c(WARN))
                .child(format!("{n} open question{}", if n == 1 { "" } else { "s" }))
                .test_support()
                .into_any_element()
        })
    }

    /// Under an ask that carries a question: the picture and a way to open the question.
    pub fn render_ask_proof(&self, ask: &Ask, place: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = ask.note.rsplit("[question ").next().filter(|_| ask.note.contains("[question "))?.trim_end_matches(']').trim().to_string();
        let item = self.board.as_ref()?.ledger.get(&id)?;
        let mut row = div().flex().items_end().gap(px(10.));
        if let Some(p) = self.picture(format!("{place}-ask-crop-{}", ask.id), item.ask.crop.as_ref(), 160.) {
            row = row.child(p);
        }
        let open = id.clone();
        row = row.child(act(format!("{place}-ask-question-{}", ask.id), "Open the question", cx.listener(move |s, _, _, cx| s.focus_question(open.clone(), cx))));
        Some(row.into_any_element())
    }
}
