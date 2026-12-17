// The gatekeeper: plain code that the room runs after it applies a member's op.
// It never reads raw content. It returns the ops the room makes itself (sent with by: "room").
import { scopeOf, type Board, type CardId, type MemberId, type Notice, type Op, type Proposal, type ThreadCard } from "../../src/shared/board";

const has = (o: Record<string, unknown>, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);

/** Lower case, trimmed, single spaces: two change texts match when these are equal. */
export const normalise = (s: string): string => s.trim().toLowerCase().replace(/\s+/g, " ");

const threadCard = (board: Board, id: CardId | null): ThreadCard | null => {
  if (id === null || !has(board.cards, id)) return null;
  const c = board.cards[id];
  return c.kind === "thread" ? c : null;
};

const openThreads = (board: Board): ThreadCard[] =>
  Object.values(board.cards).filter((c): c is ThreadCard => c.kind === "thread" && c.closed === null);

/** A sources list covers a page ("mapId/itemId") when it holds the page or its map. */
const coversPage = (sources: string[], mapId: string, itemId: string): boolean => sources.includes(mapId) || sources.includes(`${mapId}/${itemId}`);

const splitPage = (pageId: string): [string, string] => {
  const i = pageId.indexOf("/");
  return i < 0 ? [pageId, ""] : [pageId.slice(0, i), pageId.slice(i + 1)];
};

/** Why a new proposal bounces (scope, clash, duplicate, in that order), or null when it is clean. */
export function proposalCheck(board: Board, p: Op & { op: "proposal.add" }): string | null {
  const { proposal } = p;
  const from = threadCard(board, proposal.from);
  if (!from) return "no source card";
  const scope = scopeOf(from);
  const { kind, id } = proposal.target;
  let inScope = false;
  if (kind === "region") inScope = scope.regions.includes(id);
  else if (kind === "page") inScope = coversPage(scope.sources, ...splitPage(id));
  else {
    inScope =
      scope.endpoints.includes(id) ||
      scope.regions.some((r) => has(board.regions, r) && board.regions[r].endpoints.includes(id));
  }
  if (!inScope) return `out of scope: ${kind} ${id} is not in the scope of this card`;
  const change = normalise(proposal.change);
  const sameTarget = (t: { kind: string; id: string } | null) => t !== null && t.kind === kind && t.id === id;
  const clash = Object.values(board.decisions).find((d) => d.outcome === "rejected" && sameTarget(d.target) && normalise(d.text) === change);
  if (clash) return `clash: the same change was rejected in decision ${clash.id}`;
  const dup = Object.values(board.proposals).find((o) => o.state === "open" && sameTarget(o.target) && normalise(o.change) === change);
  if (dup) return `duplicate: proposal ${dup.id} is already open`;
  return null;
}

type Ctx = { at: string; newId: () => string };

function notice(ctx: Ctx, to: CardId, kind: Notice["kind"], text: string, from: Partial<Notice["from"]>): Op {
  return {
    op: "notice.add",
    notice: {
      id: ctx.newId(),
      to,
      kind,
      text: [...text].slice(0, 2000).join(""),
      from: { source: "room", itemId: null, decisionId: null, cardId: null, prs: [], ...from },
      state: "new",
      by: "room",
      at: ctx.at,
    },
  };
}

/** The root of a card's parent chain. */
function rootOf(board: Board, card: ThreadCard): ThreadCard {
  let cur = card;
  const seen = new Set<string>();
  while (cur.parentId !== null && !seen.has(cur.id)) {
    seen.add(cur.id);
    const parent = threadCard(board, cur.parentId);
    if (!parent) break;
    cur = parent;
  }
  return cur;
}

/** Cards that an approved contract change must reach. */
function affectedByContract(board: Board, p: Proposal): ThreadCard[] {
  const names = new Set([...p.added, ...p.removed]);
  if (p.target.kind === "contract") names.add(p.target.id);
  const page = p.target.kind === "page" || p.by === "room" ? splitPage(p.target.id) : null;
  return openThreads(board).filter((c) => {
    const s = scopeOf(c);
    if (s.endpoints.some((e) => names.has(e))) return true;
    if (s.regions.some((r) => has(board.regions, r) && board.regions[r].endpoints.some((e) => names.has(e)))) return true;
    return page !== null && coversPage(s.sources, page[0], page[1]);
  });
}

function onResolve(prev: Board, next: Board, op: Op & { op: "proposal.resolve" }, by: MemberId, ctx: Ctx): Op[] {
  const before = prev.proposals[op.id];
  const p = next.proposals[op.id];
  if (!before || !p || before.state === p.state) return [];
  const decisionId = ctx.newId();
  const out: Op[] = [
    {
      op: "decision.add",
      decision: {
        id: decisionId,
        proposalId: p.id,
        ledgerId: null,
        by,
        text: p.change,
        why: op.why,
        outcome: op.outcome,
        target: { kind: p.target.kind, id: p.target.id },
        possiblyReversedBy: null,
        at: ctx.at,
      },
    },
  ];
  if (op.outcome !== "approved") return out;
  const from = { source: "proposal", itemId: p.id, decisionId, cardId: p.from };
  if (p.target.kind === "contract" || p.added.length > 0 || p.removed.length > 0) {
    for (const c of affectedByContract(next, p)) out.push(notice(ctx, c.id, "must-review", p.change, from));
  } else if (threadCard(next, p.from)) {
    out.push(notice(ctx, p.from!, "heads-up", p.change, from));
  }
  return out;
}

function onMapItems(prev: Board, next: Board, op: Op & { op: "map.items" }, ctx: Ctx): Op[] {
  const before = prev.maps[op.mapId];
  const map = next.maps[op.mapId];
  if (!before || !map) return [];
  const out: Op[] = [];
  const threads = openThreads(next);
  const roots = Object.values(next.cards).filter((c): c is ThreadCard => c.kind === "thread" && c.parentId === null);
  const coversItem = (c: ThreadCard, itemId: string) => {
    const s = scopeOf(c);
    return (
      coversPage(s.sources, map.id, itemId) ||
      s.regions.some((r) => has(next.regions, r) && next.regions[r].mapId === map.id && next.regions[r].frameId === itemId)
    );
  };
  let added = 0;
  let removed = 0;
  for (const item of op.upsert) {
    const old = has(before.items, item.id) ? before.items[item.id] : undefined;
    if (!old) {
      added++;
      continue;
    }
    if (old.editedAt === item.editedAt && old.hash === item.hash) continue;
    const was = new Set(old.contracts);
    const now = new Set(item.contracts);
    const plus = [...now].filter((n) => !was.has(n)).sort();
    const minus = [...was].filter((n) => !now.has(n)).sort();
    const page = `${map.id}/${item.id}`;
    if (plus.length > 0 || minus.length > 0) {
      const covering = Object.values(next.cards).find((c): c is ThreadCard => c.kind === "thread" && coversItem(c, item.id));
      const to = covering ? rootOf(next, covering) : roots[0];
      if (!to) continue;
      out.push({
        op: "proposal.add",
        proposal: {
          id: ctx.newId(),
          from: null,
          to: to.id,
          by: "room",
          change: [...`Contract change in "${item.title}"`].slice(0, 2000).join(""),
          reason: "The source page was edited and its contract names changed.",
          target: { kind: "contract", id: page },
          added: plus,
          removed: minus,
          state: "open",
          check: null,
          replies: [],
          at: ctx.at,
        },
      });
    } else {
      const to = new Set<CardId>(threads.filter((c) => coversPage(scopeOf(c).sources, map.id, item.id)).map((c) => c.id));
      for (const r of Object.values(next.regions)) {
        if (r.mapId === map.id && r.frameId === item.id && r.cardId !== null && threadCard(next, r.cardId)) to.add(r.cardId);
      }
      for (const id of to) out.push(notice(ctx, id, "heads-up", `"${item.title}" changed in ${map.title}`, { source: map.id, itemId: item.id }));
    }
  }
  for (const id of op.remove) if (has(before.items, id) && !has(map.items, id)) removed++;
  if (added > 0 || removed > 0) {
    const text = `${map.title}: ${added} item(s) added, ${removed} removed`;
    for (const c of threads) if (scopeOf(c).sources.includes(map.id)) out.push(notice(ctx, c.id, "heads-up", text, { source: map.id }));
  }
  return out;
}

function onLedgerConfirm(prev: Board, next: Board, op: Op & { op: "ledger.confirm" }, by: MemberId, ctx: Ctx): Op[] {
  const before = prev.ledger[op.id];
  const item = next.ledger[op.id];
  if (!op.accept || !before || !item || before.state === "confirmed" || item.state !== "confirmed" || !item.answer) return [];
  return [
    {
      op: "decision.add",
      decision: {
        id: ctx.newId(),
        proposalId: null,
        ledgerId: item.id,
        by,
        text: item.ask.quote,
        why: item.answer.why,
        outcome: "confirmed",
        target: { kind: "ledger", id: item.id },
        possiblyReversedBy: null,
        at: ctx.at,
      },
    },
  ];
}

function onLedgerPut(next: Board, op: Op & { op: "ledger.put" }, ctx: Ctx): Op[] {
  const out: Op[] = [];
  for (const item of op.items) {
    if (!item.flags.includes("reversed") || item.decisionId === null || !has(next.decisions, item.decisionId)) continue;
    const d = next.decisions[item.decisionId];
    if (d.possiblyReversedBy === item.id) continue;
    out.push({ op: "decision.add", decision: { ...d, possiblyReversedBy: item.id } });
    const to = new Set<CardId>();
    for (const n of Object.values(next.notices)) if (n.state === "pulled" && n.from.decisionId === d.id && threadCard(next, n.to)) to.add(n.to);
    for (const id of to) {
      out.push(notice(ctx, id, "reversed", `A later answer may reverse: ${d.text}`, { source: "ledger", itemId: item.id, decisionId: d.id }));
    }
  }
  return out;
}

/** The ops the room makes after a member's op moved the board from prev to next. */
export function effectsOf(prev: Board, next: Board, op: Op, by: MemberId, ctx: Ctx): Op[] {
  switch (op.op) {
    case "proposal.add": {
      const p = next.proposals[op.proposal.id];
      if (!p || p.state !== "bounced" || !threadCard(next, p.from)) return [];
      return [notice(ctx, p.from!, "bounce", p.check ?? "bounced", { source: "proposal", itemId: p.id, cardId: p.from })];
    }
    case "proposal.resolve":
      return onResolve(prev, next, op, by, ctx);
    case "map.items":
      return onMapItems(prev, next, op, ctx);
    case "ledger.confirm":
      return onLedgerConfirm(prev, next, op, by, ctx);
    case "ledger.put":
      return onLedgerPut(next, op, ctx);
    default:
      return [];
  }
}
