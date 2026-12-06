// The shared board: what every member's app and the room service agree on.
// A card stores facts; the status shown on screen is always derived by statusOf().

export type MemberId = string;
export type CardId = string;

export type Member = {
  id: MemberId;
  name: string;
  color: string;
  /** Verified account identifier (e.g. "github:12345"), set only by the room service. */
  accountId?: string;
  /** Verified account handle (e.g. GitHub login), set only by the room service. */
  handle?: string;
  /** True when the member's identity came from a verified sign-in. */
  verified?: boolean;
};

export type BoardExpiry = {
  lastActivityAt: number;
  warnAt: number;
  expiresAt: number;
  warning: boolean;
};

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

/**
 * One member asking another to look at a thread, or anyone when `to` is null.
 * A note is an ask from someone other than the owner, aimed at the owner.
 * An ask on the board is always open: accepting, dismissing or withdrawing it removes it.
 */
export type Ask = { id: string; cardId: CardId; from: MemberId; to: MemberId | null; note: string; at: string };

export type AskOutcome = "accepted" | "dismissed" | "withdrawn";

export type SharingMode = "none" | "direct" | "stored";

/** Per-board address lookup setting for Direct mode (never carries board or file content). */
export type DirectLookup =
  | { kind: "default" }
  | { kind: "custom"; server: string }
  | { kind: "none" };

export const PROTOCOL_VERSION = 2;

export type ContextSource = "notion" | "google-drive" | "figma" | "slack" | "github" | "link";

export type ContextVia = "mcp" | "link";

export type ContextScope = { kind: "board" } | { kind: "thread"; cardId: CardId };

export type ContextLink = {
  id: string;
  kind: "link";
  url: string;
  title: string;
  source: ContextSource;
  /** Source-specific normalized kind, e.g. "page", "doc", "design", "channel", "issue", "pr", "link". */
  docKind?: string;
  /** How this item was resolved ("mcp" when fetched via adapter, "link" for URL-only). */
  via?: ContextVia;
  /** RFC 3339 timestamp of the last successful MCP fetch (text itself stays local). */
  fetchedAt?: string;
  /** Whether the owner has shared this item's fetched content with teammates (default false). */
  shared?: boolean;
  /** Byte length of the shared plaintext content when `shared` is true. */
  sharedSize?: number;
  /** Lowercase hex SHA-256 of the shared plaintext content when `shared` is true. */
  sharedHash?: string;
  addedBy: MemberId;
  at: string;
  scope: ContextScope;
};

export type ContextLinkPatch = {
  title?: string;
  docKind?: string;
  via?: ContextVia;
  fetchedAt?: string;
};

export type ContextFile = {
  id: string;
  kind: "file";
  name: string;
  size: number;
  /** Whether the owner has shared this file's content with teammates (default false). */
  shared?: boolean;
  /** Byte length of the shared file content when `shared` is true. */
  sharedSize?: number;
  /** Lowercase hex SHA-256 of the shared file content when `shared` is true. */
  sharedHash?: string;
  addedBy: MemberId;
  at: string;
  scope: { kind: "thread"; cardId: CardId };
};

export type ContextItem = ContextLink | ContextFile;

export function sourceOfUrl(url: string): ContextSource {
  try {
    const host = new URL(url).hostname.toLowerCase();
    if (host === "notion.so" || host.endsWith(".notion.so") || host === "notion.site" || host.endsWith(".notion.site")) return "notion";
    if (
      host === "drive.google.com" ||
      host === "docs.google.com" ||
      host === "sheets.google.com" ||
      host === "slides.google.com" ||
      host === "forms.google.com"
    ) {
      return "google-drive";
    }
    if (host === "figma.com" || host.endsWith(".figma.com")) return "figma";
    if (host === "slack.com" || host.endsWith(".slack.com")) return "slack";
    if (host === "github.com" || host.endsWith(".github.com") || host === "gist.github.com") return "github";
  } catch {}
  return "link";
}

export type HistoryEvent =
  | { type: "created" }
  /** A T3 Code thread was launched for the card or attached to it. */
  | { type: "linked" }
  | { type: "closed"; as: "done" | "dropped" }
  | { type: "reopened" }
  | { type: "goal" }
  | { type: "asked"; to: MemberId | null }
  | { type: "answered"; as: AskOutcome; from: MemberId; to: MemberId | null }
  | { type: "pr"; number: number; state: "open" | "merged" }
  | { type: "context-added"; label: string }
  | { type: "context-removed"; label: string };

/** Written only by the room, oldest first. `by` is the member whose op caused it. */
export type HistoryEntry = { id: number; at: string; by: MemberId; cardId: CardId; event: HistoryEvent };

export const HISTORY_CAP = 500;

export type Board = {
  id: string;
  name: string;
  sharingMode: SharingMode;
  directLookup?: DirectLookup;
  members: Record<MemberId, Member>;
  cards: Record<CardId, Card>;
  wires: Record<string, Wire>;
  asks: Record<string, Ask>;
  contexts: Record<string, ContextItem>;
  history: HistoryEntry[];
};

// Patches merge top-level fields, so a teammate dragging a card (x, y) never clobbers
// the owner's bridge writing facts on the same card.
export type Op =
  | { op: "board.rename"; name: string }
  | { op: "board.sharing"; mode: Exclude<SharingMode, "none">; directLookup?: DirectLookup }
  | { op: "member.put"; member: Member }
  | { op: "card.add"; card: Card }
  | { op: "card.patch"; id: CardId; patch: Record<string, unknown> }
  | { op: "card.del"; id: CardId }
  | { op: "wire.add"; wire: Wire }
  | { op: "wire.del"; id: string }
  | { op: "ask.add"; ask: Ask }
  | { op: "ask.resolve"; id: string; as: AskOutcome }
  | { op: "context.add"; item: ContextItem }
  | { op: "context.patch"; id: string; patch: ContextLinkPatch }
  | { op: "context.share"; id: string; shared: boolean; sharedSize?: number; sharedHash?: string }
  | { op: "context.del"; id: string };

/** Ephemeral signalling messages for Direct mode peer introduction. Never carries content or persists. */
export type PeerSignal =
  | { kind: "offer"; sdp: string }
  | { kind: "answer"; sdp: string }
  | { kind: "candidate"; candidate: string }
  | { kind: "reject"; reason: string };

export type ClientMessage =
  | { t: "hello"; member: Member; protocolVersion?: number }
  | { t: "op"; op: Op }
  | { t: "signal"; to: MemberId; transferId: string; itemId: string; signal: PeerSignal }
  | { t: "touch" };

export type ServerMessage =
  | { t: "snapshot"; board: Board; online: MemberId[]; expiry?: BoardExpiry }
  | { t: "op"; op: Op; by: MemberId }
  | { t: "presence"; online: MemberId[] }
  | { t: "history"; entry: HistoryEntry }
  | { t: "signal"; from: MemberId; transferId: string; itemId: string; signal: PeerSignal }
  | { t: "expiry"; expiry: BoardExpiry }
  | { t: "error"; code: string; message: string; limit?: number; used?: number };

const has = (o: Record<string, unknown>, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);

export function validParent(board: Board, cardId: CardId, parentId: CardId | null): boolean {
  if (parentId === null) return true;
  if (parentId === cardId) return false;
  if (!has(board.cards, parentId) || board.cards[parentId].kind !== "thread") return false;
  const seen = new Set<string>([cardId]);
  let cur: string | null = parentId;
  while (cur !== null) {
    if (seen.has(cur)) return false;
    seen.add(cur);
    const c: Card | undefined = has(board.cards, cur) ? board.cards[cur] : undefined;
    cur = c && c.kind === "thread" ? c.parentId : null;
  }
  return true;
}

/** The one place board state changes. The room service and every client run this same function. */
export function applyOp(board: Board, op: Op): Board {
  switch (op.op) {
    case "board.rename":
      return { ...board, name: op.name };
    case "board.sharing":
      if ((board.sharingMode ?? "none") !== "none") return board;
      if (op.mode !== "direct" && op.mode !== "stored") return board;
      if (op.mode === "direct" && op.directLookup) {
        return { ...board, sharingMode: op.mode, directLookup: op.directLookup };
      }
      return { ...board, sharingMode: op.mode };
    case "member.put":
      return { ...board, members: { ...board.members, [op.member.id]: op.member } };
    case "card.add":
      if (has(board.cards, op.card.id)) return board;
      if (op.card.kind === "thread" && !validParent(board, op.card.id, op.card.parentId)) return board;
      return { ...board, cards: { ...board.cards, [op.card.id]: op.card } };
    case "card.patch": {
      if (!has(board.cards, op.id)) return board;
      const card = board.cards[op.id];
      if (card.kind === "thread" && has(op.patch, "parentId") && !validParent(board, op.id, op.patch.parentId as CardId | null)) return board;
      return { ...board, cards: { ...board.cards, [op.id]: { ...card, ...op.patch, id: card.id, kind: card.kind } as Card } };
    }
    case "card.del": {
      if (!has(board.cards, op.id)) return board;
      const { [op.id]: _gone, ...cards } = board.cards;
      const wires = Object.fromEntries(Object.entries(board.wires).filter(([, w]) => w.from !== op.id && w.to !== op.id));
      for (const c of Object.values(cards)) if (c.kind === "thread" && c.parentId === op.id) cards[c.id] = { ...c, parentId: null };
      const asks = Object.fromEntries(Object.entries(board.asks).filter(([, a]) => a.cardId !== op.id));
      const contexts = Object.fromEntries(
        Object.entries(board.contexts ?? {}).filter(([, c]) => !(c.scope.kind === "thread" && c.scope.cardId === op.id)),
      );
      return { ...board, cards, wires, asks, contexts };
    }
    case "wire.add": {
      const { id, from, to } = op.wire;
      if (from === to || !has(board.cards, from) || !has(board.cards, to) || has(board.wires, id)) return board;
      if (Object.values(board.wires).some((w) => w.from === from && w.to === to)) return board;
      return { ...board, wires: { ...board.wires, [id]: op.wire } };
    }
    case "wire.del": {
      if (!has(board.wires, op.id)) return board;
      const { [op.id]: _gone, ...wires } = board.wires;
      return { ...board, wires };
    }
    case "ask.add": {
      if (!has(board.cards, op.ask.cardId) || has(board.asks, op.ask.id)) return board;
      const card = board.cards[op.ask.cardId];
      if (card.kind !== "thread" || card.closed !== null) return board;
      return { ...board, asks: { ...board.asks, [op.ask.id]: op.ask } };
    }
    case "ask.resolve": {
      if (!has(board.asks, op.id)) return board;
      const { [op.id]: _gone, ...asks } = board.asks;
      return { ...board, asks };
    }
    case "context.add": {
      const contexts = board.contexts ?? {};
      if (has(contexts, op.item.id)) return board;
      if (op.item.scope.kind === "thread") {
        const card = has(board.cards, op.item.scope.cardId) ? board.cards[op.item.scope.cardId] : undefined;
        if (!card || card.kind !== "thread") return board;
      } else if (op.item.kind === "file") {
        return board;
      }
      return { ...board, contexts: { ...contexts, [op.item.id]: op.item } };
    }
    case "context.patch": {
      const contexts = board.contexts ?? {};
      if (!has(contexts, op.id)) return board;
      const prev = contexts[op.id];
      if (prev.kind !== "link") return board;
      return { ...board, contexts: { ...contexts, [op.id]: { ...prev, ...op.patch } } };
    }
    case "context.share": {
      const contexts = board.contexts ?? {};
      if (!has(contexts, op.id)) return board;
      if ((board.sharingMode ?? "none") === "none") return board;
      const prev = contexts[op.id];
      if (op.shared) {
        if (typeof op.sharedSize !== "number" || typeof op.sharedHash !== "string") return board;
        return {
          ...board,
          contexts: {
            ...contexts,
            [op.id]: { ...prev, shared: true, sharedSize: op.sharedSize, sharedHash: op.sharedHash },
          },
        };
      }
      const next = { ...prev };
      delete next.shared;
      delete next.sharedSize;
      delete next.sharedHash;
      return { ...board, contexts: { ...contexts, [op.id]: next } };
    }
    case "context.del": {
      const contexts = board.contexts ?? {};
      if (!has(contexts, op.id)) return board;
      const { [op.id]: _gone, ...rest } = contexts;
      return { ...board, contexts: rest };
    }
  }
}

/** Appends a room-written entry, keeping only the newest HISTORY_CAP. */
export function addHistory(board: Board, entry: HistoryEntry): Board {
  return { ...board, history: [...board.history, entry].slice(-HISTORY_CAP) };
}
