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
  /** Changed file paths. Absent on old data: read as []. */
  files?: string[];
};

/** What the owner's bridge last read from their local T3 Code. Only the owner's app writes this. */
export type ThreadFacts = {
  run: "idle" | "running" | "waiting";
  pendingRequests: number;
  pullRequests: PullRequest[];
  latest: { text: string; at: string } | null;
  seenAt: string;
  /** Files this branch changed against its base, read from local git. Work with no pull request still shows here. */
  files?: string[];
};

type Placed = { id: CardId; x: number; y: number; updatedAt: string };

export type ThreadCard = Placed & {
  kind: "thread";
  ownerId: MemberId;
  parentId: CardId | null;
  title: string;
  goal: string;
  /** Null until the owner launches or attaches a T3 Code thread. specVersion: the shared spec version the thread has (absent: not tracked). */
  t3: { environmentId: string; threadId: string; specVersion?: number } | null;
  facts: ThreadFacts | null;
  closed: { as: "done" | "dropped"; reason: string | null; summary?: string | null; by: MemberId; at: string } | null;
  /** Who builds it. Absent on old data: read as null. */
  assigneeId?: MemberId | null;
  /** Meaningful on a root card. Absent on old data: read as null. */
  spec?: { text: string; version: number; by: MemberId; at: string } | null;
  /** Absent on old data: read as empty lists. sources hold a map id or "mapId/itemId". */
  scope?: CardScope;
};

export type CardScope = { regions: string[]; sources: string[]; endpoints: string[] };

export type Ingested = { by: MemberId; model: string; at: string };

export type MapItem = {
  id: string;
  parentId: string | null;
  title: string;
  url: string;
  kind: "page" | "frame" | "attachment";
  summary: string;
  editedAt: string;
  contracts: string[];
  contentId: string | null;
  hash: string | null;
  duplicateOf: string | null;
  ingested: Ingested;
  /** Frames: bounds [x, y, w, h] (fractions 0..1 of the frame) of the nodes that changed in this edit. Absent or null: not known. */
  changed?: [number, number, number, number][] | null;
  /** Frames on a Stored board: content id and sha-256 of the frame's node data (layers, spacing, colours), so any member can read it. */
  nodeContentId?: string | null;
  nodeHash?: string | null;
};

export type ContextMap = {
  id: string;
  by: MemberId;
  source: "notion" | "gdoc" | "figma" | "file";
  title: string;
  url: string;
  refreshedAt: string | null;
  version: string | null;
  canonicalOf: string | null;
  items: Record<string, MapItem>;
};

export type Region = {
  id: string;
  mapId: string;
  frameId: string;
  x: number;
  y: number;
  w: number;
  h: number;
  label: string;
  cardId: CardId | null;
  endpoints: string[];
  by: MemberId;
};

export type Notice = {
  id: string;
  to: CardId;
  kind: "heads-up" | "must-review" | "report" | "bounce" | "reversed";
  text: string;
  from: { source: string; itemId: string | null; decisionId: string | null; cardId: CardId | null; prs: string[] };
  state: "new" | "pulled" | "skipped";
  by: MemberId | "room";
  at: string;
};

export type ProposalTarget = { kind: "region" | "page" | "contract"; id: string };

export type Proposal = {
  id: string;
  from: CardId | null;
  to: CardId;
  by: MemberId | "room";
  change: string;
  reason: string;
  target: ProposalTarget;
  added: string[];
  removed: string[];
  state: "bounced" | "open" | "approved" | "rejected";
  check: string | null;
  replies: { by: MemberId; text: string; at: string }[];
  at: string;
};

export type Decision = {
  id: string;
  proposalId: string | null;
  ledgerId: string | null;
  by: MemberId;
  text: string;
  why: string;
  outcome: "approved" | "rejected" | "logged" | "confirmed";
  target: { kind: string; id: string } | null;
  possiblyReversedBy: string | null;
  at: string;
};

export type Proof = {
  quote: string;
  author: string;
  at: string;
  url: string;
  source: "figma" | "notion" | "email" | "file" | "manual" | "linear";
  attachment: { url: string; text: string; summary: string } | null;
  frameId: string | null;
  crop: string | null;
};

export type LedgerFlag = "orphaned" | "conflict" | "mismatch" | "ambiguous" | "no-owner" | "duplicate" | "reversed" | "partial";

export type LedgerItem = {
  id: string;
  ask: Proof;
  state: "open" | "answered" | "superseded" | "confirmed";
  flags: LedgerFlag[];
  candidates: string[];
  ownerId: MemberId | null;
  /** The member who owned it and left the board; the lead holds it until it gets a new owner. */
  ownerLeft: MemberId | null;
  raisedBy: string;
  /** `left`: the part of the ask that is still open when the answer covers only part of it, else "". */
  answer: (Proof & { why: string; sure: boolean; left: string }) | null;
  regionId: string | null;
  scope: CardId[];
  closedInSource: boolean;
  decisionId: string | null;
  ingested: Ingested;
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

export const PROTOCOL_VERSION = 3;

export type ContextSource = "notion" | "google-drive" | "figma" | "slack" | "github" | "linear" | "link";

export type ContextVia = "mcp" | "link" | "browser" | "web";

export type ContextScope = { kind: "board" } | { kind: "thread"; cardId: CardId };

export type ContextLink = {
  id: string;
  kind: "link";
  url: string;
  title: string;
  source: ContextSource;
  /** Source-specific normalized kind, e.g. "page", "doc", "design", "channel", "issue", "pr", "link". */
  docKind?: string;
  /** How this item was resolved ("mcp" via a connector, "browser" from the user's Chrome, "web" by a plain GET, "link" for URL-only). */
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
    if (host === "linear.app") return "linear";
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
/** When a notice.add goes over this, the oldest pulled or skipped notices are dropped first. */
export const NOTICE_CAP = 2000;

export type Board = {
  id: string;
  name: string;
  sharingMode: SharingMode;
  directLookup?: DirectLookup;
  /** Set by the room only. */
  ownerId: MemberId | null;
  /** The T3 Code project of this board. */
  project: { id: string; title: string } | null;
  members: Record<MemberId, Member>;
  cards: Record<CardId, Card>;
  wires: Record<string, Wire>;
  asks: Record<string, Ask>;
  contexts: Record<string, ContextItem>;
  history: HistoryEntry[];
  maps: Record<string, ContextMap>;
  regions: Record<string, Region>;
  notices: Record<string, Notice>;
  proposals: Record<string, Proposal>;
  decisions: Record<string, Decision>;
  ledger: Record<string, LedgerItem>;
  /** Members who left the board. Their records stay so their names still show. */
  left?: MemberId[];
};

// Patches merge top-level fields, so a teammate dragging a card (x, y) never clobbers
// the owner's bridge writing facts on the same card.
export type Op =
  | { op: "board.rename"; name: string }
  | { op: "board.sharing"; mode: Exclude<SharingMode, "none">; directLookup?: DirectLookup }
  | { op: "member.put"; member: Member }
  /** A member leaves the board; their open ledger items go to the lead (the board owner). */
  | { op: "member.leave"; id: MemberId }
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
  | { op: "context.del"; id: string }
  | { op: "board.project"; project: { id: string; title: string } | null }
  | { op: "board.owner"; to: MemberId }
  /** Board owner only: forgets the install a member id is bound to, so its next hello binds a new member secret. Board state does not change. */
  | { op: "member.reset"; id: MemberId }
  /** items only on first add; on an existing map the stored items stay. */
  | { op: "map.put"; map: Omit<ContextMap, "items"> & { items?: Record<string, MapItem> } }
  | { op: "map.items"; mapId: string; upsert: MapItem[]; remove: string[]; refreshedAt?: string | null; version?: string | null }
  | { op: "map.del"; id: string }
  | { op: "region.put"; region: Region }
  | { op: "region.del"; id: string }
  | { op: "notice.add"; notice: Notice }
  | { op: "notice.state"; id: string; state: "pulled" | "skipped" }
  /** A client omits state, check, added, removed and replies; the room fills state and check before it applies the op. */
  | { op: "proposal.add"; proposal: Omit<Proposal, "state" | "check" | "added" | "removed" | "replies"> & Partial<Pick<Proposal, "state" | "check" | "added" | "removed" | "replies">> }
  /** A client sends {id, text}; the room adds by and at before it applies the op. */
  | { op: "proposal.reply"; id: string; text: string; by?: MemberId; at?: string }
  | { op: "proposal.resolve"; id: string; outcome: "approved" | "rejected"; why: string }
  /** Adds a decision. From the room only, an existing id is replaced (to set possiblyReversedBy). */
  | { op: "decision.add"; decision: Decision }
  | { op: "ledger.put"; items: LedgerItem[]; remove: string[] }
  | { op: "ledger.confirm"; id: string; accept: boolean }
  | { op: "ledger.owner"; id: string; ownerId: MemberId | null };

/** Ephemeral signalling messages for Direct mode peer introduction. Never carries content or persists. */
export type PeerSignal =
  | { kind: "offer"; sdp: string }
  | { kind: "answer"; sdp: string }
  | { kind: "candidate"; candidate: string }
  | { kind: "reject"; reason: string };

export type ClientMessage =
  /** secret: this install's member secret (43 base64url chars). With sign-in off the room binds the member id to its hash on first hello. */
  | { t: "hello"; member: Member; protocolVersion?: number; secret?: string }
  | { t: "op"; op: Op }
  | { t: "signal"; to: MemberId; transferId: string; itemId: string; signal: PeerSignal }
  | { t: "touch" };

export type ServerMessage =
  | { t: "snapshot"; board: Board; online: MemberId[]; expiry?: BoardExpiry }
  /** by is "room" for ops the room makes itself. */
  | { t: "op"; op: Op; by: MemberId | "room" }
  /** Sent to the sender only, when the room refuses an op. */
  | { t: "refused"; op: string; id: string | null; reason: string }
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
    case "member.put": {
      const next = { ...board, members: { ...board.members, [op.member.id]: op.member } };
      if (board.left?.includes(op.member.id)) next.left = board.left.filter((id) => id !== op.member.id);
      return next;
    }
    case "member.leave": {
      if (!has(board.members, op.id) || op.id === board.ownerId || board.left?.includes(op.id)) return board;
      const ledger = { ...board.ledger };
      for (const [id, item] of Object.entries(ledger)) {
        const open = item.state === "open" || (item.state === "answered" && item.answer !== null && !item.answer.sure);
        if (item.ownerId === op.id && open) ledger[id] = { ...item, ownerId: board.ownerId, ownerLeft: op.id };
      }
      return { ...board, left: [...(board.left ?? []), op.id], ledger };
    }
    case "card.add":
      if (has(board.cards, op.card.id)) return board;
      if (op.card.kind === "thread" && !validParent(board, op.card.id, op.card.parentId)) return board;
      return { ...board, cards: { ...board.cards, [op.card.id]: op.card } };
    case "card.patch": {
      if (!has(board.cards, op.id)) return board;
      const card = board.cards[op.id];
      if (card.kind === "thread" && has(op.patch, "parentId") && !validParent(board, op.id, op.patch.parentId as CardId | null)) return board;
      if (card.kind === "thread" && (op.patch.closed as { as?: string } | null | undefined)?.as === "done" && mustReviewWaits(board, op.id)) return board;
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
    case "board.project":
      return { ...board, project: op.project };
    case "board.owner":
      if (!has(board.members, op.to) || board.ownerId === op.to) return board;
      return { ...board, ownerId: op.to };
    case "member.reset":
      return board;
    case "map.put": {
      const prev = has(board.maps, op.map.id) ? board.maps[op.map.id] : undefined;
      const map: ContextMap = { ...op.map, items: prev ? prev.items : (op.map.items ?? {}) };
      return { ...board, maps: { ...board.maps, [map.id]: map } };
    }
    case "map.items": {
      if (!has(board.maps, op.mapId)) return board;
      const prev = board.maps[op.mapId];
      const items = { ...prev.items };
      for (const id of op.remove) delete items[id];
      for (const item of op.upsert) items[item.id] = item;
      const map: ContextMap = {
        ...prev,
        items,
        refreshedAt: op.refreshedAt !== undefined ? op.refreshedAt : prev.refreshedAt,
        version: op.version !== undefined ? op.version : prev.version,
      };
      return { ...board, maps: { ...board.maps, [op.mapId]: map } };
    }
    case "map.del": {
      if (!has(board.maps, op.id)) return board;
      const { [op.id]: _gone, ...maps } = board.maps;
      return { ...board, maps };
    }
    case "region.put":
      return { ...board, regions: { ...board.regions, [op.region.id]: op.region } };
    case "region.del": {
      if (!has(board.regions, op.id)) return board;
      const { [op.id]: _gone, ...regions } = board.regions;
      return { ...board, regions };
    }
    case "notice.add": {
      if (has(board.notices, op.notice.id)) return board;
      const notices = { ...board.notices, [op.notice.id]: op.notice };
      const over = Object.keys(notices).length - NOTICE_CAP;
      if (over > 0) {
        const old = Object.values(notices)
          .filter((n) => n.state !== "new")
          .sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
          .slice(0, over);
        for (const n of old) delete notices[n.id];
      }
      return { ...board, notices };
    }
    case "notice.state": {
      if (!has(board.notices, op.id)) return board;
      const prev = board.notices[op.id];
      if (prev.state === op.state || (op.state === "skipped" && prev.kind === "must-review")) return board;
      return { ...board, notices: { ...board.notices, [op.id]: { ...prev, state: op.state } } };
    }
    case "proposal.add": {
      if (has(board.proposals, op.proposal.id)) return board;
      const p = op.proposal;
      const proposal: Proposal = {
        ...p,
        added: p.added ?? [],
        removed: p.removed ?? [],
        state: p.state ?? "open",
        check: p.check ?? null,
        replies: p.replies ?? [],
      };
      return { ...board, proposals: { ...board.proposals, [p.id]: proposal } };
    }
    case "proposal.reply": {
      if (!has(board.proposals, op.id) || op.by === undefined || op.at === undefined) return board;
      const prev = board.proposals[op.id];
      const replies = [...prev.replies, { by: op.by, text: op.text, at: op.at }];
      return { ...board, proposals: { ...board.proposals, [op.id]: { ...prev, replies } } };
    }
    case "proposal.resolve": {
      if (!has(board.proposals, op.id)) return board;
      const prev = board.proposals[op.id];
      if (prev.state !== "open") return board;
      return { ...board, proposals: { ...board.proposals, [op.id]: { ...prev, state: op.outcome } } };
    }
    case "decision.add":
      return { ...board, decisions: { ...board.decisions, [op.decision.id]: op.decision } };
    case "ledger.put": {
      const ledger = { ...board.ledger };
      for (const id of op.remove) delete ledger[id];
      for (const item of op.items) ledger[item.id] = item;
      return { ...board, ledger };
    }
    case "ledger.confirm": {
      if (!has(board.ledger, op.id)) return board;
      const prev = board.ledger[op.id];
      if (prev.answer === null) return board;
      const next: LedgerItem = op.accept ? { ...prev, state: "confirmed" } : { ...prev, answer: null, state: "open" };
      return { ...board, ledger: { ...board.ledger, [op.id]: next } };
    }
    case "ledger.owner": {
      if (!has(board.ledger, op.id)) return board;
      return { ...board, ledger: { ...board.ledger, [op.id]: { ...board.ledger[op.id], ownerId: op.ownerId, ownerLeft: null } } };
    }
  }
}

/** A card's scope, with the default for old data. */
export const scopeOf = (card: ThreadCard): CardScope => card.scope ?? { regions: [], sources: [], endpoints: [] };

/** A must-review notice nobody pulled yet: the card may not be marked done, and the notice may not be skipped. */
export function mustReviewWaits(board: Board, cardId: CardId): boolean {
  return Object.values(board.notices).some((n) => n.to === cardId && n.kind === "must-review" && n.state === "new");
}

/** Done and total over the direct children of a card that are not dropped. */
export function rollupOf(board: Board, cardId: CardId): { done: number; total: number } {
  let done = 0;
  let total = 0;
  for (const c of Object.values(board.cards)) {
    if (c.kind !== "thread" || c.parentId !== cardId || c.closed?.as === "dropped") continue;
    total++;
    if (c.closed?.as === "done") done++;
  }
  return { done, total };
}

/** Pairs of open thread cards that changed the same file, in the branch itself or in an open pull request. Cards in id order, files sorted. */
export function collisionsOf(board: Board): { a: CardId; b: CardId; files: string[] }[] {
  const open: { id: CardId; files: Set<string> }[] = [];
  for (const c of Object.values(board.cards)) {
    if (c.kind !== "thread" || c.closed !== null) continue;
    const files = new Set<string>(c.facts?.files ?? []);
    for (const pr of c.facts?.pullRequests ?? []) if (pr.state === "open") for (const f of pr.files ?? []) files.add(f);
    if (files.size > 0) open.push({ id: c.id, files });
  }
  open.sort((x, y) => (x.id < y.id ? -1 : x.id > y.id ? 1 : 0));
  const out: { a: CardId; b: CardId; files: string[] }[] = [];
  for (let i = 0; i < open.length; i++) {
    for (let j = i + 1; j < open.length; j++) {
      const files = [...open[i].files].filter((f) => open[j].files.has(f)).sort();
      if (files.length > 0) out.push({ a: open[i].id, b: open[j].id, files });
    }
  }
  return out;
}

/** Ledger items still open for a card: state open, or answered but not sure. */
export function openItemsFor(board: Board, cardId: CardId): LedgerItem[] {
  const card = has(board.cards, cardId) ? board.cards[cardId] : undefined;
  const regions = card && card.kind === "thread" ? scopeOf(card).regions : [];
  return Object.values(board.ledger).filter(
    (l) =>
      (l.state === "open" || (l.state === "answered" && l.answer !== null && !l.answer.sure)) &&
      (l.scope.includes(cardId) || (l.regionId !== null && regions.includes(l.regionId))),
  );
}

/** Appends a room-written entry, keeping only the newest HISTORY_CAP. */
export function addHistory(board: Board, entry: HistoryEntry): Board {
  return { ...board, history: [...board.history, entry].slice(-HISTORY_CAP) };
}
