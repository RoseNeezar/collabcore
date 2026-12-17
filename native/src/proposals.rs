// Proposals, replies, decisions, contract names in scope, and the finish step's result picks: the app side of the
// room's proposal rules. The room checks every proposal (scope, clash, duplicate) and makes the decisions and notices.
use crate::app::CollabCore;
use crate::board::*;
use crate::pull_server::Ask;
use crate::t3;
use futures::StreamExt;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

/// What the open proposal form is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// One of the card's own scope entries.
    Scoped(TargetKind, String),
    /// A typed target (it may be out of scope; the room then sends it back).
    Other(TargetKind),
}

/// Proposal and decision state of this app that is not on the board.
#[derive(Default)]
pub struct ProposalsUi {
    /// Card whose proposal form is open.
    pub form: Option<String>,
    pub pick: Option<Pick>,
    /// Proposal whose reply box is open.
    pub replying: Option<String>,
    /// Proposal whose "why" box is open, and the outcome it will send. It stays open until sent or cancelled.
    pub resolving: Option<(String, ProposalState)>,
    /// Must-review notice whose Skip waits for a confirm click.
    pub skip_confirm: Option<String>,
    /// The Decisions view's "log a decision" form.
    pub logging: bool,
    /// Context items ticked as results in the open finish step.
    pub results: BTreeSet<String>,
}

/// Notices sent to a card: new ones first, then newest first. The panel and the MCP server both use this order.
pub fn inbox(board: &Board, card_id: &str) -> Vec<Notice> {
    let mut notices: Vec<Notice> = board.notices.values().filter(|n| n.to == card_id).cloned().collect();
    notices.sort_by(|a, b| (a.state != NoticeState::New).cmp(&(b.state != NoticeState::New)).then_with(|| b.at.cmp(&a.at)).then_with(|| b.id.cmp(&a.id)));
    notices
}

fn name_in(board: &Board, id: &str) -> String {
    match board.members.get(id) {
        Some(m) => m.name.clone(),
        None if id == "room" => "the board".into(),
        None => "someone".into(),
    }
}

fn short(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}

/// Where a notice comes from, in words: the page, the decision or proposal, the card.
pub fn notice_source(board: &Board, n: &Notice) -> String {
    let mut parts = vec![];
    if let Some(map) = board.maps.get(&n.from.source) {
        match n.from.item_id.as_ref().and_then(|i| map.items.get(i)) {
            Some(item) => parts.push(format!("Page \"{}\" in {}", item.title, map.title)),
            None => parts.push(format!("Map {}", map.title)),
        }
    }
    if let Some(d) = n.from.decision_id.as_ref().and_then(|d| board.decisions.get(d)) {
        parts.push(format!("Decision by {}: {}", name_in(board, &d.by), short(&d.why, 120)));
    } else if n.from.source == "proposal"
        && let Some(p) = n.from.item_id.as_ref().and_then(|p| board.proposals.get(p))
    {
        parts.push(format!("Proposal: {}", short(&p.change, 120)));
    } else if n.from.source == "ledger" {
        parts.push("An open question on the board".into());
    }
    if let Some(card) = n.from.card_id.as_ref().filter(|c| **c != n.to).and_then(|c| board.cards.get(c)).and_then(ThreadCard::from_json) {
        parts.push(format!("Card \"{}\"", card.title));
    }
    parts.join(" · ")
}

/// A room message with the proposal and decision ids it names swapped for their words.
pub fn plain_ids(board: &Board, text: &str) -> String {
    let mut out = text.replace("proposal ", "").replace("decision ", "");
    for p in board.proposals.values().filter(|p| text.contains(&p.id)) {
        out = out.replace(&p.id, &format!("\"{}\"", short(&p.change, 80)));
    }
    for d in board.decisions.values().filter(|d| text.contains(&d.id)) {
        out = out.replace(&d.id, &format!("\"{}\"", short(&d.text, 80)));
    }
    if out.contains('"') { out } else { text.to_string() }
}

/// Every decision, newest first.
pub fn decisions(board: &Board) -> Vec<&Decision> {
    let mut out: Vec<&Decision> = board.decisions.values().collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
    out
}

pub fn decisions_json(board: &Board) -> Vec<Value> {
    decisions(board)
        .into_iter()
        .map(|d| {
            json!({ "id": d.id, "text": d.text, "why": d.why, "outcome": d.outcome, "by": d.by, "byName": name_in(board, &d.by), "at": d.at,
                    "proposalId": d.proposal_id, "ledgerId": d.ledger_id, "target": d.target, "possiblyReversedBy": d.possibly_reversed_by })
        })
        .collect()
}

/// A proposal's target in words.
pub fn target_label(board: &Board, t: &ProposalTarget) -> String {
    let page = |id: &str| -> Option<String> {
        let (m, i) = id.split_once('/').map_or((id, None), |(m, i)| (m, Some(i)));
        let map = board.maps.get(m)?;
        Some(match i {
            Some(i) => map.items.get(i)?.title.clone(),
            None => map.title.clone(),
        })
    };
    match t.kind {
        TargetKind::Region => format!("Region {}", board.regions.get(&t.id).map_or(t.id.clone(), |r| r.label.clone())),
        TargetKind::Page => format!("Page {}", page(&t.id).unwrap_or_else(|| t.id.clone())),
        TargetKind::Contract => match page(&t.id) {
            Some(title) => format!("Contract of page {title}"),
            None => format!("Contract {}", t.id),
        },
    }
}

pub fn outcome_word(o: DecisionOutcome) -> &'static str {
    match o {
        DecisionOutcome::Approved => "Approved",
        DecisionOutcome::Rejected => "Rejected",
        DecisionOutcome::Logged => "Logged by hand",
        DecisionOutcome::Confirmed => "Confirmed",
    }
}

impl CollabCore {
    /// The driver or the creator of a card with a parent may propose from it.
    pub fn can_propose(&self, card: &ThreadCard) -> bool {
        card.parent_id.as_ref().is_some_and(|p| self.card(p).is_some()) && (self.drives(card) || card.owner_id == self.my_id())
    }

    /// The target card's creator or the board owner decides.
    pub fn can_resolve(&self, p: &Proposal) -> bool {
        self.card(&p.to).is_some_and(|c| c.owner_id == self.my_id()) || self.is_board_owner()
    }

    /// The card's scope as proposal targets: regions, pages and contract names.
    pub fn target_options(&self, card: &ThreadCard) -> Vec<(TargetKind, String, String)> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        let mut out = vec![];
        for r in &card.scope.regions {
            out.push((TargetKind::Region, r.clone(), target_label(board, &ProposalTarget { kind: TargetKind::Region, id: r.clone() })));
        }
        for (m, i) in crate::maps::items_in(board, &card.scope.sources) {
            out.push((TargetKind::Page, format!("{}/{}", m.id, i.id), format!("Page {}", i.title)));
        }
        let mut names: Vec<String> = card.scope.endpoints.clone();
        for r in card.scope.regions.iter().filter_map(|r| board.regions.get(r)) {
            names.extend(r.endpoints.iter().cloned());
        }
        let mut seen = BTreeSet::new();
        for n in names.into_iter().filter(|n| seen.insert(n.clone())) {
            out.push((TargetKind::Contract, n.clone(), format!("Contract {n}")));
        }
        out
    }

    pub fn open_proposal_form(&mut self, card_id: String, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let old = from.and_then(|id| self.board.as_ref()?.proposals.get(&id).cloned());
        let (change, reason, target) = old.as_ref().map_or((String::new(), String::new(), String::new()), |p| (p.change.clone(), p.reason.clone(), p.target.id.clone()));
        self.props.pick = old.map(|p| Pick::Other(p.target.kind));
        self.props.form = Some(card_id);
        self.inputs.proposal_change.update(cx, |s, cx| {
            s.set_value(change, window, cx);
            s.focus(window, cx);
        });
        self.inputs.proposal_reason.update(cx, |s, cx| s.set_value(reason, window, cx));
        self.inputs.proposal_target.update(cx, |s, cx| s.set_value(target, window, cx));
        cx.notify();
    }

    pub fn pick_target(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.props.pick = Some(pick);
        cx.notify();
    }

    /// Sends a proposal from a card to its parent. The room answers with it open, or bounced with the reason.
    /// The panel and the MCP server's send_proposal both come here.
    pub fn submit_proposal(&mut self, card_id: &str, change: &str, reason: &str, target: ProposalTarget, cx: &mut Context<Self>) -> Result<String, String> {
        let card = self.card(card_id).ok_or_else(|| format!("No card {card_id}."))?;
        if !self.can_propose(&card) {
            return Err("Only the person building this branch, or who made it, can propose from it, and it needs a parent card.".into());
        }
        let (change, reason, tid) = (change.trim(), reason.trim(), target.id.trim());
        if change.is_empty() || reason.is_empty() {
            return Err("Say what should change and why.".into());
        }
        if tid.is_empty() {
            return Err("Pick what the change is about.".into());
        }
        if change.chars().count() > MAX_TEXT || reason.chars().count() > MAX_TEXT {
            return Err(format!("Keep it under {MAX_TEXT} characters."));
        }
        if !self.live {
            return Err("Not connected to the board right now.".into());
        }
        let proposal = Proposal {
            id: uuid::Uuid::new_v4().to_string(),
            from: Some(card.id.clone()),
            to: card.parent_id.clone().unwrap_or_default(),
            by: self.my_id().into(),
            change: change.into(),
            reason: reason.into(),
            target: ProposalTarget { kind: target.kind, id: tid.into() },
            added: vec![],
            removed: vec![],
            state: ProposalState::Open,
            check: None,
            replies: vec![],
            at: t3::now_iso(),
        };
        let id = proposal.id.clone();
        if !self.send(Op::ProposalAdd { proposal }, cx) {
            return Err("Not connected to the board right now.".into());
        }
        Ok(id)
    }

    pub fn send_proposal_form(&mut self, card_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.inputs.proposal_target.read(cx).value().to_string();
        let target = match self.props.pick.clone() {
            Some(Pick::Scoped(kind, id)) => ProposalTarget { kind, id },
            Some(Pick::Other(kind)) => ProposalTarget { kind, id: typed },
            None => return self.toast("Pick what the change is about", cx),
        };
        let change = self.inputs.proposal_change.read(cx).value().to_string();
        let reason = self.inputs.proposal_reason.read(cx).value().to_string();
        match self.submit_proposal(&card_id, &change, &reason, target, cx) {
            Err(e) => self.toast(e, cx),
            Ok(_) => {
                self.props.form = None;
                self.props.pick = None;
                for input in [&self.inputs.proposal_change, &self.inputs.proposal_reason, &self.inputs.proposal_target] {
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                }
                cx.notify();
            }
        }
    }

    pub fn open_reply(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.props.replying = Some(id);
        self.inputs.reply.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn send_reply(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.inputs.reply.read(cx).value().trim().to_string();
        if text.is_empty() || text.chars().count() > MAX_TEXT {
            return self.toast(format!("Write a reply under {MAX_TEXT} characters"), cx);
        }
        if self.send(Op::ProposalReply { id, text, by: None, at: None }, cx) {
            self.props.replying = None;
            self.inputs.reply.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        }
    }

    pub fn open_resolve(&mut self, id: String, outcome: ProposalState, window: &mut Window, cx: &mut Context<Self>) {
        self.props.resolving = Some((id, outcome));
        self.inputs.why.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Approve or reject with a required why. Sent as is: when someone else decided first, the board says so.
    pub fn resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, outcome)) = self.props.resolving.clone() else { return };
        let why = self.inputs.why.read(cx).value().trim().to_string();
        if why.is_empty() || why.chars().count() > MAX_TEXT {
            return self.toast("Say why, so the decision log explains it", cx);
        }
        if self.send(Op::ProposalResolve { id, outcome, why }, cx) {
            self.props.resolving = None;
            self.inputs.why.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        }
    }

    pub fn open_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.props.logging = true;
        self.inputs.decision_text.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        self.inputs.decision_why.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    /// A decision made elsewhere (a meeting), logged by hand. Anyone on the board may log one.
    pub fn log_decision(&mut self, cx: &mut Context<Self>) {
        let text = self.inputs.decision_text.read(cx).value().trim().to_string();
        let why = self.inputs.decision_why.read(cx).value().trim().to_string();
        if text.is_empty() || why.is_empty() {
            return self.toast("Say what was decided and why", cx);
        }
        if text.chars().count() > MAX_TEXT || why.chars().count() > MAX_TEXT {
            return self.toast(format!("Keep it under {MAX_TEXT} characters"), cx);
        }
        let decision = Decision {
            id: uuid::Uuid::new_v4().to_string(),
            proposal_id: None,
            ledger_id: None,
            by: self.my_id().into(),
            text,
            why,
            outcome: DecisionOutcome::Logged,
            target: None,
            possibly_reversed_by: None,
            at: t3::now_iso(),
        };
        if self.send(Op::DecisionAdd { decision }, cx) {
            self.props.logging = false;
            cx.notify();
        }
    }

    /// Opens the card a decision's proposal was sent to.
    pub fn open_proposal_card(&mut self, proposal_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.board.as_ref().and_then(|b| b.proposals.get(proposal_id)).map(|p| p.to.clone()) else { return };
        self.set_view(crate::app::BoardView::Map, cx);
        self.select(Some(to), Some(window), cx);
    }

    /// Contract names (endpoints, fields, inputs) this branch builds against. Creator or board owner.
    pub fn add_endpoint(&mut self, card_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.card(&card_id).filter(|c| self.can_plan(c)) else { return };
        let name = self.inputs.endpoint.read(cx).value().trim().to_string();
        if name.is_empty() || card.scope.endpoints.contains(&name) {
            return;
        }
        let mut scope = card.scope.clone();
        scope.endpoints.push(name);
        self.patch(&card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
        self.inputs.endpoint.update(cx, |s, cx| s.set_value("", window, cx));
    }

    pub fn remove_endpoint(&mut self, card_id: String, name: String, cx: &mut Context<Self>) {
        let Some(card) = self.card(&card_id).filter(|c| self.can_plan(c)) else { return };
        let mut scope = card.scope.clone();
        scope.endpoints.retain(|e| *e != name);
        self.patch(&card_id, json!({ "scope": scope, "updatedAt": t3::now_iso() }), cx);
    }

    /// Skip on a must-review notice asks once more before it goes.
    pub fn ask_skip(&mut self, id: String, cx: &mut Context<Self>) {
        let strong = self.board.as_ref().and_then(|b| b.notices.get(&id)).is_some_and(|n| n.kind == NoticeKind::MustReview);
        if strong && self.props.skip_confirm.as_deref() != Some(id.as_str()) {
            self.props.skip_confirm = Some(id);
            return cx.notify();
        }
        self.props.skip_confirm = None;
        self.skip_notice(id, cx);
    }

    pub fn toggle_result(&mut self, ctx_id: String, cx: &mut Context<Self>) {
        if !self.props.results.remove(&ctx_id) {
            self.props.results.insert(ctx_id);
        }
        cx.notify();
    }

    /// Titles and links of the context items ticked as results, in board order.
    pub fn picked_results(&self, card_id: &str) -> Vec<(String, Option<String>)> {
        let Some(board) = self.board.as_ref() else { return vec![] };
        board
            .contexts_for_thread(card_id)
            .into_iter()
            .filter(|c| self.props.results.contains(c.id()))
            .map(|c| match c {
                ContextItem::Link { title, url, .. } => (title.clone(), Some(url.clone())),
                ContextItem::File { name, .. } => (name.clone(), None),
            })
            .collect()
    }

    /// Hands send_proposal requests from the MCP server to the same path the panel uses.
    pub fn start_proposal_inbox(&mut self, cx: &mut Context<Self>) {
        let Some(server) = &self.maps.pull else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Ask>();
        server.data.lock().unwrap().asks = Some(tx);
        cx.spawn(async move |this, cx| {
            while let Some(ask) = rx.next().await {
                if this.update(cx, |s, cx| s.ask_from_thread(ask, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn ask_from_thread(&mut self, ask: Ask, cx: &mut Context<Self>) {
        let kind = match ask.kind.as_str() {
            "region" => TargetKind::Region,
            "page" => TargetKind::Page,
            "contract" => TargetKind::Contract,
            _ => return drop(ask.reply.send(Err("targetKind must be region, page or contract.".into()))),
        };
        match self.card(&ask.card_id) {
            None => return drop(ask.reply.send(Err(format!("No card {}.", ask.card_id)))),
            Some(c) if !self.drives(&c) => return drop(ask.reply.send(Err("You can send proposals only from cards you drive.".into()))),
            Some(_) => {}
        }
        let id = match self.submit_proposal(&ask.card_id, &ask.change, &ask.reason, ProposalTarget { kind, id: ask.target.clone() }, cx) {
            Ok(id) => id,
            Err(e) => return drop(ask.reply.send(Err(e))),
        };
        let reply = ask.reply;
        cx.spawn(async move |this, cx| {
            for _ in 0..150 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if let Some(v) = this.update(cx, |s, _| s.verdict(&id)).ok().flatten() {
                    let _ = reply.send(v);
                    return;
                }
            }
            let _ = reply.send(Err("The board did not answer in time.".into()));
        })
        .detach();
    }

    /// The room's answer to a proposal this app sent: open or bounced (with the reason), or refused.
    fn verdict(&self, id: &str) -> Option<Result<Value, String>> {
        if let Some(p) = self.board.as_ref().and_then(|b| b.proposals.get(id)) {
            return Some(Ok(json!({ "id": p.id, "state": p.state, "check": p.check, "to": p.to })));
        }
        let r = self.last_refused.as_ref()?;
        (r["op"] == "proposal.add" && r["id"] == id).then(|| Err(format!("The board refused it: {}", r["reason"].as_str().unwrap_or_default())))
    }

    /// Phase 3 keys of the automation state.
    #[cfg(feature = "automation")]
    pub fn proposals_state(&self) -> Value {
        let decisions = self.board.as_ref().map(decisions_json).unwrap_or_default();
        json!({
            "decisions": decisions,
            "proposalForm": self.props.form,
            "proposalPick": self.props.pick.as_ref().map(|p| format!("{p:?}")),
            "replying": self.props.replying,
            "resolving": self.props.resolving.as_ref().map(|(id, _)| id),
            "skipConfirm": self.props.skip_confirm,
            "loggingDecision": self.props.logging,
            "finishResults": self.props.results,
        })
    }
}
