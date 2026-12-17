// Proposals, decisions and contract names on screen: the proposal form and discussion in a card's panel, the board's
// Decisions view, the contract names next to the scope picker, and the result picks of the finish step.
use crate::app::CollabCore;
use crate::board::*;
use crate::proposals::{Pick, decisions, outcome_word, target_label};
use crate::ui::{Kind, LINE, MUTED, PANEL, TEXT, WARN, ago, button, c, chip, h_label, text_input};
use gpui_kit::TestSupportExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// A small muted text action with a built id.
fn act(id: String, label: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div().id(ElementId::Name(id.into())).cursor_pointer().text_size(px(11.5)).text_color(c(MUTED)).hover(|s| s.text_color(c(TEXT))).child(label.into()).on_click(on_click).test_support().into_any_element()
}

fn field(label: &'static str, input: AnyElement) -> Div {
    div().flex().flex_col().gap(px(4.)).child(h_label(label)).child(input)
}

fn state_word(s: ProposalState) -> &'static str {
    match s {
        ProposalState::Open => "Open",
        ProposalState::Bounced => "Sent back",
        ProposalState::Approved => "Approved",
        ProposalState::Rejected => "Rejected",
    }
}

impl CollabCore {
    fn title_of(&self, card_id: &str) -> String {
        self.card(card_id).map(|c| c.title).unwrap_or_else(|| "a deleted card".into())
    }

    /// Contract names this branch builds against (`scope.endpoints`), next to the scope picker.
    pub fn render_endpoints(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let plan = self.can_plan(card);
        if !plan && card.scope.endpoints.is_empty() {
            return None;
        }
        let chips: Vec<AnyElement> = card
            .scope
            .endpoints
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let (cid, name) = (card.id.clone(), e.clone());
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(chip(e.clone(), 1.).text_color(c(TEXT)))
                    .when(plan, |d| d.child(act(format!("endpoint-del-{i}"), "×", cx.listener(move |s, _, _, cx| s.remove_endpoint(cid.clone(), name.clone(), cx)))))
                    .into_any_element()
            })
            .collect();
        let add = card.id.clone();
        Some(
            div()
                .id("endpoints")
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(h_label("Contracts this branch builds against"))
                .when(!chips.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(6.)).children(chips)))
                .when(card.scope.endpoints.is_empty(), |d| d.child(div().text_color(c(MUTED)).child("None yet. Add an endpoint, field or input name, like POST /quotes.")))
                .when(plan, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().child(text_input("in-endpoint", &self.inputs.endpoint)))
                            .child(button("endpoint-add", "Add", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.add_endpoint(add.clone(), window, cx)))),
                    )
                })
                .test_support()
                .into_any_element(),
        )
    }

    /// Proposals sent to this card (a small discussion each) and sent from it, plus the form to raise one.
    pub fn render_proposals(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        let mut got: Vec<&Proposal> = board.proposals.values().filter(|p| p.to == card.id && p.state != ProposalState::Bounced).collect();
        got.sort_by(|a, b| (a.state != ProposalState::Open).cmp(&(b.state != ProposalState::Open)).then_with(|| b.at.cmp(&a.at)));
        let mut sent: Vec<&Proposal> = board.proposals.values().filter(|p| p.from.as_deref() == Some(card.id.as_str())).collect();
        sent.sort_by(|a, b| b.at.cmp(&a.at));
        let can = self.can_propose(card);
        if got.is_empty() && sent.is_empty() && !can {
            return None;
        }
        let mut col = div().id("proposals").flex().flex_col().gap(px(8.)).child(h_label("Proposals"));
        for p in got {
            col = col.child(self.render_proposal(p, true, can, cx));
        }
        for p in sent {
            col = col.child(self.render_proposal(p, false, can, cx));
        }
        if can {
            col = col.child(if self.props.form.as_deref() == Some(card.id.as_str()) {
                self.render_proposal_form(card, cx)
            } else {
                let (cid, parent) = (card.id.clone(), self.title_of(card.parent_id.as_deref().unwrap_or_default()));
                div()
                    .flex()
                    .child(button("proposal-new", format!("Propose a change to {parent}"), Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_proposal_form(cid.clone(), None, window, cx))))
                    .into_any_element()
            });
        }
        Some(col.test_support().into_any_element())
    }

    /// One proposal: change, why, what it is about, who and when, replies, and the actions that fit.
    /// `incoming`: shown on the card it was sent to (approve and reject live there).
    fn render_proposal(&self, p: &Proposal, incoming: bool, can_propose: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.as_ref() else { return div().into_any_element() };
        let bounced = p.state == ProposalState::Bounced;
        let open = p.state == ProposalState::Open;
        let who = if p.by == "room" {
            "From a change in the source".to_string()
        } else {
            let from = p.from.as_deref().map(|f| self.title_of(f)).unwrap_or_default();
            if incoming { format!("{} from {from}", self.name_of(&p.by)) } else { format!("{} to {}", self.name_of(&p.by), self.title_of(&p.to)) }
        };
        let decision = board.decisions.values().find(|d| d.proposal_id.as_deref() == Some(p.id.as_str()));
        let mut body = div()
            .id(SharedString::from(format!("proposal-{}", p.id)))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(if bounced || (incoming && open) { WARN } else { LINE }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(chip(state_word(p.state), 1.).when(bounced, |d| d.text_color(c(WARN))))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(c(MUTED)).child(format!("{who}, {}", ago(&p.at)))),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(p.change.clone()))
            .child(div().text_color(c(MUTED)).child(format!("Why: {}", p.reason)))
            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("About: {}", target_label(board, &p.target))))
            .when(!p.added.is_empty(), |d| d.child(div().id(SharedString::from(format!("proposal-added-{}", p.id))).child(format!("Added: {}", p.added.join(", "))).test_support()))
            .when(!p.removed.is_empty(), |d| d.child(div().child(format!("Removed: {}", p.removed.join(", ")))));
        if bounced {
            let check = p.check.as_deref().map(|c| crate::proposals::plain_ids(board, c)).unwrap_or_else(|| "it did not pass the board's checks".into());
            body = body.child(
                div()
                    .id(SharedString::from(format!("proposal-check-{}", p.id)))
                    .text_color(c(WARN))
                    .child(format!("Sent back: {check}. Are you sure? Change it and send it again."))
                    .test_support(),
            );
            if can_propose && let Some(from) = p.from.clone() {
                let pid = p.id.clone();
                body = body.child(div().flex().child(button(format!("proposal-resend-{}", p.id), "Edit and send again", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_proposal_form(from.clone(), Some(pid.clone()), window, cx)))));
            }
            return body.test_support().into_any_element();
        }
        for (i, r) in p.replies.iter().enumerate() {
            body = body.child(
                div()
                    .id(SharedString::from(format!("proposal-reply-{}-{i}", p.id)))
                    .flex()
                    .gap(px(6.))
                    .pl(px(8.))
                    .border_l_2()
                    .border_color(c(LINE))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(self.name_of(&r.by)))
                    .child(div().flex_1().min_w_0().child(r.text.clone()))
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(ago(&r.at)))
                    .test_support(),
            );
        }
        if let Some(d) = decision {
            body = body.child(div().child(format!("{} by {}: {}", outcome_word(d.outcome), self.name_of(&d.by), d.why)));
        } else if !incoming && open {
            body = body.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("Waiting for {} to decide", self.title_of(&p.to))));
        }
        if self.props.replying.as_deref() == Some(p.id.as_str()) {
            let send = p.id.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(text_input("in-reply", &self.inputs.reply)))
                    .child(button(format!("proposal-reply-send-{}", p.id), "Reply", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.send_reply(send.clone(), window, cx)))),
            );
        }
        let resolving = self.props.resolving.as_ref().filter(|(id, _)| *id == p.id).map(|(_, o)| *o);
        if let Some(outcome) = resolving {
            let word = if outcome == ProposalState::Approved { "Approve" } else { "Reject" };
            body = body.child(field("Why? The decision log keeps it.", text_input("in-why", &self.inputs.why))).child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button(format!("proposal-resolve-{}", p.id), word, Kind::Primary, false, cx.listener(|s, _, window, cx| s.resolve(window, cx))))
                    .child(button("proposal-resolve-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.props.resolving = None;
                        cx.notify()
                    }))),
            );
        } else {
            let (rid, aid, xid) = (p.id.clone(), p.id.clone(), p.id.clone());
            let decide = incoming && open && self.can_resolve(p);
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(decide, |d| {
                        d.child(button(format!("proposal-approve-{}", p.id), "Approve", Kind::Primary, false, cx.listener(move |s, _, window, cx| s.open_resolve(aid.clone(), ProposalState::Approved, window, cx))))
                            .child(button(format!("proposal-reject-{}", p.id), "Reject", Kind::Secondary, false, cx.listener(move |s, _, window, cx| s.open_resolve(xid.clone(), ProposalState::Rejected, window, cx))))
                    })
                    .when(self.props.replying.as_deref() != Some(p.id.as_str()), |d| d.child(act(format!("proposal-reply-open-{}", p.id), "Reply", cx.listener(move |s, _, window, cx| s.open_reply(rid.clone(), window, cx))))),
            );
        }
        body.test_support().into_any_element()
    }

    fn render_proposal_form(&self, card: &ThreadCard, cx: &mut Context<Self>) -> AnyElement {
        let pick = self.props.pick.clone();
        let mut targets: Vec<AnyElement> = self
            .target_options(card)
            .into_iter()
            .enumerate()
            .map(|(i, (kind, id, label))| {
                let on = pick == Some(Pick::Scoped(kind, id.clone()));
                chip(label, 1.)
                    .id(SharedString::from(format!("proposal-target-{i}")))
                    .cursor_pointer()
                    .when(on, |d| d.border_color(c(TEXT)).text_color(c(TEXT)))
                    .on_click(cx.listener(move |s, _, _, cx| s.pick_target(Pick::Scoped(kind, id.clone()), cx)))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        let other = matches!(pick, Some(Pick::Other(_)));
        targets.push(
            chip("Something else", 1.)
                .id("proposal-target-other")
                .cursor_pointer()
                .when(other, |d| d.border_color(c(TEXT)).text_color(c(TEXT)))
                .on_click(cx.listener(|s, _, _, cx| s.pick_target(Pick::Other(TargetKind::Contract), cx)))
                .test_support()
                .into_any_element(),
        );
        let (send, parent) = (card.id.clone(), self.title_of(card.parent_id.as_deref().unwrap_or_default()));
        div()
            .id("proposal-form")
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(c(PANEL))
            .border_1()
            .border_color(c(LINE))
            .rounded(px(10.))
            .child(field("What should change", text_input("in-proposal-change", &self.inputs.proposal_change)))
            .child(field("Why", text_input("in-proposal-reason", &self.inputs.proposal_reason)))
            .child(field("About", div().flex().flex_wrap().gap(px(6.)).children(targets).into_any_element()))
            .when(other, |d| d.child(field("A contract name, or a page as mapId/pageId", text_input("in-proposal-target", &self.inputs.proposal_target))))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button("proposal-send", format!("Send to {parent}"), Kind::Primary, false, cx.listener(move |s, _, window, cx| s.send_proposal_form(send.clone(), window, cx))))
                    .child(button("proposal-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                        s.props.form = None;
                        cx.notify()
                    }))),
            )
            .test_support()
            .into_any_element()
    }

    /// The board's decision log, newest first, with a form to log a decision made elsewhere.
    pub fn render_decisions(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.as_ref() else { return div().into_any_element() };
        let rows: Vec<AnyElement> = decisions(board)
            .into_iter()
            .map(|d| {
                let pid = d.proposal_id.clone();
                div()
                    .id(SharedString::from(format!("decision-{}", d.id)))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(14.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(if d.possibly_reversed_by.is_some() { WARN } else { LINE }))
                    .rounded(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(d.text.clone()))
                            .child(chip(outcome_word(d.outcome), 1.).text_color(c(TEXT))),
                    )
                    .child(div().child(format!("Why: {}", d.why)))
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("{}, {}", self.name_of(&d.by), ago(&d.at))))
                    .when_some(d.target.as_ref().filter(|t| t.kind == "ledger").and_then(|t| board.ledger.get(&t.id)), |el, item| {
                        let qid = item.id.clone();
                        el.child(act(format!("decision-question-{}", d.id), format!("About the question \u{201c}{}\u{201d}", item.ask.quote), cx.listener(move |s, _, _, cx| s.focus_question(qid.clone(), cx))))
                    })
                    .when_some(d.target.as_ref().filter(|t| t.kind != "ledger"), |el, t| {
                        let t = ProposalTarget { kind: match t.kind.as_str() { "region" => TargetKind::Region, "page" => TargetKind::Page, _ => TargetKind::Contract }, id: t.id.clone() };
                        el.child(div().text_size(px(11.5)).text_color(c(MUTED)).child(format!("About: {}", target_label(board, &t))))
                    })
                    .when(d.possibly_reversed_by.is_some(), |el| {
                        el.child(div().id(SharedString::from(format!("decision-reversed-{}", d.id))).text_color(c(WARN)).child("A later answer may reverse this.").test_support())
                    })
                    .when_some(pid, |el, pid| {
                        el.child(act(format!("decision-proposal-{}", d.id), "Open the proposal", cx.listener(move |s, _, window, cx| s.open_proposal_card(&pid, window, cx))))
                    })
                    .test_support()
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let form = self.props.logging.then(|| {
            div()
                .id("decision-form")
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .bg(c(PANEL))
                .border_1()
                .border_color(c(LINE))
                .rounded(px(10.))
                .child(field("What was decided", text_input("in-decision-text", &self.inputs.decision_text)))
                .child(field("Why", text_input("in-decision-why", &self.inputs.decision_why)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button("decision-save", "Log it", Kind::Primary, false, cx.listener(|s, _, _, cx| s.log_decision(cx))))
                        .child(button("decision-cancel", "Cancel", Kind::Ghost, false, cx.listener(|s, _, _, cx| {
                            s.props.logging = false;
                            cx.notify()
                        }))),
                )
                .test_support()
        });
        div()
            .id("decisions")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(40.))
                    .py(px(28.))
                    .max_w(px(860.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Decisions"))
                            .child(div().flex_1())
                            .when(!self.props.logging, |d| d.child(button("decision-new", "Log a decision", Kind::Secondary, false, cx.listener(|s, _, window, cx| s.open_log(window, cx))))),
                    )
                    .child(div().text_color(c(MUTED)).child("What the board decided and why, newest first. Log one made elsewhere, like in a meeting."))
                    .children(form)
                    .when(empty, |d| d.child(div().text_color(c(MUTED)).child("No decisions yet.")))
                    .children(rows),
            )
            .test_support()
            .into_any_element()
    }

    /// The finish step's result picks: which of the card's context items the report should list.
    pub fn render_finish_results(&self, card: &ThreadCard, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.board.as_ref()?;
        let items = board.contexts_for_thread(&card.id);
        if items.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = items
            .into_iter()
            .map(|it| {
                let id = it.id().to_string();
                let on = self.props.results.contains(&id);
                let label = match it {
                    ContextItem::Link { title, url, .. } => format!("{title} ({url})"),
                    ContextItem::File { name, .. } => name.clone(),
                };
                div()
                    .id(SharedString::from(format!("finish-result-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_color(c(if on { TEXT } else { MUTED }))
                    .child(div().w(px(14.)).child(if on { "☑" } else { "☐" }))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_result(id.clone(), cx)))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        Some(div().id("finish-results").w_full().flex().flex_col().gap(px(6.)).child(h_label("Which of these are results? The report lists them.")).children(rows).test_support().into_any_element())
    }
}
