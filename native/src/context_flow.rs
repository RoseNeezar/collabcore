//! Which context a thread gets, where each item comes from, and whether this machine's copy is the newest.

use crate::board::{Board, ContextItem, ThreadCard};

#[derive(Clone, Debug, PartialEq)]
pub enum ContextFrom {
    Own,
    /// A thread above this one: its card id.
    Parent(String),
    Project,
}

#[derive(Clone, Debug)]
pub struct ThreadContext<'a> {
    pub item: &'a ContextItem,
    pub from: ContextFrom,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Freshness {
    /// This machine holds the newest content.
    Latest,
    /// A newer copy is on its way.
    Syncing,
    /// This machine holds an older copy and its owner is offline: the owner's name.
    Behind(String),
    /// Nothing here yet and its owner is offline: the owner's name.
    Waiting(String),
    /// A link with no text.
    LinkOnly,
}

/// The cards above this one, nearest first.
pub fn ancestors(board: &Board, card_id: &str) -> Vec<ThreadCard> {
    let card = |id: &str| board.cards.get(id).and_then(ThreadCard::from_json);
    let mut out: Vec<ThreadCard> = vec![];
    let mut next = card(card_id).and_then(|c| c.parent_id);
    while let Some(c) = next.as_deref().and_then(card) {
        if c.id == card_id || out.iter().any(|a| a.id == c.id) {
            break;
        }
        next = c.parent_id.clone();
        out.push(c);
    }
    out
}

/// Everything a thread gets: its own items, then its parents' (nearest first), then the project's. Oldest first in each.
pub fn for_card<'a>(board: &'a Board, card_id: &str) -> Vec<ThreadContext<'a>> {
    let of = |id: &str, from: ContextFrom| {
        let mut items: Vec<&ContextItem> = board.contexts.values().filter(|c| c.thread_card_id() == Some(id)).collect();
        items.sort_by(|a, b| a.at().cmp(b.at()).then_with(|| a.id().cmp(b.id())));
        items.into_iter().map(move |item| ThreadContext { item, from: from.clone() }).collect::<Vec<_>>()
    };
    let mut out = of(card_id, ContextFrom::Own);
    for a in ancestors(board, card_id) {
        out.extend(of(&a.id, ContextFrom::Parent(a.id.clone())));
    }
    out.extend(board.board_contexts().into_iter().map(|item| ThreadContext { item, from: ContextFrom::Project }));
    out
}
