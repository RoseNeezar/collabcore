// Port of src/shared/board.ts. The room runs the TS version, so field names and semantics must match it.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub type Json = Map<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Review {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub title: Option<String>,
    pub state: PrState,
    pub review: Option<Review>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Run {
    Idle,
    Running,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Latest {
    pub text: String,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFacts {
    pub run: Run,
    pub pending_requests: u64,
    pub pull_requests: Vec<PullRequest>,
    pub latest: Option<Latest>,
    pub seen_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct T3Ref {
    pub environment_id: String,
    pub thread_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAs {
    Done,
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Closed {
    #[serde(rename = "as")]
    pub as_: CloseAs,
    pub reason: Option<String>,
    pub by: String,
    pub at: String,
}

/// Typed view of a card whose `kind` is "thread". Cards are stored as raw JSON so other kinds round-trip untouched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCard {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub updated_at: String,
    pub owner_id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub goal: String,
    pub t3: Option<T3Ref>,
    pub facts: Option<ThreadFacts>,
    pub closed: Option<Closed>,
}

impl ThreadCard {
    pub fn from_json(card: &Json) -> Option<ThreadCard> {
        if card.get("kind").and_then(Value::as_str) != Some("thread") {
            return None;
        }
        serde_json::from_value(Value::Object(card.clone())).ok()
    }

    pub fn to_json(&self) -> Json {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Json::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: String,
    pub name: String,
    pub members: BTreeMap<String, Member>,
    pub cards: BTreeMap<String, Json>,
    pub wires: BTreeMap<String, Wire>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    #[serde(rename = "board.rename")]
    BoardRename { name: String },
    #[serde(rename = "member.put")]
    MemberPut { member: Member },
    #[serde(rename = "card.add")]
    CardAdd { card: Json },
    #[serde(rename = "card.patch")]
    CardPatch { id: String, patch: Json },
    #[serde(rename = "card.del")]
    CardDel { id: String },
    #[serde(rename = "wire.add")]
    WireAdd { wire: Wire },
    #[serde(rename = "wire.del")]
    WireDel { id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ClientMessage {
    Hello { member: Member },
    Op { op: Op },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ServerMessage {
    Snapshot { board: Board, online: Vec<String> },
    Op { op: Op, by: String },
    Presence { online: Vec<String> },
}

/// The one place board state changes, mirroring applyOp in board.ts.
pub fn apply_op(board: &mut Board, op: &Op) {
    match op {
        Op::BoardRename { name } => board.name = name.clone(),
        Op::MemberPut { member } => {
            board.members.insert(member.id.clone(), member.clone());
        }
        Op::CardAdd { card } => {
            if let Some(id) = card.get("id").and_then(Value::as_str) {
                board.cards.insert(id.to_string(), card.clone());
            }
        }
        Op::CardPatch { id, patch } => {
            let Some(card) = board.cards.get_mut(id) else { return };
            let (card_id, kind) = (card.get("id").cloned(), card.get("kind").cloned());
            for (k, v) in patch {
                card.insert(k.clone(), v.clone());
            }
            card.insert("id".into(), card_id.unwrap_or(Value::Null));
            card.insert("kind".into(), kind.unwrap_or(Value::Null));
        }
        Op::CardDel { id } => {
            board.cards.remove(id);
            board.wires.retain(|_, w| &w.from != id && &w.to != id);
            for c in board.cards.values_mut() {
                let is_child = c.get("kind").and_then(Value::as_str) == Some("thread")
                    && c.get("parentId").and_then(Value::as_str) == Some(id.as_str());
                if is_child {
                    c.insert("parentId".into(), Value::Null);
                }
            }
        }
        Op::WireAdd { wire } => {
            if board.cards.contains_key(&wire.from) && board.cards.contains_key(&wire.to) {
                board.wires.insert(wire.id.clone(), wire.clone());
            }
        }
        Op::WireDel { id } => {
            board.wires.remove(id);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotStarted,
    Working,
    NeedsSomeone,
    InReview,
    ReadyToFinish,
    Idle,
    Done,
    Dropped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::NotStarted => "Not started",
            Status::Working => "Working",
            Status::NeedsSomeone => "Needs someone",
            Status::InReview => "In review",
            Status::ReadyToFinish => "Ready to finish",
            Status::Idle => "Idle",
            Status::Done => "Done",
            Status::Dropped => "Dropped",
        }
    }
}

pub fn status_of(card: &ThreadCard) -> Status {
    if let Some(closed) = &card.closed {
        return match closed.as_ {
            CloseAs::Done => Status::Done,
            CloseAs::Dropped => Status::Dropped,
        };
    }
    let Some(f) = card.facts.as_ref().filter(|_| card.t3.is_some()) else { return Status::NotStarted };
    if f.run == Run::Waiting || f.pending_requests > 0 {
        return Status::NeedsSomeone;
    }
    if f.run == Run::Running {
        return Status::Working;
    }
    let prs: Vec<_> = f.pull_requests.iter().filter(|p| p.state != PrState::Closed).collect();
    if prs.iter().any(|p| p.state == PrState::Open) {
        return Status::InReview;
    }
    if !prs.is_empty() {
        return Status::ReadyToFinish;
    }
    Status::Idle
}

/// "2 of 3 PRs merged", or None when the thread has no PRs yet.
pub fn progress_of(card: &ThreadCard) -> Option<String> {
    let prs: Vec<_> = card.facts.iter().flat_map(|f| &f.pull_requests).filter(|p| p.state != PrState::Closed).collect();
    if prs.is_empty() {
        return None;
    }
    let merged = prs.iter().filter(|p| p.state == PrState::Merged).count();
    Some(format!("{merged} of {} PR{} merged", prs.len(), if prs.len() == 1 { "" } else { "s" }))
}

/// The link that opens a thread in the owner's desktop T3 Code.
pub fn thread_link(t3: &T3Ref) -> String {
    format!("t3code://threads/{}/{}", t3.environment_id, t3.thread_id)
}
