// The shared board: what every member's app and the room service agree on.
// A card stores facts; the status shown on screen is always derived by statusOf().

export type MemberId = string;
export type CardId = string;

export type Member = { id: MemberId; name: string; color: string };

export type PullRequest = {
  number: number;
  url: string;
  title: string | null;
  state: "open" | "merged" | "closed";
  review: "approved" | "changes-requested" | "review-required" | null;
};

/** What the owner's bridge last read from their local T3 Code. Only the owner's app writes this. */
export type ThreadFacts = {
  run: "idle" | "running" | "waiting";
  pendingRequests: number;
  pullRequests: PullRequest[];
  latest: { text: string; at: string } | null;
  seenAt: string;
};

type Placed = { id: CardId; x: number; y: number; updatedAt: string };

export type ThreadCard = Placed & {
  kind: "thread";
  ownerId: MemberId;
  parentId: CardId | null;
  title: string;
  goal: string;
  /** Null until the owner launches or attaches a T3 Code thread. */
  t3: { environmentId: string; threadId: string } | null;
  facts: ThreadFacts | null;
  closed: { as: "done" | "dropped"; reason: string | null; by: MemberId; at: string } | null;
};

export type ContextCard = Placed & {
  kind: "context";
  by: MemberId;
  source: "link" | "file" | "text";
  title: string;
  url: string | null;
  /** The text every agent reads, so everyone works from the same words. */
  snapshot: { text: string; at: string } | null;
};

export type NoteCard = Placed & { kind: "note"; by: MemberId; text: string };

export type Card = ThreadCard | ContextCard | NoteCard;

/** A context card or note attached to the card it informs. */
export type Wire = { id: string; from: CardId; to: CardId };

export type Board = {
  id: string;
  name: string;
  members: Record<MemberId, Member>;
  cards: Record<CardId, Card>;
  wires: Record<string, Wire>;
};

// Patches merge top-level fields, so a teammate dragging a card (x, y) never clobbers
// the owner's bridge writing facts on the same card.
export type Op =
  | { op: "board.rename"; name: string }
  | { op: "member.put"; member: Member }
  | { op: "card.add"; card: Card }
  | { op: "card.patch"; id: CardId; patch: Record<string, unknown> }
  | { op: "card.del"; id: CardId }
  | { op: "wire.add"; wire: Wire }
  | { op: "wire.del"; id: string };

export type ClientMessage = { t: "hello"; member: Member } | { t: "op"; op: Op };

export type ServerMessage =
  | { t: "snapshot"; board: Board; online: MemberId[] }
  | { t: "op"; op: Op; by: MemberId }
  | { t: "presence"; online: MemberId[] };

/** The one place board state changes. The room service and every client run this same function. */
export function applyOp(board: Board, op: Op): Board {
  switch (op.op) {
    case "board.rename":
      return { ...board, name: op.name };
    case "member.put":
      return { ...board, members: { ...board.members, [op.member.id]: op.member } };
    case "card.add":
      return { ...board, cards: { ...board.cards, [op.card.id]: op.card } };
    case "card.patch": {
      const card = board.cards[op.id];
      if (!card) return board;
      return { ...board, cards: { ...board.cards, [op.id]: { ...card, ...op.patch, id: card.id, kind: card.kind } as Card } };
    }
    case "card.del": {
      const { [op.id]: _gone, ...cards } = board.cards;
      const wires = Object.fromEntries(Object.entries(board.wires).filter(([, w]) => w.from !== op.id && w.to !== op.id));
      for (const c of Object.values(cards)) if (c.kind === "thread" && c.parentId === op.id) cards[c.id] = { ...c, parentId: null };
      return { ...board, cards, wires };
    }
    case "wire.add":
      return board.cards[op.wire.from] && board.cards[op.wire.to] ? { ...board, wires: { ...board.wires, [op.wire.id]: op.wire } } : board;
    case "wire.del": {
      const { [op.id]: _gone, ...wires } = board.wires;
      return { ...board, wires };
    }
  }
}

export type ThreadStatus = "not-started" | "working" | "needs-someone" | "in-review" | "ready-to-finish" | "idle" | "done" | "dropped";

export const STATUS_LABEL: Record<ThreadStatus, string> = {
  "not-started": "Not started",
  working: "Working",
  "needs-someone": "Needs someone",
  "in-review": "In review",
  "ready-to-finish": "Ready to finish",
  idle: "Idle",
  done: "Done",
  dropped: "Dropped",
};

export function statusOf(card: ThreadCard): ThreadStatus {
  if (card.closed) return card.closed.as;
  const f = card.facts;
  if (!card.t3 || !f) return "not-started";
  if (f.run === "waiting" || f.pendingRequests > 0) return "needs-someone";
  if (f.run === "running") return "working";
  const prs = f.pullRequests.filter((p) => p.state !== "closed");
  if (prs.some((p) => p.state === "open")) return "in-review";
  if (prs.length > 0) return "ready-to-finish";
  return "idle";
}

/** "2 of 3 PRs merged", or null when the thread has no PRs yet. */
export function progressOf(card: ThreadCard): string | null {
  const prs = (card.facts?.pullRequests ?? []).filter((p) => p.state !== "closed");
  if (!prs.length) return null;
  return `${prs.filter((p) => p.state === "merged").length} of ${prs.length} PR${prs.length === 1 ? "" : "s"} merged`;
}

/** The link that opens a thread in the owner's desktop T3 Code. */
export function threadLink(t3: NonNullable<ThreadCard["t3"]>): string {
  return `t3code://threads/${t3.environmentId}/${t3.threadId}`;
}
