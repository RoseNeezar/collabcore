import { DurableObject } from "cloudflare:workers";
import {
  PROTOCOL_VERSION,
  addHistory,
  applyOp,
  mustReviewWaits,
  sourceOfUrl,
  validParent,
  type Board,
  type BoardExpiry,
  type Card,
  type CardId,
  type ClientMessage,
  type ContextItem,
  type DirectLookup,
  type HistoryEntry,
  type HistoryEvent,
  type LedgerItem,
  type MapItem,
  type Member,
  type MemberId,
  NOTICE_CAP,
  type Op,
  type PeerSignal,
  type ServerMessage,
  type SharingMode,
  type ThreadCard,
} from "../../src/shared/board";
import type { AccountLedger } from "./account";
import { authRequired, verifySessionToken, type AuthEnv, type VerifiedAccount } from "./auth";
import { idleCleanupEnabled, limitsEnabled, resolvePlanLimits, storedModeEnabled } from "./limits";
import { hashSecret, hashesMatch } from "./secret";
import { effectsOf, proposalCheck } from "./gatekeeper";
import { CONTENT_ID, ledgerItemError, mapItemError } from "./ingest-schema";

export const ENCRYPTION_OVERHEAD_BYTES = 41;
export const SERVICE_VERSION = "2";

const MAX_MESSAGE_BYTES = 256 * 1024;
const MAX_JSON_DEPTH = 32;
const MAX_BOARD_NAME = 200;
const MAX_MEMBER_NAME = 60;
const MAX_COLOR = 32;
const MAX_TITLE = 200;
const MAX_GOAL = 2000;
const MAX_NOTE = 500;
const MAX_REASON = 500;
const MAX_TEXT = 2000;
const MAX_URL = 2048;
const MAX_CARDS = 500;
const MAX_MEMBERS = 100;
const MAX_WIRES = 1000;
const MAX_ASKS = 200;
const MAX_PRS = 50;
const MAX_THREAD_CONTEXT = 20;
const MAX_BOARD_CONTEXT = 50;
const MAX_FILE_BYTES = 25 * 1024 * 1024;
const MAX_SHARED_TEXT_BYTES = 64 * 1024;
const MAX_ROOM_STORAGE_BYTES = 100 * 1024 * 1024;
const MAX_ROOM_STORAGE_OBJECTS = 1000;
const ORPHAN_UPLOAD_TTL_MS = 10 * 60 * 1000;
const MAX_CONNECTIONS_PER_ROOM = 64;
/** Relay sockets (two per transfer) of teammates whose networks block the direct path. */
const MAX_RELAY_SOCKETS_PER_ROOM = 64;
const MAX_RELAY_MESSAGE_BYTES = 128 * 1024;
/** What one side may send in a transfer: a file of MAX_FILE_BYTES, packet overhead and repeats. */
const MAX_RELAY_BYTES = 64 * 1024 * 1024;
const RELAY_PATH = /\/relay\/([A-Za-z0-9_-]{16,64})$/;
const MAX_CONNECTIONS_PER_MEMBER = 5;
const WS_RATE_WINDOW_MS = 5_000;
const WS_RATE_MAX_MSGS = 120;
const MAX_DOC_KIND = 32;
const MAX_HISTORY_PER_OP = 10;
const MAX_SDP_CHARS = 8192;
const MAX_CANDIDATE_CHARS = 512;
const MAX_SIGNAL_REASON = 200;
const MAX_PR_FILES = 300;
const MAX_PATH = 300;
const MAX_SCOPE_LIST = 100;
const MAX_ENDPOINT = 160;
const MAX_SOURCE = 401;
const MAX_MAPS = 40;
const MAX_MAP_ITEMS = 400;
const MAX_ITEMS_PER_OP = 60;
const MAX_REGIONS = 400;
const MAX_PROPOSALS = 500;
const MAX_DECISIONS = 1000;
const MAX_LEDGER = 2000;
const MAX_LEDGER_PER_OP = 40;
const SHA256_HEX = /^[0-9a-f]{64}$/;
const TRANSFER_ID = /^[A-Za-z0-9_-]{1,64}$/;
const SECRET_TOKEN = /^[A-Za-z0-9_-]{43}$/;
const HELLO_MSG_KEYS = new Set(["t", "member", "protocolVersion", "secret"]);
const BOARD_SHARING_KEYS = new Set(["op", "mode", "directLookup"]);
const CONTEXT_SHARE_KEYS = new Set(["op", "id", "shared", "sharedSize", "sharedHash"]);
const SIGNAL_MSG_KEYS = new Set(["t", "to", "transferId", "itemId", "signal"]);
const SIGNAL_SDP_KEYS = new Set(["kind", "sdp"]);
const SIGNAL_CANDIDATE_KEYS = new Set(["kind", "candidate"]);
const SIGNAL_REJECT_KEYS = new Set(["kind", "reason"]);

const PR_KEYS = new Set(["number", "url", "title", "state", "review", "files"]);
const LATEST_KEYS = new Set(["text", "at"]);
const FACTS_KEYS = new Set(["run", "pendingRequests", "pullRequests", "latest", "seenAt", "files"]);
const T3_KEYS = new Set(["environmentId", "threadId", "specVersion"]);
const CLOSED_KEYS = new Set(["as", "reason", "summary", "by", "at"]);
const THREAD_KEYS = new Set(["id", "kind", "x", "y", "updatedAt", "ownerId", "parentId", "title", "goal", "t3", "facts", "closed", "assigneeId", "spec", "scope"]);
const SPEC_KEYS = new Set(["text", "version", "by", "at"]);
const SCOPE_KEYS = new Set(["regions", "sources", "endpoints"]);
/** card.patch keys only the creator or the board owner may send. */
const PLAN_KEYS = new Set(["title", "goal", "parentId", "assigneeId", "spec", "scope"]);
/** card.patch keys only the driver (creator or assignee) may send. */
const DRIVE_KEYS = new Set(["t3", "facts", "closed"]);
const PROJECT_KEYS = new Set(["id", "title"]);
const MAP_KEYS = new Set(["id", "by", "source", "title", "url", "refreshedAt", "version", "canonicalOf", "items"]);
const REGION_KEYS = new Set(["id", "mapId", "frameId", "x", "y", "w", "h", "label", "cardId", "endpoints", "by"]);
const NOTICE_KEYS = new Set(["id", "to", "kind", "text", "from", "state", "by", "at"]);
const NOTICE_FROM_KEYS = new Set(["source", "itemId", "decisionId", "cardId", "prs"]);
const PROPOSAL_KEYS = new Set(["id", "from", "to", "by", "change", "reason", "target", "added", "removed", "state", "check", "replies", "at"]);
const TARGET_KEYS = new Set(["kind", "id"]);
const DECISION_KEYS = new Set(["id", "proposalId", "ledgerId", "by", "text", "why", "outcome", "target", "possiblyReversedBy", "at"]);
const CONTEXT_KEYS = new Set(["id", "kind", "x", "y", "updatedAt", "by", "source", "title", "url", "snapshot"]);
const NOTE_KEYS = new Set(["id", "kind", "x", "y", "updatedAt", "by", "text"]);
const SNAPSHOT_KEYS = new Set(["text", "at"]);
const DRAG_KEYS = new Set(["x", "y", "updatedAt"]);
const CONTEXT_LINK_KEYS = new Set(["id", "kind", "url", "title", "source", "docKind", "via", "fetchedAt", "addedBy", "at", "scope"]);
const CONTEXT_PATCH_KEYS = new Set(["title", "docKind", "via", "fetchedAt"]);
const CONTEXT_FILE_KEYS = new Set(["id", "kind", "name", "size", "addedBy", "at", "scope"]);
const SCOPE_BOARD_KEYS = new Set(["kind"]);
const SCOPE_THREAD_KEYS = new Set(["kind", "cardId"]);

type Attachment = { memberId: MemberId | null; verified?: VerifiedAccount };
type Kind = "member" | "card" | "wire" | "ask" | "context" | "history" | "map" | "mapitem" | "region" | "notice" | "proposal" | "decision" | "ledger";
type Env = AuthEnv & {
  CONTENT_BUCKET?: R2Bucket;
  ACCOUNTS?: DurableObjectNamespace<AccountLedger>;
  MIN_PROTOCOL_VERSION?: string;
};
type RateBucket = { count: number; resetAt: number };

/** Structured safe log: records roomId, event, and reason; never logs content, secrets, or keys. */
export function logEvent(level: "warn" | "error", event: string, fields: Record<string, string | number | undefined>): void {
  const clean: Record<string, string | number> = { level, event };
  for (const [k, v] of Object.entries(fields)) {
    if (v !== undefined) clean[k] = v;
  }
  if (level === "error") console.error(JSON.stringify(clean));
  else console.warn(JSON.stringify(clean));
}

function isValidHostPort(v: unknown): v is string {
  if (typeof v !== "string" || v.length < 3 || v.length > 255) return false;
  if (/[\s\x00-\x1f\x7f/?#\\@]/.test(v) || v.includes("://")) return false;
  let host: string;
  let portStr: string;
  if (v.startsWith("[")) {
    const end = v.indexOf("]:");
    if (end <= 1) return false;
    host = v.slice(1, end);
    portStr = v.slice(end + 2);
    if (!/^[0-9A-Fa-f:.]+$/.test(host) || !host.includes(":")) return false;
  } else {
    const colon = v.lastIndexOf(":");
    if (colon <= 0 || v.indexOf(":") !== colon) return false;
    host = v.slice(0, colon);
    portStr = v.slice(colon + 1);
    if (host.length > 253 || host.startsWith(".") || host.endsWith(".") || host.includes("..")) return false;
    if (!/^[A-Za-z0-9.-]+$/.test(host)) return false;
    if (host.split(".").some((label) => !label || label.length > 63 || label.startsWith("-") || label.endsWith("-"))) return false;
  }
  if (!/^[1-9][0-9]{0,4}$/.test(portStr)) return false;
  const port = Number(portStr);
  return Number.isInteger(port) && port >= 1 && port <= 65535;
}

export function parseDirectLookup(v: unknown): DirectLookup | null {
  if (!isObject(v)) return null;
  if (v.kind === "default") return Object.keys(v).length === 1 ? { kind: "default" } : null;
  if (v.kind === "none") return Object.keys(v).length === 1 ? { kind: "none" } : null;
  if (v.kind === "custom") {
    if (Object.keys(v).length !== 2 || !isValidHostPort(v.server)) return null;
    return { kind: "custom", server: v.server };
  }
  return null;
}

function bearerSecretFromHeaders(headers: Headers): string | null {
  const auth = headers.get("Authorization") ?? "";
  if (!auth.startsWith("Bearer ")) return null;
  const token = auth.slice("Bearer ".length);
  return SECRET_TOKEN.test(token) ? token : null;
}

// Storage layout (SQLite-backed Durable Object):
//   meta(key, value)               id, name, secretHash (SHA-256 hex; the secret itself is never stored),
//                                  memberSecret:<memberId> (SHA-256 hex of that install's member secret; sign-in off)
//   entities(kind, id, json)       one row per member, card, wire, open ask and history entry
// One row per entity keeps every value far below the per-row cap, and an op rewrites only the rows it changed.
// Rooms created before asks and history simply have no rows of those kinds.

const has = (o: Record<string, unknown>, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);
const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isId = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 200 && v !== "__proto__";
const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const isNonNegInt = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= Number.MAX_SAFE_INTEGER;
const onlyKeys = (o: Record<string, unknown>, allowed: Set<string>): boolean => Object.keys(o).every((k) => allowed.has(k));

function charLen(s: string): number {
  let n = 0;
  for (const _ of s) n++;
  return n;
}

const isStr = (v: unknown, max: number): v is string => typeof v === "string" && charLen(v) <= max;

function isDepthOk(v: unknown, max = MAX_JSON_DEPTH): boolean {
  if (max < 0) return false;
  if (Array.isArray(v)) return v.every((x) => isDepthOk(x, max - 1));
  if (isObject(v)) return Object.values(v).every((x) => isDepthOk(x, max - 1));
  return true;
}

function isHttpsUrl(v: unknown): v is string {
  if (typeof v !== "string" || v.length === 0 || v.length > MAX_URL || /[\s\x00-\x1f\x7f]/.test(v)) return false;
  try {
    return new URL(v).protocol === "https:";
  } catch {
    return false;
  }
}

function isPullRequest(v: unknown): boolean {
  return (
    isObject(v) &&
    onlyKeys(v, PR_KEYS) &&
    isNonNegInt(v.number) &&
    isHttpsUrl(v.url) &&
    (v.title === null || v.title === undefined || isStr(v.title, MAX_TITLE)) &&
    (v.state === "open" || v.state === "merged" || v.state === "closed") &&
    (v.review === null || v.review === undefined || v.review === "approved" || v.review === "changes-requested" || v.review === "review-required") &&
    (v.files === undefined || isStrList(v.files, MAX_PR_FILES, MAX_PATH))
  );
}

/** A list of non-empty strings, at most maxLen entries of at most maxEach chars. */
function isStrList(v: unknown, maxLen: number, maxEach: number): v is string[] {
  return Array.isArray(v) && v.length <= maxLen && v.every((s) => typeof s === "string" && s.length > 0 && isStr(s, maxEach));
}

function isSpec(v: unknown): boolean {
  return isObject(v) && onlyKeys(v, SPEC_KEYS) && isStr(v.text, MAX_TEXT) && isNonNegInt(v.version) && isId(v.by) && isStr(v.at, 40);
}

function isScope(v: unknown): boolean {
  return (
    isObject(v) &&
    onlyKeys(v, SCOPE_KEYS) &&
    isStrList(v.regions, MAX_SCOPE_LIST, 200) &&
    isStrList(v.sources, MAX_SCOPE_LIST, MAX_SOURCE) &&
    isStrList(v.endpoints, MAX_SCOPE_LIST, MAX_ENDPOINT)
  );
}

function isThreadFacts(v: unknown): boolean {
  return (
    isObject(v) &&
    onlyKeys(v, FACTS_KEYS) &&
    (v.run === "idle" || v.run === "running" || v.run === "waiting") &&
    isNonNegInt(v.pendingRequests) &&
    Array.isArray(v.pullRequests) &&
    v.pullRequests.length <= MAX_PRS &&
    v.pullRequests.every(isPullRequest) &&
    (v.latest === null || (isObject(v.latest) && onlyKeys(v.latest, LATEST_KEYS) && isStr(v.latest.text, MAX_TEXT) && isStr(v.latest.at, 40))) &&
    isStr(v.seenAt, 40) &&
    (v.files === undefined || isStrList(v.files, MAX_PR_FILES, MAX_PATH))
  );
}

function isT3Ref(v: unknown): boolean {
  return (
    isObject(v) &&
    onlyKeys(v, T3_KEYS) &&
    isId(v.environmentId) &&
    isId(v.threadId) &&
    (v.specVersion === undefined || (Number.isSafeInteger(v.specVersion) && (v.specVersion as number) >= 0))
  );
}

function isClosed(v: unknown): boolean {
  return (
    isObject(v) &&
    onlyKeys(v, CLOSED_KEYS) &&
    (v.as === "done" || v.as === "dropped") &&
    (v.reason === null || isStr(v.reason, MAX_REASON)) &&
    (v.summary === undefined || v.summary === null || isStr(v.summary, MAX_TEXT)) &&
    isId(v.by) &&
    isStr(v.at, 40)
  );
}

function isSnapshot(v: unknown): boolean {
  return isObject(v) && onlyKeys(v, SNAPSHOT_KEYS) && isStr(v.text, MAX_TEXT) && isStr(v.at, 40);
}

function isValidCard(c: unknown): c is Card {
  if (!isObject(c) || !isId(c.id) || !isNum(c.x) || !isNum(c.y) || !isStr(c.updatedAt, 40)) return false;
  if (c.kind === "thread") {
    return (
      onlyKeys(c, THREAD_KEYS) &&
      isId(c.ownerId) &&
      (c.parentId === null || isId(c.parentId)) &&
      isStr(c.title, MAX_TITLE) &&
      isStr(c.goal, MAX_GOAL) &&
      (c.t3 === null || isT3Ref(c.t3)) &&
      (c.facts === null || isThreadFacts(c.facts)) &&
      (c.closed === null || isClosed(c.closed)) &&
      (c.assigneeId === undefined || c.assigneeId === null || isId(c.assigneeId)) &&
      (c.spec === undefined || c.spec === null || isSpec(c.spec)) &&
      (c.scope === undefined || isScope(c.scope))
    );
  }
  if (c.kind === "context") {
    return (
      onlyKeys(c, CONTEXT_KEYS) &&
      isId(c.by) &&
      (c.source === "link" || c.source === "file" || c.source === "text") &&
      isStr(c.title, MAX_TITLE) &&
      (c.url === null || isHttpsUrl(c.url)) &&
      (c.snapshot === null || isSnapshot(c.snapshot))
    );
  }
  if (c.kind === "note") {
    return onlyKeys(c, NOTE_KEYS) && isId(c.by) && isStr(c.text, MAX_TEXT);
  }
  return false;
}

/** Who may send which card.patch keys. Returns null when allowed, else the reason. */
function patchRefusal(board: Board, card: Card, patch: Record<string, unknown>, by: MemberId): string | null {
  const keys = Object.keys(patch);
  if (keys.length === 0) return "empty patch";
  const creator = ownerOf(card) === by;
  if (!creator && keys.every((k) => DRAG_KEYS.has(k)) && !has(patch, "x") && !has(patch, "y")) return "only x and y may be moved by others";
  for (const k of keys) {
    if (DRAG_KEYS.has(k) || creator) continue;
    if (card.kind !== "thread") return `only the creator may change ${k}`;
    if (PLAN_KEYS.has(k) && by !== board.ownerId) return `only the creator or the board owner may change ${k}`;
    if (DRIVE_KEYS.has(k) && (card.assigneeId ?? null) !== by) return `only the creator or the assignee may change ${k}`;
  }
  if (!isValidPatch(card, patch)) return "invalid patch";
  if (card.kind === "thread" && has(patch, "assigneeId") && patch.assigneeId !== null && !has(board.members, patch.assigneeId as string)) {
    return "assignee is not a member";
  }
  if (card.kind === "thread" && has(patch, "parentId") && !validParent(board, card.id, patch.parentId as CardId | null)) return "invalid parent";
  if (card.kind === "thread" && isObject(patch.closed) && patch.closed.as === "done" && mustReviewWaits(board, card.id)) {
    return "a must-review notice waits: pull it into the thread before marking done";
  }
  return null;
}

function isValidPatch(card: Card, patch: Record<string, unknown>): boolean {
  for (const [k, v] of Object.entries(patch)) {
    if (k === "x" || k === "y") {
      if (!isNum(v)) return false;
    } else if (k === "updatedAt") {
      if (!isStr(v, 40)) return false;
    } else if (card.kind === "thread") {
      if (k === "parentId") {
        if (v !== null && !isId(v)) return false;
      } else if (k === "title") {
        if (!isStr(v, MAX_TITLE)) return false;
      } else if (k === "goal") {
        if (!isStr(v, MAX_GOAL)) return false;
      } else if (k === "t3") {
        if (v !== null && !isT3Ref(v)) return false;
      } else if (k === "facts") {
        if (v !== null && !isThreadFacts(v)) return false;
      } else if (k === "closed") {
        if (v !== null && !isClosed(v)) return false;
      } else if (k === "assigneeId") {
        if (v !== null && !isId(v)) return false;
      } else if (k === "spec") {
        if (v !== null && !isSpec(v)) return false;
      } else if (k === "scope") {
        if (!isScope(v)) return false;
      } else {
        return false;
      }
    } else if (card.kind === "context") {
      if (k === "source") {
        if (v !== "link" && v !== "file" && v !== "text") return false;
      } else if (k === "title") {
        if (!isStr(v, MAX_TITLE)) return false;
      } else if (k === "url") {
        if (v !== null && !isHttpsUrl(v)) return false;
      } else if (k === "snapshot") {
        if (v !== null && !isSnapshot(v)) return false;
      } else {
        return false;
      }
    } else if (card.kind === "note") {
      if (k === "text") {
        if (!isStr(v, MAX_TEXT)) return false;
      } else {
        return false;
      }
    } else {
      return false;
    }
  }
  return true;
}

function ownerOf(card: Card): MemberId {
  return card.kind === "thread" ? card.ownerId : card.by;
}

function parseMember(v: unknown): Member | null {
  if (!isObject(v) || !isId(v.id) || !isStr(v.name, MAX_MEMBER_NAME) || !v.name.trim() || !isStr(v.color, MAX_COLOR) || !v.color.trim()) return null;
  return { id: v.id, name: v.name, color: v.color };
}

function isValidContextScope(v: unknown, allowBoard: boolean): boolean {
  if (!isObject(v)) return false;
  if (v.kind === "board") return allowBoard && onlyKeys(v, SCOPE_BOARD_KEYS);
  if (v.kind === "thread") return onlyKeys(v, SCOPE_THREAD_KEYS) && isId(v.cardId);
  return false;
}

function isValidDocKind(v: unknown): boolean {
  return typeof v === "string" && v.length >= 1 && v.length <= MAX_DOC_KIND && /^[a-z][a-z0-9-]*$/.test(v);
}

function isValidContextVia(v: unknown): boolean {
  return v === "mcp" || v === "link" || v === "browser" || v === "web";
}

function isValidContextPatch(v: unknown): boolean {
  if (!isObject(v) || !onlyKeys(v, CONTEXT_PATCH_KEYS)) return false;
  const keys = Object.keys(v);
  if (keys.length === 0) return false;
  if (has(v, "title") && (!isStr(v.title, MAX_TITLE) || v.title.trim().length === 0)) return false;
  if (has(v, "docKind") && !isValidDocKind(v.docKind)) return false;
  if (has(v, "via") && !isValidContextVia(v.via)) return false;
  if (has(v, "fetchedAt") && (!isStr(v.fetchedAt, 40) || v.fetchedAt.trim().length === 0)) return false;
  return true;
}

function isValidContextItem(v: unknown): v is ContextItem {
  if (!isObject(v) || !isId(v.id) || !isId(v.addedBy) || !isStr(v.at, 40)) return false;
  if (v.kind === "link") {
    return (
      onlyKeys(v, CONTEXT_LINK_KEYS) &&
      isHttpsUrl(v.url) &&
      isStr(v.title, MAX_TITLE) &&
      v.title.trim().length > 0 &&
      v.source === sourceOfUrl(v.url) &&
      (!has(v, "docKind") || isValidDocKind(v.docKind)) &&
      (!has(v, "via") || isValidContextVia(v.via)) &&
      (!has(v, "fetchedAt") || (isStr(v.fetchedAt, 40) && v.fetchedAt.trim().length > 0)) &&
      isValidContextScope(v.scope, true)
    );
  }
  if (v.kind === "file") {
    return (
      onlyKeys(v, CONTEXT_FILE_KEYS) &&
      isStr(v.name, MAX_TITLE) &&
      v.name.trim().length > 0 &&
      isNonNegInt(v.size) &&
      v.size <= MAX_FILE_BYTES &&
      isValidContextScope(v.scope, false)
    );
  }
  return false;
}

function parseOp(v: unknown): Op | null {
  if (!isObject(v)) return null;
  switch (v.op) {
    case "board.rename":
      return isStr(v.name, MAX_BOARD_NAME) ? (v as Op) : null;
    case "board.sharing": {
      if (!onlyKeys(v, BOARD_SHARING_KEYS)) return null;
      if (v.mode !== "direct" && v.mode !== "stored") return null;
      if (has(v, "directLookup")) {
        if (v.mode !== "direct") return null;
        const lookup = parseDirectLookup(v.directLookup);
        if (!lookup) return null;
        return { op: "board.sharing", mode: "direct", directLookup: lookup };
      }
      return { op: "board.sharing", mode: v.mode };
    }
    case "member.put": {
      const member = parseMember(v.member);
      return member ? { op: "member.put", member } : null;
    }
    case "member.leave":
      return isId(v.id) ? { op: "member.leave", id: v.id } : null;
    case "card.add": {
      const c = v.card;
      const ok = isObject(c) && isId(c.id) && (c.kind === "thread" || c.kind === "context" || c.kind === "note") && isNum(c.x) && isNum(c.y);
      return ok ? (v as Op) : null;
    }
    case "card.patch":
      return isId(v.id) && isObject(v.patch) ? (v as Op) : null;
    case "card.del":
    case "wire.del":
      return isId(v.id) ? (v as Op) : null;
    case "wire.add": {
      const w = v.wire;
      return isObject(w) && isId(w.id) && isId(w.from) && isId(w.to) ? (v as Op) : null;
    }
    case "ask.add": {
      const a = v.ask;
      const ok =
        isObject(a) &&
        isId(a.id) &&
        isId(a.cardId) &&
        isId(a.from) &&
        (a.to === null || isId(a.to)) &&
        isStr(a.note, MAX_NOTE) &&
        isStr(a.at, 40);
      return ok ? (v as Op) : null;
    }
    case "ask.resolve":
      return isId(v.id) && (v.as === "accepted" || v.as === "dismissed" || v.as === "withdrawn") ? (v as Op) : null;
    case "context.add": {
      const it = v.item;
      return isObject(it) && isId(it.id) && (it.kind === "link" || it.kind === "file") ? (v as Op) : null;
    }
    case "context.patch":
      return isId(v.id) && isObject(v.patch) ? (v as Op) : null;
    case "context.share": {
      if (!onlyKeys(v, CONTEXT_SHARE_KEYS) || !isId(v.id) || typeof v.shared !== "boolean") return null;
      if (v.shared) {
        if (
          typeof v.sharedSize !== "number" ||
          !Number.isSafeInteger(v.sharedSize) ||
          v.sharedSize < 1 ||
          typeof v.sharedHash !== "string" ||
          !SHA256_HEX.test(v.sharedHash)
        ) {
          return null;
        }
        return { op: "context.share", id: v.id, shared: true, sharedSize: v.sharedSize, sharedHash: v.sharedHash };
      }
      if (has(v, "sharedSize") || has(v, "sharedHash")) return null;
      return { op: "context.share", id: v.id, shared: false };
    }
    case "context.del":
    case "map.del":
    case "region.del":
      return isId(v.id) ? (v as Op) : null;
    case "board.project":
      return v.project === null || isObject(v.project) ? (v as Op) : null;
    case "board.owner":
      return isId(v.to) ? (v as Op) : null;
    case "member.reset":
      return isId(v.id) ? (v as Op) : null;
    case "map.put":
      return isObject(v.map) && isId(v.map.id) ? (v as Op) : null;
    case "map.items":
      return isId(v.mapId) && Array.isArray(v.upsert) && Array.isArray(v.remove) ? (v as Op) : null;
    case "region.put":
      return isObject(v.region) && isId(v.region.id) ? (v as Op) : null;
    case "notice.add":
      return isObject(v.notice) && isId(v.notice.id) ? (v as Op) : null;
    case "notice.state":
      return isId(v.id) && (v.state === "pulled" || v.state === "skipped") ? (v as Op) : null;
    case "proposal.add":
      return isObject(v.proposal) && isId(v.proposal.id) ? (v as Op) : null;
    case "proposal.reply":
      return isId(v.id) && typeof v.text === "string" ? { op: "proposal.reply", id: v.id, text: v.text } : null;
    case "proposal.resolve":
      return isId(v.id) && (v.outcome === "approved" || v.outcome === "rejected") && typeof v.why === "string" ? (v as Op) : null;
    case "decision.add":
      return isObject(v.decision) && isId(v.decision.id) ? (v as Op) : null;
    case "ledger.put":
      return Array.isArray(v.items) && Array.isArray(v.remove) ? (v as Op) : null;
    case "ledger.confirm":
      return isId(v.id) && typeof v.accept === "boolean" ? (v as Op) : null;
    case "ledger.owner":
      return isId(v.id) && (v.ownerId === null || isId(v.ownerId)) ? (v as Op) : null;
    default:
      return null;
  }
}

const no = (ok: boolean, why: string): string | null => (ok ? null : why);

function threadOf(board: Board, id: unknown): ThreadCard | null {
  if (!isId(id) || !has(board.cards, id)) return null;
  const c = board.cards[id];
  return c.kind === "thread" ? c : null;
}

/** Creator or assignee. */
const isDriver = (card: ThreadCard, by: MemberId): boolean => card.ownerId === by || (card.assigneeId ?? null) === by;

function rootOfCard(board: Board, card: ThreadCard): ThreadCard {
  let cur = card;
  const seen = new Set<string>();
  while (cur.parentId !== null && !seen.has(cur.id)) {
    seen.add(cur.id);
    const parent = threadOf(board, cur.parentId);
    if (!parent) break;
    cur = parent;
  }
  return cur;
}

/** Board owner, or the creator of the root card (of the region's card, or of any root card when it has none). */
function mayEditRegion(board: Board, cardId: CardId | null, by: MemberId): boolean {
  if (by === board.ownerId) return true;
  const card = threadOf(board, cardId);
  if (card) return rootOfCard(board, card).ownerId === by;
  return Object.values(board.cards).some((c) => c.kind === "thread" && c.parentId === null && c.ownerId === by);
}

/** Empty, or an https URL. */
const isUrlOrEmpty = (v: unknown): boolean => v === "" || isHttpsUrl(v);
const isOptStr = (v: unknown, max: number): boolean => v === null || isStr(v, max);
const isOptId = (v: unknown): boolean => v === null || isId(v);
const isFraction = (v: unknown): boolean => isNum(v) && v >= 0 && v <= 1;

function mapError(m: Record<string, unknown>, by: MemberId): string | null {
  if (!onlyKeys(m, MAP_KEYS)) return "map has an unknown key";
  if (!isId(m.by)) return "bad map.by";
  if (m.source !== "notion" && m.source !== "gdoc" && m.source !== "figma" && m.source !== "file") return "bad map.source";
  if (!isStr(m.title, MAX_TITLE)) return "bad map.title";
  if (!isUrlOrEmpty(m.url)) return "bad map.url";
  if (!isOptStr(m.refreshedAt, 40)) return "bad map.refreshedAt";
  if (!isOptStr(m.version, 200)) return "bad map.version";
  if (!isOptId(m.canonicalOf)) return "bad map.canonicalOf";
  if (m.items !== undefined) {
    if (!isObject(m.items)) return "bad map.items";
    const entries = Object.entries(m.items);
    if (entries.length > MAX_MAP_ITEMS) return `a map holds at most ${MAX_MAP_ITEMS} items`;
    for (const [id, item] of entries) {
      const bad = mapItemError(item, by);
      if (bad) return `map item ${id}: bad ${bad}`;
      if ((item as MapItem).id !== id) return `map item ${id}: bad id`;
    }
  }
  return null;
}

function regionError(r: Record<string, unknown>, board: Board, by: MemberId): string | null {
  if (!onlyKeys(r, REGION_KEYS)) return "region has an unknown key";
  if (!isId(r.mapId) || !has(board.maps, r.mapId)) return "bad region.mapId";
  const map = board.maps[r.mapId];
  if (!isId(r.frameId) || !has(map.items, r.frameId) || map.items[r.frameId].kind !== "frame") return "bad region.frameId";
  if (!isFraction(r.x) || !isFraction(r.y) || !isFraction(r.w) || !isFraction(r.h)) return "bad region.x, y, w or h";
  if (!isStr(r.label, MAX_TITLE)) return "bad region.label";
  if (r.cardId !== null && !threadOf(board, r.cardId)) return "bad region.cardId";
  if (!isStrList(r.endpoints, MAX_SCOPE_LIST, MAX_ENDPOINT)) return "bad region.endpoints";
  if (r.by !== by) return "region.by must be the sender";
  return null;
}

function noticeError(n: Record<string, unknown>, by: MemberId): string | null {
  if (!onlyKeys(n, NOTICE_KEYS)) return "notice has an unknown key";
  if (n.kind !== "report") return "members may only add report notices";
  if (!isId(n.to)) return "bad notice.to";
  if (!isStr(n.text, MAX_TEXT)) return "bad notice.text";
  const f = n.from;
  if (!isObject(f) || !onlyKeys(f, NOTICE_FROM_KEYS)) return "bad notice.from";
  if (!isStr(f.source, MAX_TITLE) || !isOptId(f.itemId) || !isOptId(f.decisionId) || !isId(f.cardId)) return "bad notice.from";
  if (!Array.isArray(f.prs) || f.prs.length > MAX_PRS || !f.prs.every((u) => isStr(u, MAX_URL))) return "bad notice.from.prs";
  if (n.state !== "new") return "bad notice.state";
  if (n.by !== by) return "notice.by must be the sender";
  if (!isStr(n.at, 40)) return "bad notice.at";
  return null;
}

function proposalError(p: Record<string, unknown>, by: MemberId): string | null {
  if (!onlyKeys(p, PROPOSAL_KEYS)) return "proposal has an unknown key";
  if (!isId(p.from) || !isId(p.to)) return "bad proposal.from or proposal.to";
  if (p.by !== by) return "proposal.by must be the sender";
  if (!isStr(p.change, MAX_TEXT) || p.change.trim().length === 0) return "bad proposal.change";
  if (!isStr(p.reason, MAX_TEXT)) return "bad proposal.reason";
  const t = p.target;
  if (!isObject(t) || !onlyKeys(t, TARGET_KEYS) || (t.kind !== "region" && t.kind !== "page" && t.kind !== "contract") || !isId(t.id)) {
    return "bad proposal.target";
  }
  if (p.added !== undefined && !isStrList(p.added, MAX_SCOPE_LIST, MAX_ENDPOINT)) return "bad proposal.added";
  if (p.removed !== undefined && !isStrList(p.removed, MAX_SCOPE_LIST, MAX_ENDPOINT)) return "bad proposal.removed";
  if (!isStr(p.at, 40)) return "bad proposal.at";
  return null;
}

function decisionError(d: Record<string, unknown>, by: MemberId): string | null {
  if (!onlyKeys(d, DECISION_KEYS)) return "decision has an unknown key";
  if (d.outcome !== "logged") return "members may only add logged decisions";
  if (d.by !== by) return "decision.by must be the sender";
  if (!isStr(d.text, MAX_TEXT) || d.text.trim().length === 0) return "bad decision.text";
  if (!isStr(d.why, MAX_TEXT)) return "bad decision.why";
  if (!isOptId(d.proposalId) || !isOptId(d.ledgerId)) return "bad decision.proposalId or decision.ledgerId";
  const t = d.target;
  if (t !== null && (!isObject(t) || !onlyKeys(t, TARGET_KEYS) || !isStr(t.kind, 40) || !isId(t.id))) return "bad decision.target";
  if (d.possiblyReversedBy !== null) return "bad decision.possiblyReversedBy";
  if (!isStr(d.at, 40)) return "bad decision.at";
  return null;
}

/** Semantic, structural, cap and ownership checks. Returns null when the op may apply, else the reason sent back to the sender. */
function refusal(board: Board, op: Op, by: MemberId): string | null {
  switch (op.op) {
    case "board.rename":
      return no(op.name.trim().length > 0 && charLen(op.name) <= MAX_BOARD_NAME, "invalid name");
    case "board.sharing":
      return no(has(board.members, by) && (board.sharingMode ?? "none") === "none" && (op.mode === "direct" || op.mode === "stored"), "sharing mode is already set");
    case "member.put":
      return no(op.member.id === by, "you may only update yourself");
    case "member.leave":
      if (op.id !== by) return "you may only leave yourself";
      if (!has(board.members, by) || board.left?.includes(by)) return "not a member";
      return no(by !== board.ownerId, "the board owner cannot leave the board");
    case "card.add": {
      if (has(board.cards, op.card.id)) return "card exists";
      if (Object.keys(board.cards).length >= MAX_CARDS) return `a board holds at most ${MAX_CARDS} cards`;
      if (!isValidCard(op.card)) return "invalid card";
      if (ownerOf(op.card) !== by) return "the card's creator must be the sender";
      if (op.card.kind !== "thread") return null;
      const assignee = op.card.assigneeId ?? null;
      if (assignee !== null && !has(board.members, assignee)) return "assignee is not a member";
      return no(validParent(board, op.card.id, op.card.parentId), "invalid parent");
    }
    case "card.patch": {
      if (!has(board.cards, op.id)) return "no such card";
      return patchRefusal(board, board.cards[op.id], op.patch, by);
    }
    case "card.del":
      if (!has(board.cards, op.id)) return "no such card";
      return no(ownerOf(board.cards[op.id]) === by || by === board.ownerId, "only the creator or the board owner may delete this card");
    case "wire.add": {
      const { id, from, to } = op.wire;
      if (Object.keys(board.wires).length >= MAX_WIRES || from === to) return "invalid wire";
      if (!has(board.cards, from) || !has(board.cards, to) || has(board.wires, id)) return "invalid wire";
      return no(!Object.values(board.wires).some((w) => w.from === from && w.to === to), "wire exists");
    }
    case "wire.del":
      return no(has(board.wires, op.id), "no such wire");
    case "ask.add": {
      if (Object.keys(board.asks).length >= MAX_ASKS) return `a board holds at most ${MAX_ASKS} asks`;
      if (op.ask.from !== by || op.ask.to === by) return "invalid ask";
      if (op.ask.to !== null && !has(board.members, op.ask.to)) return "invalid ask";
      if (!has(board.cards, op.ask.cardId) || has(board.asks, op.ask.id)) return "invalid ask";
      const card = board.cards[op.ask.cardId];
      return no(card.kind === "thread" && card.closed === null, "card is not an open thread");
    }
    case "ask.resolve": {
      if (!has(board.asks, op.id)) return "no such ask";
      const ask = board.asks[op.id];
      if (op.as === "withdrawn") return no(ask.from === by, "only the asker may withdraw");
      return no(ask.to === null ? ask.from !== by : ask.to === by, "this ask is not for you");
    }
    case "context.add": {
      const item = op.item;
      if (!has(board.members, by) || has(board.contexts, item.id)) return "invalid context item";
      if (!isValidContextItem(item) || item.addedBy !== by) return "invalid context item";
      const existing = Object.values(board.contexts);
      if (item.scope.kind === "thread") {
        const cardId = item.scope.cardId;
        if (!has(board.cards, cardId)) return "no such card";
        const card = board.cards[cardId];
        if (card.kind !== "thread" || card.ownerId !== by) return "only the card's creator may add context";
        const inScope = existing.filter((c) => c.scope.kind === "thread" && c.scope.cardId === cardId);
        if (inScope.length >= MAX_THREAD_CONTEXT) return `a card holds at most ${MAX_THREAD_CONTEXT} context items`;
        if (item.kind === "link" && inScope.some((c) => c.kind === "link" && c.url === item.url)) return "link exists";
      } else {
        const inScope = existing.filter((c) => c.scope.kind === "board");
        if (inScope.length >= MAX_BOARD_CONTEXT) return `a board holds at most ${MAX_BOARD_CONTEXT} context items`;
        if (item.kind === "link" && inScope.some((c) => c.kind === "link" && c.url === item.url)) return "link exists";
      }
      return null;
    }
    case "context.patch": {
      if (!has(board.contexts, op.id)) return "no such context item";
      const prev = board.contexts[op.id];
      return no(prev.kind === "link" && prev.addedBy === by && isValidContextPatch(op.patch), "invalid context patch");
    }
    case "context.share": {
      if (!has(board.members, by) || (board.sharingMode ?? "none") === "none") return "sharing is off";
      if (!has(board.contexts, op.id)) return "no such context item";
      const prev = board.contexts[op.id];
      if (prev.addedBy !== by) return "only the adder may share";
      if (prev.kind === "link" && (prev.via === undefined || prev.via === "link")) return "link was not fetched";
      if (op.shared) {
        const cap = prev.kind === "file" ? MAX_FILE_BYTES : MAX_SHARED_TEXT_BYTES;
        return no(
          typeof op.sharedSize === "number" &&
            Number.isSafeInteger(op.sharedSize) &&
            op.sharedSize >= 1 &&
            op.sharedSize <= cap &&
            typeof op.sharedHash === "string" &&
            SHA256_HEX.test(op.sharedHash),
          "invalid share",
        );
      }
      return no(op.sharedSize === undefined && op.sharedHash === undefined, "invalid share");
    }
    case "context.del":
      return no(has(board.contexts, op.id) && board.contexts[op.id].addedBy === by, "only the adder may remove this item");
    case "board.project": {
      if (by !== board.ownerId) return "only the board owner may set the project";
      const p = op.project;
      return no(p === null || (isObject(p) && onlyKeys(p, PROJECT_KEYS) && isId(p.id) && isStr(p.title, MAX_TITLE)), "invalid project");
    }
    case "board.owner":
      if (by !== board.ownerId) return "only the board owner may hand over the board";
      return no(has(board.members, op.to), "new owner is not a member");
    case "member.reset":
      if (by !== board.ownerId) return "only the board owner may reset a member's identity";
      return no(has(board.members, op.id), "not a member");
    case "map.put": {
      const m = op.map as unknown as Record<string, unknown>;
      const bad = mapError(m, by);
      if (bad) return bad;
      const prev = has(board.maps, op.map.id) ? board.maps[op.map.id] : undefined;
      const canonical = op.map.canonicalOf;
      if (canonical !== null && (canonical === op.map.id || !has(board.maps, canonical))) return "bad map.canonicalOf";
      if (!prev) {
        if (Object.keys(board.maps).length >= MAX_MAPS) return `a board holds at most ${MAX_MAPS} maps`;
        if (op.map.by !== by) return "map.by must be the sender";
        return no(canonical === null || by === board.ownerId, "only the board owner may set canonicalOf");
      }
      if (has(m, "items")) return "items may only be sent when the map is first added";
      if (op.map.by !== prev.by) return "map.by may not change";
      if (canonical !== prev.canonicalOf && by !== board.ownerId) return "only the board owner may set canonicalOf";
      if (by === prev.by) return null;
      if (by !== board.ownerId) return "only the map adder may change this map";
      const same = (["source", "title", "url", "refreshedAt", "version"] as const).every((k) => op.map[k] === prev[k]);
      return no(same, "the board owner may only change canonicalOf");
    }
    case "map.items": {
      if (!has(board.maps, op.mapId)) return "no such map";
      const map = board.maps[op.mapId];
      if (map.by !== by) return "only the map adder may change its items";
      if (op.upsert.length > MAX_ITEMS_PER_OP) return `at most ${MAX_ITEMS_PER_OP} items per op`;
      if (!op.remove.every(isId)) return "bad remove";
      if (op.refreshedAt !== undefined && !isOptStr(op.refreshedAt, 40)) return "bad refreshedAt";
      if (op.version !== undefined && !isOptStr(op.version, 200)) return "bad version";
      for (let i = 0; i < op.upsert.length; i++) {
        const bad = mapItemError(op.upsert[i], by);
        if (bad) return `upsert[${i}]: bad ${bad}`;
      }
      const ids = new Set(Object.keys(map.items));
      for (const id of op.remove) ids.delete(id);
      for (const item of op.upsert) ids.add(item.id);
      return no(ids.size <= MAX_MAP_ITEMS, `a map holds at most ${MAX_MAP_ITEMS} items`);
    }
    case "map.del":
      if (!has(board.maps, op.id)) return "no such map";
      return no(board.maps[op.id].by === by || by === board.ownerId, "only the map adder or the board owner may remove this map");
    case "region.put": {
      const bad = regionError(op.region as unknown as Record<string, unknown>, board, by);
      if (bad) return bad;
      const prev = has(board.regions, op.region.id) ? board.regions[op.region.id] : undefined;
      if (!prev && Object.keys(board.regions).length >= MAX_REGIONS) return `a board holds at most ${MAX_REGIONS} regions`;
      const ok = mayEditRegion(board, op.region.cardId, by) && (!prev || mayEditRegion(board, prev.cardId, by));
      return no(ok, "only the board owner or the creator of the root card may change regions");
    }
    case "region.del":
      if (!has(board.regions, op.id)) return "no such region";
      return no(mayEditRegion(board, board.regions[op.id].cardId, by), "only the board owner or the creator of the root card may change regions");
    case "notice.add": {
      if (has(board.notices, op.notice.id)) return "notice exists";
      const bad = noticeError(op.notice as unknown as Record<string, unknown>, by);
      if (bad) return bad;
      const from = threadOf(board, op.notice.from.cardId);
      if (!from || !isDriver(from, by)) return "only the driver of the source card may report";
      if (from.parentId === null || op.notice.to !== from.parentId) return "a report goes to the parent card";
      return no(roomHasNoticeRoom(board), "too many new notices");
    }
    case "notice.state": {
      if (!has(board.notices, op.id)) return "no such notice";
      if (op.state === "skipped" && board.notices[op.id].kind === "must-review") return "a must-review notice is pulled into the thread, not skipped";
      const card = threadOf(board, board.notices[op.id].to);
      return no(card !== null && isDriver(card, by), "only the driver or creator of the card may change this notice");
    }
    case "proposal.add": {
      if (has(board.proposals, op.proposal.id)) return "proposal exists";
      if (Object.keys(board.proposals).length >= MAX_PROPOSALS) return `a board holds at most ${MAX_PROPOSALS} proposals`;
      const bad = proposalError(op.proposal as unknown as Record<string, unknown>, by);
      if (bad) return bad;
      const from = threadOf(board, op.proposal.from);
      if (!from || !isDriver(from, by)) return "only the driver or creator of the source card may propose";
      let cur = from.parentId;
      const seen = new Set<string>();
      while (cur !== null && cur !== op.proposal.to && !seen.has(cur)) {
        seen.add(cur);
        cur = threadOf(board, cur)?.parentId ?? null;
      }
      return no(cur !== null && cur === op.proposal.to, "a proposal goes to an ancestor card");
    }
    case "proposal.reply": {
      if (!has(board.proposals, op.id)) return "no such proposal";
      if (!has(board.members, by)) return "not a member";
      if (board.proposals[op.id].replies.length >= MAX_ASKS) return `a proposal holds at most ${MAX_ASKS} replies`;
      return no(isStr(op.text, MAX_TEXT) && op.text.trim().length > 0, "bad text");
    }
    case "proposal.resolve": {
      if (!has(board.proposals, op.id)) return "no such proposal";
      const p = board.proposals[op.id];
      if (p.state !== "open") return "proposal is not open";
      if (!isStr(op.why, MAX_TEXT)) return "bad why";
      const to = threadOf(board, p.to);
      return no(by === board.ownerId || (to !== null && to.ownerId === by), "only the creator of the target card or the board owner may resolve");
    }
    case "decision.add":
      if (has(board.decisions, op.decision.id)) return "decision exists";
      if (Object.keys(board.decisions).length >= MAX_DECISIONS) return `a board holds at most ${MAX_DECISIONS} decisions`;
      return decisionError(op.decision as unknown as Record<string, unknown>, by);
    case "ledger.put": {
      if (op.items.length > MAX_LEDGER_PER_OP) return `at most ${MAX_LEDGER_PER_OP} items per op`;
      if (op.remove.length > MAX_LEDGER_PER_OP || !op.remove.every(isId)) return "bad remove";
      for (let i = 0; i < op.items.length; i++) {
        const bad = ledgerItemError(op.items[i], by);
        if (bad) return `items[${i}]: bad ${bad}`;
        const item = op.items[i] as LedgerItem;
        const prev = has(board.ledger, item.id) ? board.ledger[item.id] : undefined;
        if (item.state === "confirmed" && prev?.state !== "confirmed") return `items[${i}]: only ledger.confirm may confirm`;
        if (prev && item.ownerId !== prev.ownerId) return `items[${i}]: only ledger.owner may change ownerId`;
        if ((prev?.ownerLeft ?? null) !== item.ownerLeft) return `items[${i}]: only member.leave may set ownerLeft`;
        if (item.ownerId !== null && !prev && !has(board.members, item.ownerId)) return `items[${i}]: bad ownerId`;
      }
      const ids = new Set(Object.keys(board.ledger));
      for (const id of op.remove) ids.delete(id);
      for (const item of op.items) ids.add(item.id);
      return no(ids.size <= MAX_LEDGER, `a board holds at most ${MAX_LEDGER} ledger items`);
    }
    case "ledger.confirm": {
      if (!has(board.ledger, op.id)) return "no such ledger item";
      if (!has(board.members, by)) return "not a member";
      const item = board.ledger[op.id];
      if (item.answer === null) return "the item has no answer";
      return no(!op.accept || item.state !== "confirmed", "already confirmed");
    }
    case "ledger.owner":
      if (by !== board.ownerId) return "only the board owner may set a ledger owner";
      if (!has(board.ledger, op.id)) return "no such ledger item";
      return no(op.ownerId === null || (has(board.members, op.ownerId) && !board.left?.includes(op.ownerId)), "owner is not a member");
  }
}

/** Who may upload a content id that a MapItem (its map's adder) or a ledger crop (the item's ingester) names, or null. */
function namedContentUploader(board: Board, contentId: string): MemberId | null {
  if (!CONTENT_ID.test(contentId)) return null;
  for (const map of Object.values(board.maps)) {
    for (const item of Object.values(map.items)) if (item.contentId === contentId || item.nodeContentId === contentId) return map.by;
  }
  for (const l of Object.values(board.ledger)) {
    if (l.ask.crop === contentId || l.answer?.crop === contentId) return l.ingested.by;
  }
  return null;
}

/** A notice.add fits when the board is under the cap, or applyOp can drop an old pulled or skipped one. */
function roomHasNoticeRoom(board: Board): boolean {
  const notices = Object.values(board.notices);
  return notices.length < NOTICE_CAP || notices.some((n) => n.state !== "new");
}

/** Caps for the ops the room makes itself. */
function roomOpFits(board: Board, op: Op): boolean {
  if (op.op === "notice.add") return roomHasNoticeRoom(board);
  if (op.op === "proposal.add") return Object.keys(board.proposals).length < MAX_PROPOSALS;
  if (op.op === "decision.add") return has(board.decisions, op.decision.id) || Object.keys(board.decisions).length < MAX_DECISIONS;
  return true;
}

/** The entity id a refused reply names. */
function idOf(op: Op): string | null {
  switch (op.op) {
    case "card.add":
      return op.card.id;
    case "wire.add":
      return op.wire.id;
    case "ask.add":
      return op.ask.id;
    case "context.add":
      return op.item.id;
    case "member.put":
      return op.member.id;
    case "map.put":
      return op.map.id;
    case "map.items":
      return op.mapId;
    case "region.put":
      return op.region.id;
    case "notice.add":
      return op.notice.id;
    case "proposal.add":
      return op.proposal.id;
    case "decision.add":
      return op.decision.id;
    case "board.rename":
    case "board.sharing":
    case "board.project":
    case "board.owner":
    case "ledger.put":
      return null;
    default:
      return op.id;
  }
}

/** The history an applied op adds, capped per op so one patch cannot wipe history. */
function eventsOf(prev: Board, next: Board, op: Op): { cardId: CardId; event: HistoryEvent }[] {
  const on = (cardId: CardId, events: HistoryEvent[]) => events.slice(0, MAX_HISTORY_PER_OP).map((event) => ({ cardId, event }));
  switch (op.op) {
    case "card.add":
      return has(next.cards, op.card.id) && next.cards[op.card.id].kind === "thread" ? on(op.card.id, [{ type: "created" }]) : [];
    case "card.patch": {
      if (!has(prev.cards, op.id) || !has(next.cards, op.id)) return [];
      const a = prev.cards[op.id];
      const b = next.cards[op.id];
      if (a.kind !== "thread" || b.kind !== "thread") return [];
      const events: HistoryEvent[] = [];
      if (isObject(b.t3) && (a.t3?.environmentId !== b.t3.environmentId || a.t3?.threadId !== b.t3.threadId)) events.push({ type: "linked" });
      if (!a.closed && isObject(b.closed) && (b.closed.as === "done" || b.closed.as === "dropped")) events.push({ type: "closed", as: b.closed.as });
      if (a.closed && b.closed === null) events.push({ type: "reopened" });
      if (typeof b.goal === "string" && a.goal !== b.goal) events.push({ type: "goal" });
      const prs = (card: typeof a) =>
        (isObject(card.facts) && Array.isArray(card.facts.pullRequests) ? card.facts.pullRequests : []).filter((p) => isObject(p) && isNonNegInt(p.number));
      const before = new Map(prs(a).map((p) => [p.number, p.state]));
      for (const p of prs(b)) {
        const was = before.get(p.number);
        if (p.state === "open" && was === undefined) events.push({ type: "pr", number: p.number, state: "open" });
        if (p.state === "merged" && was !== "merged") events.push({ type: "pr", number: p.number, state: "merged" });
      }
      return on(op.id, events);
    }
    case "ask.add":
      return !has(prev.asks, op.ask.id) && has(next.asks, op.ask.id) ? on(op.ask.cardId, [{ type: "asked", to: op.ask.to }]) : [];
    case "ask.resolve": {
      if (!has(prev.asks, op.id)) return [];
      const ask = prev.asks[op.id];
      return on(ask.cardId, [{ type: "answered", as: op.as, from: ask.from, to: ask.to }]);
    }
    case "context.add": {
      if (has(prev.contexts, op.item.id) || !has(next.contexts, op.item.id)) return [];
      const label = op.item.kind === "link" ? op.item.title : op.item.name;
      const cardId = op.item.scope.kind === "thread" ? op.item.scope.cardId : "";
      return on(cardId, [{ type: "context-added", label }]);
    }
    case "context.del": {
      if (!has(prev.contexts, op.id) || has(next.contexts, op.id)) return [];
      const item = prev.contexts[op.id];
      const label = item.kind === "link" ? item.title : item.name;
      const cardId = item.scope.kind === "thread" ? item.scope.cardId : "";
      return on(cardId, [{ type: "context-removed", label }]);
    }
    default:
      return [];
  }
}

function parsePeerSignal(v: unknown): PeerSignal | null {
  if (!isObject(v)) return null;
  if (v.kind === "offer" || v.kind === "answer") {
    if (!onlyKeys(v, SIGNAL_SDP_KEYS) || !isStr(v.sdp, MAX_SDP_CHARS)) return null;
    if (!v.sdp.startsWith("v=0\r\n") && !v.sdp.startsWith("v=0\n")) return null;
    return { kind: v.kind, sdp: v.sdp };
  }
  if (v.kind === "candidate") {
    if (!onlyKeys(v, SIGNAL_CANDIDATE_KEYS) || !isStr(v.candidate, MAX_CANDIDATE_CHARS)) return null;
    if (!v.candidate.startsWith("a=candidate:") && !v.candidate.startsWith("candidate:")) return null;
    return { kind: "candidate", candidate: v.candidate };
  }
  if (v.kind === "reject") {
    if (!onlyKeys(v, SIGNAL_REJECT_KEYS) || !isStr(v.reason, MAX_SIGNAL_REASON) || v.reason.trim().length === 0) return null;
    return { kind: "reject", reason: v.reason };
  }
  return null;
}

/** Returns the message, or a short reason it was rejected. */
function parseClientMessage(text: string): ClientMessage | string {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return "malformed JSON";
  }
  if (!isObject(raw)) return "message must be an object";
  if (!isDepthOk(raw)) return "nesting too deep";
  if (raw.t === "hello") {
    if (!onlyKeys(raw, HELLO_MSG_KEYS)) return "invalid hello";
    const member = parseMember(raw.member);
    if (!member) return "invalid member";
    if (has(raw, "secret") && (typeof raw.secret !== "string" || !SECRET_TOKEN.test(raw.secret))) return "invalid member secret";
    const secret = typeof raw.secret === "string" ? { secret: raw.secret } : {};
    if (has(raw, "protocolVersion")) {
      if (!isNonNegInt(raw.protocolVersion)) return "invalid protocolVersion";
      return { t: "hello", member, protocolVersion: raw.protocolVersion, ...secret };
    }
    return { t: "hello", member, ...secret };
  }
  if (raw.t === "op") {
    const op = parseOp(raw.op);
    return op ? { t: "op", op } : "unknown or invalid op";
  }
  if (raw.t === "signal") {
    if (!onlyKeys(raw, SIGNAL_MSG_KEYS)) return "invalid signal";
    if (!isId(raw.to) || typeof raw.transferId !== "string" || !TRANSFER_ID.test(raw.transferId) || !isId(raw.itemId)) {
      return "invalid signal target";
    }
    const signal = parsePeerSignal(raw.signal);
    if (!signal) return "invalid peer signal";
    return { t: "signal", to: raw.to, transferId: raw.transferId, itemId: raw.itemId, signal };
  }
  if (raw.t === "touch") {
    return Object.keys(raw).length === 1 ? { t: "touch" } : "invalid touch";
  }
  return "unknown message type";
}

export class BoardRoom extends DurableObject<Env> {
  /** Null until POST /rooms has created this room, or after expiry/deletion. Rebuilt from storage on wake. */
  private board: Board | null;
  private ownerAccountId: string | null = null;
  private lastActivityAt = 0;
  private warnedAt: number | null = null;
  private expiredAt: number | null = null;
  private deletedAt: number | null = null;
  /** Per-socket short-window rate limit counter (in-memory only; hibernation resets cleanly after 10s > 5s window). */
  private rates = new WeakMap<WebSocket, RateBucket>();
  /** Bytes each relay socket has sent. */
  private relayed = new WeakMap<WebSocket, number>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    // Answer keepalive pings at the edge without waking this Durable Object from hibernation.
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('{"t":"ping"}', '{"t":"pong"}'));
    this.board = this.load();
  }

  private minProtocolVersion(): number {
    const raw = this.env.MIN_PROTOCOL_VERSION;
    if (raw) {
      const n = Number(raw);
      if (Number.isInteger(n) && n >= 1) return n;
    }
    return PROTOCOL_VERSION;
  }

  private roomStorageCapBytes(): number {
    if (!limitsEnabled(this.env)) return MAX_ROOM_STORAGE_BYTES;
    return resolvePlanLimits(this.env, this.ownerAccountId ?? undefined).maxRoomStorageBytes;
  }

  private computeExpiry(now = Date.now()): BoardExpiry | undefined {
    if (!idleCleanupEnabled(this.env) || !this.board) return undefined;
    const limits = resolvePlanLimits(this.env, this.ownerAccountId ?? undefined);
    const base = this.lastActivityAt > 0 ? this.lastActivityAt : now;
    const warnAt = base + limits.idleWarnSeconds * 1000;
    const expiresAt = base + limits.idleExpireSeconds * 1000;
    return {
      lastActivityAt: base,
      warnAt,
      expiresAt,
      warning: now >= warnAt,
    };
  }

  private ensureStorageTable(board: Board): void {
    const sql = this.ctx.storage.sql;
    const existed =
      sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'storage_objects'").toArray().length > 0;
    if (existed) return;
    this.ctx.storage.transactionSync(() => {
      sql.exec(`
        CREATE TABLE IF NOT EXISTS storage_objects (
          item_id TEXT PRIMARY KEY,
          bytes INTEGER NOT NULL,
          created_at INTEGER NOT NULL
        );
      `);
      // Backfill existing Stored-mode shared items so quota and orphan tracking cover pre-migration rooms.
      if (board.sharingMode === "stored") {
        const now = Date.now();
        for (const [itemId, item] of Object.entries(board.contexts)) {
          if (item.shared && typeof item.sharedSize === "number" && item.sharedSize > 0) {
            sql.exec(
              "INSERT OR IGNORE INTO storage_objects (item_id, bytes, created_at) VALUES (?, ?, ?)",
              itemId,
              item.sharedSize + ENCRYPTION_OVERHEAD_BYTES,
              now,
            );
          }
        }
      }
    });
  }

  private storageStats(itemId: string): { totalBytes: number; objectCount: number; existingBytes: number } {
    const sql = this.ctx.storage.sql;
    const agg = sql.exec<{ total: number | null; cnt: number }>("SELECT COALESCE(SUM(bytes), 0) AS total, COUNT(*) AS cnt FROM storage_objects").one();
    const row = sql.exec<{ bytes: number }>("SELECT bytes FROM storage_objects WHERE item_id = ?", itemId).toArray()[0];
    return {
      totalBytes: Number(agg.total ?? 0),
      objectCount: Number(agg.cnt ?? 0),
      existingBytes: row ? Number(row.bytes) : 0,
    };
  }

  private totalStorageBytes(): number {
    const agg = this.ctx.storage.sql
      .exec<{ total: number | null }>("SELECT COALESCE(SUM(bytes), 0) AS total FROM storage_objects")
      .one();
    return Number(agg.total ?? 0);
  }

  private trackedObjectIds(): Set<string> {
    return new Set(this.ctx.storage.sql.exec<{ item_id: string }>("SELECT item_id FROM storage_objects").toArray().map((r) => r.item_id));
  }

  private async scheduleNextAlarm(minOverrideMs?: number): Promise<void> {
    if (!this.board) return;
    try {
      const now = Date.now();
      let target: number | null = minOverrideMs !== undefined ? now + minOverrideMs : null;

      // 1. Check earliest orphan upload sweep deadline.
      const rows = this.ctx.storage.sql
        .exec<{ item_id: string; created_at: number }>("SELECT item_id, created_at FROM storage_objects")
        .toArray();
      for (const row of rows) {
        const item = has(this.board.contexts, row.item_id) ? this.board.contexts[row.item_id] : undefined;
        if (!item) {
          const at = now + 1_000;
          target = target === null ? at : Math.min(target, at);
        } else if (!item.shared) {
          const at = Math.max(now + 1_000, row.created_at + ORPHAN_UPLOAD_TTL_MS);
          target = target === null ? at : Math.min(target, at);
        }
      }

      // 2. Check idle warning / expiry deadline when idle cleanup is enabled.
      const expiry = this.computeExpiry(now);
      if (expiry) {
        let idleTarget: number;
        if (now >= expiry.expiresAt) {
          idleTarget = now + 500;
        } else if (now >= expiry.warnAt) {
          idleTarget = this.warnedAt === null ? now + 500 : expiry.expiresAt;
        } else {
          idleTarget = expiry.warnAt;
        }
        target = target === null ? idleTarget : Math.min(target, idleTarget);
      }

      if (target !== null) {
        await this.ctx.storage.setAlarm(target);
      }
    } catch {}
  }

  private async recordActivity(now = Date.now(), broadcastIfCleared = true): Promise<void> {
    if (!this.board) return;
    const prevExpiry = this.computeExpiry(now);
    const wasWarned = Boolean(this.warnedAt !== null || prevExpiry?.warning);
    this.lastActivityAt = now;
    this.warnedAt = null;
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('lastActivityAt', ?)", String(now));
      this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = 'warnedAt'");
    });
    if (broadcastIfCleared && wasWarned) {
      const nextExpiry = this.computeExpiry(now);
      if (nextExpiry) this.broadcast({ t: "expiry", expiry: nextExpiry });
    }
    if (this.ownerAccountId && this.env.ACCOUNTS) {
      try {
        await this.env.ACCOUNTS.getByName(this.ownerAccountId).touchBoard(this.board.id, now);
      } catch {}
    }
    await this.scheduleNextAlarm();
  }

  private async syncAccountStorage(): Promise<void> {
    if (!this.board || !this.ownerAccountId || !this.env.ACCOUNTS) return;
    try {
      await this.env.ACCOUNTS.getByName(this.ownerAccountId).setBoardStorage(this.board.id, this.totalStorageBytes());
    } catch {}
  }

  private checkRateLimit(ws: WebSocket): boolean {
    const now = Date.now();
    let bucket = this.rates.get(ws);
    if (!bucket || now >= bucket.resetAt) {
      bucket = { count: 1, resetAt: now + WS_RATE_WINDOW_MS };
      this.rates.set(ws, bucket);
      return true;
    }
    bucket.count++;
    return bucket.count <= WS_RATE_MAX_MSGS;
  }

  private load(): Board | null {
    const sql = this.ctx.storage.sql;
    if (sql.databaseSize === 0) return null;
    if (sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'meta'").toArray().length === 0) return null;
    const meta = new Map(sql.exec<{ key: string; value: string }>("SELECT key, value FROM meta").toArray().map((r) => [r.key, r.value]));
    const rawExpired = meta.get("expiredAt");
    if (rawExpired) {
      const n = Number(rawExpired);
      this.expiredAt = Number.isFinite(n) ? n : Date.now();
      return null;
    }
    const rawDeleted = meta.get("deletedAt");
    if (rawDeleted) {
      const n = Number(rawDeleted);
      this.deletedAt = Number.isFinite(n) ? n : Date.now();
      return null;
    }
    const id = meta.get("id");
    const name = meta.get("name");
    if (id === undefined || name === undefined || !meta.has("secretHash")) return null;
    this.ownerAccountId = meta.get("ownerAccountId") ?? null;
    const rawActivity = meta.get("lastActivityAt");
    if (rawActivity && Number.isFinite(Number(rawActivity)) && Number(rawActivity) > 0) {
      this.lastActivityAt = Number(rawActivity);
    } else {
      // Safe migration for pre-idle-cleanup boards: grant a fresh full idle window without dropping data.
      this.lastActivityAt = Date.now();
      sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('lastActivityAt', ?)", String(this.lastActivityAt));
    }
    const rawWarned = meta.get("warnedAt");
    this.warnedAt = rawWarned && Number.isFinite(Number(rawWarned)) ? Number(rawWarned) : null;

    const rawMode = meta.get("sharingMode");
    const sharingMode: SharingMode = rawMode === "direct" || rawMode === "stored" ? rawMode : "none";
    let directLookup: DirectLookup | undefined;
    const rawLookup = meta.get("directLookup");
    if (sharingMode === "direct" && rawLookup) {
      try {
        const parsed = parseDirectLookup(JSON.parse(rawLookup));
        if (parsed) directLookup = parsed;
      } catch {}
    }
    let project: Board["project"] = null;
    try {
      const raw = meta.get("project");
      if (raw) project = JSON.parse(raw);
    } catch {}
    let left: MemberId[] = [];
    try {
      const raw = meta.get("left");
      if (raw) left = JSON.parse(raw);
    } catch {}
    const board: Board = {
      id,
      name,
      sharingMode,
      ...(directLookup ? { directLookup } : {}),
      ownerId: meta.get("ownerId") ?? null,
      project,
      ...(left.length ? { left } : {}),
      members: {},
      cards: {},
      wires: {},
      asks: {},
      contexts: {},
      history: [],
      maps: {},
      regions: {},
      notices: {},
      proposals: {},
      decisions: {},
      ledger: {},
    };
    const items: [string, MapItem][] = [];
    for (const row of sql.exec<{ kind: Kind; id: string; json: string }>("SELECT kind, id, json FROM entities").toArray()) {
      if (row.id === "__proto__") continue;
      const value = JSON.parse(row.json);
      if (row.kind === "member") board.members[row.id] = value;
      else if (row.kind === "card") board.cards[row.id] = value;
      else if (row.kind === "ask") board.asks[row.id] = value;
      else if (row.kind === "context") board.contexts[row.id] = value;
      else if (row.kind === "history") board.history.push(value);
      else if (row.kind === "wire") board.wires[row.id] = value;
      else if (row.kind === "map") board.maps[row.id] = { ...value, items: {} };
      else if (row.kind === "mapitem") items.push([JSON.parse(row.id)[0], value]);
      else if (row.kind === "region") board.regions[row.id] = value;
      else if (row.kind === "notice") board.notices[row.id] = value;
      else if (row.kind === "proposal") board.proposals[row.id] = value;
      else if (row.kind === "decision") board.decisions[row.id] = value;
      else if (row.kind === "ledger") board.ledger[row.id] = value;
    }
    for (const [mapId, item] of items) if (has(board.maps, mapId) && item.id !== "__proto__") board.maps[mapId].items[item.id] = item;
    board.history.sort((a, b) => a.id - b.id);
    this.ensureStorageTable(board);
    return board;
  }

  /** Called by the Worker when a room is created. */
  async create(
    id: string,
    name: string,
    secretHash: string,
    sharingMode: SharingMode = "none",
    directLookup?: DirectLookup,
    ownerAccountId?: string,
  ): Promise<void> {
    if (this.board || this.expiredAt !== null || this.deletedAt !== null) throw new Error("room already exists");
    const mode: SharingMode = sharingMode === "direct" || sharingMode === "stored" ? sharingMode : "none";
    const lookup = mode === "direct" && directLookup ? parseDirectLookup(directLookup) ?? undefined : undefined;
    const now = Date.now();
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      sql.exec(`
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS entities (kind TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY (kind, id));
        CREATE TABLE IF NOT EXISTS storage_objects (item_id TEXT PRIMARY KEY, bytes INTEGER NOT NULL, created_at INTEGER NOT NULL);
      `);
      sql.exec(
        "INSERT INTO meta (key, value) VALUES ('id', ?), ('name', ?), ('secretHash', ?), ('sharingMode', ?), ('lastActivityAt', ?)",
        id,
        name,
        secretHash,
        mode,
        String(now),
      );
      if (lookup) {
        sql.exec("INSERT INTO meta (key, value) VALUES ('directLookup', ?)", JSON.stringify(lookup));
      }
      if (ownerAccountId) {
        sql.exec("INSERT INTO meta (key, value) VALUES ('ownerAccountId', ?)", ownerAccountId);
      }
    });
    this.ownerAccountId = ownerAccountId ?? null;
    this.lastActivityAt = now;
    this.warnedAt = null;
    this.board = {
      id,
      name,
      sharingMode: mode,
      ...(lookup ? { directLookup: lookup } : {}),
      ownerId: null,
      project: null,
      members: {},
      cards: {},
      wires: {},
      asks: {},
      contexts: {},
      history: [],
      maps: {},
      regions: {},
      notices: {},
      proposals: {},
      decisions: {},
      ledger: {},
    };
    await this.scheduleNextAlarm();
  }

  /** Deletes all R2 blobs belonging to this room (tracked + prefix sweep). */
  private async purgeAllR2(roomId: string): Promise<boolean> {
    if (!this.env.CONTENT_BUCKET) return true;
    const keys = new Set<string>();
    for (const id of this.trackedObjectIds()) {
      keys.add(`rooms/${roomId}/items/${id}`);
    }
    try {
      let cursor: string | undefined;
      for (let page = 0; page < 20; page++) {
        const listed = await this.env.CONTENT_BUCKET.list({ prefix: `rooms/${roomId}/`, cursor });
        for (const obj of listed.objects) keys.add(obj.key);
        if (!listed.truncated) break;
        cursor = listed.cursor;
      }
      if (keys.size > 0) {
        await this.env.CONTENT_BUCKET.delete([...keys]);
      }
      return true;
    } catch {
      logEvent("error", "r2_room_purge_failed", { roomId, count: keys.size });
      return false;
    }
  }

  /** Allows the authenticated board owner to remove a board and free its quota slot. */
  async deleteByOwner(accountId: string): Promise<{ ok: true } | { ok: false; status: number; reason: string }> {
    if (this.expiredAt !== null || this.deletedAt !== null) return { ok: false, status: 410, reason: "already_removed" };
    if (!this.board) return { ok: false, status: 404, reason: "room_not_found" };
    if (!this.ownerAccountId || this.ownerAccountId !== accountId) {
      return { ok: false, status: 403, reason: "not_room_owner" };
    }
    const roomId = this.board.id;
    const purged = await this.purgeAllR2(roomId);
    if (!purged) return { ok: false, status: 502, reason: "storage_purge_failed" };
    const now = Date.now();
    for (const ws of this.ctx.getWebSockets()) {
      try {
        ws.close(4410, "board removed");
      } catch {}
    }
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec("DELETE FROM entities");
      this.ctx.storage.sql.exec("DELETE FROM storage_objects");
      this.ctx.storage.sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('deletedAt', ?)", String(now));
    });
    this.deletedAt = now;
    this.board = null;
    try {
      await this.ctx.storage.deleteAlarm();
    } catch {}
    if (this.env.ACCOUNTS) {
      try {
        await this.env.ACCOUNTS.getByName(accountId).markBoardDeleted(roomId);
      } catch {}
    }
    return { ok: true };
  }

  /** Called by the Worker before any R2 read/write/delete for Stored-mode content. */
  async authorizeContent(
    action: "put" | "get" | "delete",
    secret: string,
    memberId: string,
    itemId: string,
  ): Promise<{ ok: true; maxBytes: number; remainingBytes: number } | { ok: false; status: number; reason: string }> {
    if (this.expiredAt !== null) return { ok: false, status: 410, reason: "board_expired" };
    if (this.deletedAt !== null) return { ok: false, status: 410, reason: "board_deleted" };
    if (!this.board) return { ok: false, status: 404, reason: "room_not_found" };
    const stored = this.ctx.storage.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = 'secretHash'").one().value;
    if (!hashesMatch(await hashSecret(secret), stored)) return { ok: false, status: 403, reason: "invalid_secret" };
    if (this.board.sharingMode !== "stored") return { ok: false, status: 403, reason: "not_stored_mode" };
    if (!has(this.board.members, memberId)) return { ok: false, status: 403, reason: "not_a_member" };
    if (!has(this.board.contexts, itemId)) {
      // A raw page copy, frame image or crop that a MapItem or a ledger item names.
      const uploader = namedContentUploader(this.board, itemId);
      if (uploader === null) return { ok: false, status: 404, reason: "item_not_found" };
      if (action === "get") return { ok: true, maxBytes: 0, remainingBytes: 0 };
      if (uploader !== memberId) return { ok: false, status: 403, reason: "not_item_owner" };
      if (action === "delete") return { ok: true, maxBytes: 0, remainingBytes: 0 };
      const stats = this.storageStats(itemId);
      if (stats.existingBytes === 0 && stats.objectCount >= MAX_ROOM_STORAGE_OBJECTS) return { ok: false, status: 413, reason: "room_object_limit" };
      const remainingBytes = Math.max(0, this.roomStorageCapBytes() - (stats.totalBytes - stats.existingBytes));
      if (remainingBytes < 1) return { ok: false, status: 413, reason: "room_storage_limit" };
      return { ok: true, maxBytes: MAX_FILE_BYTES, remainingBytes };
    }
    const item = this.board.contexts[itemId];
    if (action === "put") {
      if (item.addedBy !== memberId) return { ok: false, status: 403, reason: "not_item_owner" };
      if (item.kind === "link" && (item.via === undefined || item.via === "link")) return { ok: false, status: 403, reason: "link_not_mcp" };
      const stats = this.storageStats(itemId);
      const isNew = stats.existingBytes === 0;
      if (isNew && stats.objectCount >= MAX_ROOM_STORAGE_OBJECTS) {
        return { ok: false, status: 413, reason: "room_object_limit" };
      }
      const roomCap = this.roomStorageCapBytes();
      const remainingBytes = Math.max(0, roomCap - (stats.totalBytes - stats.existingBytes));
      if (remainingBytes < 1) {
        return { ok: false, status: 413, reason: "room_storage_limit" };
      }
      return { ok: true, maxBytes: item.kind === "file" ? MAX_FILE_BYTES : MAX_SHARED_TEXT_BYTES, remainingBytes };
    }
    if (action === "delete") {
      if (item.addedBy !== memberId) return { ok: false, status: 403, reason: "not_item_owner" };
      return { ok: true, maxBytes: 0, remainingBytes: 0 };
    }
    if (!item.shared) return { ok: false, status: 404, reason: "item_not_shared" };
    return { ok: true, maxBytes: 0, remainingBytes: 0 };
  }

  /** Atomically reserves/records an uploaded R2 object against per-room and per-account byte and count quotas. */
  async recordUpload(
    itemId: string,
    bytes: number,
  ): Promise<{ ok: true } | { ok: false; status: number; reason: string; message?: string }> {
    if (this.expiredAt !== null) return { ok: false, status: 410, reason: "board_expired" };
    if (!this.board) return { ok: false, status: 404, reason: "room_not_found" };
    if (!has(this.board.contexts, itemId) && namedContentUploader(this.board, itemId) === null) {
      return { ok: false, status: 404, reason: "item_not_found" };
    }
    const stats = this.storageStats(itemId);
    const isNew = stats.existingBytes === 0;
    const roomCap = this.roomStorageCapBytes();
    if (isNew && stats.objectCount >= MAX_ROOM_STORAGE_OBJECTS) {
      return {
        ok: false,
        status: 413,
        reason: "room_object_limit",
        message: "This board reached its shared item limit. Unshare older files to make room.",
      };
    }
    const nextRoomTotal = stats.totalBytes - stats.existingBytes + bytes;
    if (nextRoomTotal > roomCap) {
      return {
        ok: false,
        status: 413,
        reason: "room_storage_limit",
        message: "This board reached its storage limit. Unshare older files to make room.",
      };
    }
    if (this.ownerAccountId && this.env.ACCOUNTS) {
      const ledgerRes = await this.env.ACCOUNTS.getByName(this.ownerAccountId).reserveStorage(
        this.board.id,
        nextRoomTotal,
        limitsEnabled(this.env),
      );
      if (!ledgerRes.ok) {
        return { ok: false, status: 413, reason: ledgerRes.code, message: ledgerRes.message };
      }
    }
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec(
        "INSERT OR REPLACE INTO storage_objects (item_id, bytes, created_at) VALUES (?, ?, ?)",
        itemId,
        bytes,
        Date.now(),
      );
    });
    await this.recordActivity(Date.now(), true);
    return { ok: true };
  }

  /** Removes a tracked R2 object from the room's and account's quota ledger after deletion or failed upload. */
  async clearUpload(itemId: string): Promise<void> {
    if (!this.board) return;
    this.ctx.storage.sql.exec("DELETE FROM storage_objects WHERE item_id = ?", itemId);
    await this.syncAccountStorage();
  }

  /** Sweeps orphaned R2 objects and enforces hosted idle warning / expiry. */
  async alarm(): Promise<void> {
    if (!this.board) return;
    const now = Date.now();
    let retryMs: number | undefined;

    // 1. Check hosted idle expiry first so abandoned boards and all their R2 files are removed cleanly.
    const expiry = this.computeExpiry(now);
    if (expiry) {
      if (now >= expiry.expiresAt) {
        const roomId = this.board.id;
        const purged = await this.purgeAllR2(roomId);
        if (!purged) {
          await this.scheduleNextAlarm(60_000);
          return;
        }
        for (const ws of this.ctx.getWebSockets()) {
          try {
            ws.close(4410, "board expired");
          } catch {}
        }
        this.ctx.storage.transactionSync(() => {
          this.ctx.storage.sql.exec("DELETE FROM entities");
          this.ctx.storage.sql.exec("DELETE FROM storage_objects");
          this.ctx.storage.sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('expiredAt', ?)", String(now));
        });
        const owner = this.ownerAccountId;
        this.expiredAt = now;
        this.board = null;
        if (owner && this.env.ACCOUNTS) {
          try {
            await this.env.ACCOUNTS.getByName(owner).markBoardExpired(roomId);
          } catch {}
        }
        logEvent("warn", "board_idle_expired", { roomId });
        return;
      }
      if (now >= expiry.warnAt && this.warnedAt === null) {
        this.warnedAt = now;
        this.ctx.storage.sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('warnedAt', ?)", String(now));
        this.broadcast({ t: "expiry", expiry });
      }
    }

    // 2. Sweep orphaned R2 objects (deleted items, failed deletes, or uploads abandoned before context.share).
    if (this.env.CONTENT_BUCKET) {
      const rows = this.ctx.storage.sql
        .exec<{ item_id: string; created_at: number }>("SELECT item_id, created_at FROM storage_objects")
        .toArray();
      const toDelete: string[] = [];
      for (const row of rows) {
        const item = has(this.board.contexts, row.item_id) ? this.board.contexts[row.item_id] : undefined;
        if (!item) {
          if (namedContentUploader(this.board, row.item_id) === null) toDelete.push(row.item_id);
        } else if (!item.shared && now - row.created_at >= ORPHAN_UPLOAD_TTL_MS) {
          toDelete.push(row.item_id);
        }
      }
      if (toDelete.length > 0) {
        try {
          await this.env.CONTENT_BUCKET.delete(toDelete.map((id) => `rooms/${this.board!.id}/items/${id}`));
          this.ctx.storage.transactionSync(() => {
            for (const id of toDelete) {
              this.ctx.storage.sql.exec("DELETE FROM storage_objects WHERE item_id = ?", id);
            }
          });
          await this.syncAccountStorage();
        } catch {
          logEvent("error", "r2_orphan_sweep_failed", { roomId: this.board.id, count: toDelete.length });
          retryMs = 60_000;
        }
      }
    }

    await this.scheduleNextAlarm(retryMs);
  }

  async fetch(request: Request): Promise<Response> {
    const hdrs = { "X-CollabCore-Service": SERVICE_VERSION };
    if (this.expiredAt !== null) {
      return new Response(
        JSON.stringify({ error: "board_expired", message: "This board was removed after being inactive on the hosted room." }),
        { status: 410, headers: { ...hdrs, "Content-Type": "application/json" } },
      );
    }
    if (this.deletedAt !== null) {
      return new Response(
        JSON.stringify({ error: "board_deleted", message: "This board was removed by its owner." }),
        { status: 410, headers: { ...hdrs, "Content-Type": "application/json" } },
      );
    }
    if (!this.board) return new Response("room not found", { status: 404, headers: hdrs });
    const url = new URL(request.url);
    if (url.searchParams.has("secret")) {
      logEvent("warn", "ws_secret_in_url_rejected", { roomId: this.board.id, status: 403 });
      return new Response("forbidden", { status: 403, headers: hdrs });
    }
    const secret = bearerSecretFromHeaders(request.headers);
    if (!secret) {
      logEvent("warn", "ws_auth_rejected", { roomId: this.board.id, reason: "missing_bearer", status: 403 });
      return new Response("forbidden", { status: 403, headers: hdrs });
    }
    const stored = this.ctx.storage.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = 'secretHash'").one().value;
    if (!hashesMatch(await hashSecret(secret), stored)) {
      logEvent("warn", "ws_auth_rejected", { roomId: this.board.id, reason: "invalid_secret", status: 403 });
      return new Response("forbidden", { status: 403, headers: hdrs });
    }
    if (request.headers.get("Upgrade") !== "websocket") {
      return new Response("expected a WebSocket upgrade", { status: 426, headers: hdrs });
    }
    const relay = RELAY_PATH.exec(url.pathname);
    if (relay) return this.openRelay(relay[1], hdrs);
    const relays = new Set(this.ctx.getWebSockets("relay"));
    const active = this.ctx.getWebSockets().filter((s) => !relays.has(s) && (s.readyState === WebSocket.OPEN || s.readyState === WebSocket.CONNECTING)).length;
    if (active >= MAX_CONNECTIONS_PER_ROOM) {
      logEvent("warn", "ws_connection_rejected", { roomId: this.board.id, reason: "room_connection_limit", status: 429 });
      return new Response("too many connections in room", { status: 429, headers: hdrs });
    }
    const verified = await verifySessionToken(request.headers.get("X-Account-Token"), this.env);
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server);
    if (verified) {
      server.serializeAttachment({ memberId: null, verified } satisfies Attachment);
    }
    this.ctx.waitUntil(this.scheduleNextAlarm());
    return new Response(null, { status: 101, webSocket: client, headers: hdrs });
  }

  /**
   * The path for two members whose networks block a direct connection. The room hands each binary message to the other
   * socket of the same transfer. The packets are encrypted between the two machines; nothing is read or stored.
   */
  private openRelay(transferId: string, headers: Record<string, string>): Response {
    if (this.board!.sharingMode !== "direct") return new Response("forbidden", { status: 403, headers });
    const open = (tag: string) => this.ctx.getWebSockets(tag).filter((s) => s.readyState === WebSocket.OPEN).length;
    const tag = `relay:${transferId}`;
    if (open(tag) >= 2 || open("relay") >= MAX_RELAY_SOCKETS_PER_ROOM) {
      logEvent("warn", "relay_rejected", { roomId: this.board!.id, status: 429 });
      return new Response("too many relay connections", { status: 429, headers });
    }
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, ["relay", tag]);
    return new Response(null, { status: 101, webSocket: client, headers });
  }

  private relay(ws: WebSocket, tag: string, message: string | ArrayBuffer): void {
    if (typeof message === "string" || message.byteLength > MAX_RELAY_MESSAGE_BYTES) return ws.close(4400, "packets only");
    const sent = (this.relayed.get(ws) ?? 0) + message.byteLength;
    if (sent > MAX_RELAY_BYTES) return ws.close(4413, "transfer too large");
    this.relayed.set(ws, sent);
    for (const s of this.ctx.getWebSockets(tag)) {
      if (s === ws) continue;
      try {
        s.send(message);
      } catch {}
    }
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    const roomId = this.board?.id ?? "unknown";
    try {
      if (!this.board) {
        return void ws.close(4410, "board expired");
      }
      const relayTag = this.ctx.getTags(ws).find((t) => t.startsWith("relay:"));
      if (relayTag) return this.relay(ws, relayTag, message);
      if (!this.checkRateLimit(ws)) {
        logEvent("warn", "ws_refused", { roomId, reason: "rate_limit_exceeded", code: 4429 });
        return void ws.close(4429, "rate limit exceeded");
      }
      if (typeof message !== "string") {
        logEvent("warn", "ws_refused", { roomId, reason: "binary_frame", code: 4400 });
        return void ws.close(4400, "text frames only");
      }
      if (new TextEncoder().encode(message).byteLength > MAX_MESSAGE_BYTES) {
        logEvent("warn", "ws_refused", { roomId, reason: "message_too_large", code: 4413 });
        return void ws.close(4413, "message too large");
      }
      const msg = parseClientMessage(message);
      if (typeof msg === "string") {
        logEvent("warn", "ws_refused", { roomId, reason: msg, code: 4400 });
        return void ws.close(4400, msg);
      }
      const att = ws.deserializeAttachment() as Attachment | null;
      const joinedId = att?.memberId ?? null;
      if (msg.t === "hello") {
        if (joinedId) {
          logEvent("warn", "ws_refused", { roomId, reason: "duplicate_hello", code: 4400 });
          return void ws.close(4400, "already said hello");
        }
        const minVer = this.minProtocolVersion();
        const clientVer = msg.protocolVersion ?? 0;
        if (clientVer < minVer) {
          logEvent("warn", "ws_refused", { roomId, reason: "protocol_too_old", clientVersion: clientVer, minVersion: minVer, code: 4426 });
          return void ws.close(4426, "update required");
        }
        const verified = att?.verified;
        let effectiveMember: Member;
        if (verified) {
          const legacyMember =
            has(this.board.members, msg.member.id) && !this.board.members[msg.member.id].accountId
              ? this.board.members[msg.member.id]
              : undefined;
          const existingVerified = has(this.board.members, verified.id) ? this.board.members[verified.id] : undefined;
          const effectiveId = legacyMember ? legacyMember.id : verified.id;
          effectiveMember = {
            id: effectiveId,
            name: verified.name,
            color: legacyMember?.color ?? existingVerified?.color ?? msg.member.color,
            accountId: verified.id,
            handle: verified.login,
            verified: true,
          };
        } else {
          if (authRequired(this.env) && msg.member.id.startsWith("github:")) {
            logEvent("warn", "ws_refused", { roomId, reason: "spoofed_account_id", code: 4400 });
            return void ws.close(4400, "invalid member id");
          }
          if (has(this.board.members, msg.member.id) && this.board.members[msg.member.id].verified) {
            logEvent("warn", "ws_refused", { roomId, reason: "hijack_verified_member", code: 4400 });
            return void ws.close(4400, "member requires sign in");
          }
          // Trust on first use: the first hello for a member id with a secret binds the id to that secret's hash.
          // A later hello for the id must carry the same secret. Ids that never sent a secret stay open (old clients).
          const offered = msg.secret ? await hashSecret(msg.secret) : null;
          const key = `memberSecret:${msg.member.id}`;
          const bound = this.ctx.storage.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = ?", key).toArray()[0]?.value ?? null;
          if (bound !== null && (offered === null || !hashesMatch(offered, bound))) {
            logEvent("warn", "ws_refused", { roomId, reason: "member_secret_mismatch", code: 4403 });
            this.send(ws, { t: "refused", op: "hello", id: msg.member.id, reason: "this member id belongs to another install" });
            return void ws.close(4403, "member id taken");
          }
          if (bound === null && offered !== null) {
            this.ctx.storage.sql.exec("INSERT INTO meta (key, value) VALUES (?, ?)", key, offered);
          }
          effectiveMember = msg.member;
        }

        const memberConns = this.live(ws).filter(
          (s) => (s.deserializeAttachment() as Attachment | null)?.memberId === effectiveMember.id,
        ).length;
        if (memberConns >= MAX_CONNECTIONS_PER_MEMBER) {
          logEvent("warn", "ws_refused", { roomId, reason: "member_connection_limit", code: 4429 });
          return void ws.close(4429, "too many connections for member");
        }
        const existing = has(this.board.members, effectiveMember.id) ? this.board.members[effectiveMember.id] : undefined;
        // A member who left and joins again is a member again.
        const memberChanged =
          !existing ||
          Boolean(this.board.left?.includes(effectiveMember.id)) ||
          (Boolean(verified) &&
            (existing.name !== effectiveMember.name ||
              existing.handle !== effectiveMember.handle ||
              existing.accountId !== effectiveMember.accountId ||
              existing.verified !== effectiveMember.verified));
        if (!existing) {
          if (Object.keys(this.board.members).length >= MAX_MEMBERS && !this.pruneOneMember()) {
            logEvent("warn", "ws_refused", { roomId, reason: "room_full", code: 4400 });
            return void ws.close(4400, "room full");
          }
        }
        if (memberChanged) {
          this.apply({ op: "member.put", member: effectiveMember }, effectiveMember.id);
        }
        // The board owner: the hosted owner account's member, else the first member to say hello.
        let ownerOp: Op | null = null;
        if (this.board.ownerId === null && (!this.ownerAccountId || effectiveMember.accountId === this.ownerAccountId)) {
          ownerOp = { op: "board.owner", to: effectiveMember.id };
          this.apply(ownerOp, effectiveMember.id);
        }
        ws.serializeAttachment({ memberId: effectiveMember.id, ...(verified ? { verified } : {}) } satisfies Attachment);
        const expiry = this.computeExpiry();
        this.send(ws, { t: "snapshot", board: this.board, online: this.online(), ...(expiry ? { expiry } : {}) });
        if (memberChanged) this.broadcast({ t: "op", op: { op: "member.put", member: effectiveMember }, by: effectiveMember.id }, ws);
        if (ownerOp) this.broadcast({ t: "op", op: ownerOp, by: "room" }, ws);
        this.broadcast({ t: "presence", online: this.online() });
      } else if (msg.t === "touch") {
        if (!joinedId) {
          logEvent("warn", "ws_refused", { roomId, reason: "touch_before_hello", code: 4401 });
          return void ws.close(4401, "send hello first");
        }
        await this.recordActivity(Date.now(), false);
        const expiry = this.computeExpiry();
        if (expiry) this.broadcast({ t: "expiry", expiry });
      } else if (msg.t === "signal") {
        if (!joinedId) {
          logEvent("warn", "ws_refused", { roomId, reason: "signal_before_hello", code: 4401 });
          return void ws.close(4401, "send hello first");
        }
        const board = this.board;
        if (board.sharingMode !== "direct") return;
        if (msg.to === joinedId || !has(board.members, msg.to)) return;
        if (!has(board.contexts, msg.itemId)) return;
        const item = board.contexts[msg.itemId];
        if (!item.shared) return;
        if (item.addedBy !== joinedId && item.addedBy !== msg.to) return;
        // Ephemeral point-to-point signalling only: never stored, never broadcast.
        const out: ServerMessage = {
          t: "signal",
          from: joinedId,
          transferId: msg.transferId,
          itemId: msg.itemId,
          signal: msg.signal,
        };
        const payload = JSON.stringify(out);
        for (const s of this.live(ws)) {
          const peerAtt = s.deserializeAttachment() as Attachment | null;
          if (peerAtt?.memberId === msg.to) {
            try {
              s.send(payload);
            } catch {}
          }
        }
      } else {
        if (!joinedId) {
          logEvent("warn", "ws_refused", { roomId, reason: "op_before_hello", code: 4401 });
          return void ws.close(4401, "send hello first");
        }
        let opToApply: Op = msg.op;
        if (opToApply.op === "member.put" && att?.verified) {
          if (opToApply.member.name !== att.verified.name) return;
          opToApply = {
            op: "member.put",
            member: {
              id: opToApply.member.id,
              name: att.verified.name,
              color: opToApply.member.color,
              accountId: att.verified.id,
              handle: att.verified.login,
              verified: true,
            },
          };
        }
        if (opToApply.op === "proposal.reply") opToApply = { ...opToApply, by: joinedId, at: new Date().toISOString() };
        const reason = refusal(this.board, opToApply, joinedId);
        if (reason !== null) {
          this.send(ws, { t: "refused", op: opToApply.op, id: idOf(opToApply), reason });
          return;
        }
        if (opToApply.op === "proposal.add") {
          // The gatekeeper decides the state; whatever the client sent for room-owned fields is replaced.
          const check = proposalCheck(this.board, opToApply);
          const { added, removed } = opToApply.proposal;
          opToApply = {
            op: "proposal.add",
            proposal: { ...opToApply.proposal, added: added ?? [], removed: removed ?? [], state: check ? "bounced" : "open", check, replies: [] },
          };
        }
        if (opToApply.op === "board.sharing" && opToApply.mode === "stored" && !storedModeEnabled(this.env)) {
          this.send(ws, { t: "refused", op: opToApply.op, id: idOf(opToApply), reason: "stored sharing is not enabled on this room" });
          return;
        }
        if (opToApply.op === "board.sharing" && opToApply.mode === "stored" && this.ownerAccountId && this.env.ACCOUNTS) {
          const upgrade = await this.env.ACCOUNTS.getByName(this.ownerAccountId).upgradeBoardToStored(
            this.board.id,
            limitsEnabled(this.env),
          );
          if (!upgrade.ok) {
            this.send(ws, {
              t: "error",
              code: upgrade.code,
              message: upgrade.message,
              used: upgrade.used,
              limit: upgrade.limit,
            });
            return;
          }
        }
        if (opToApply.op === "member.reset") {
          // The binding lives in meta, not in the board: drop it so the member's next hello binds its new secret.
          this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = ?", `memberSecret:${opToApply.id}`);
          this.broadcast({ t: "op", op: opToApply, by: joinedId });
          return;
        }
        const prevContexts = this.board.contexts;
        const prevBoard = this.board;
        const entries = this.apply(opToApply, joinedId);
        if (entries === null) return;
        if (opToApply.op === "board.rename" && this.ownerAccountId && this.env.ACCOUNTS) {
          try {
            await this.env.ACCOUNTS.getByName(this.ownerAccountId).renameBoard(this.board.id, opToApply.name);
          } catch {}
        }
        if (this.board.sharingMode === "stored" && this.env.CONTENT_BUCKET) {
          const tracked = this.trackedObjectIds();
          const toDelete: string[] = [];
          if (opToApply.op === "context.share" && !opToApply.shared && (prevContexts[opToApply.id]?.shared || tracked.has(opToApply.id))) {
            toDelete.push(opToApply.id);
          } else if (opToApply.op === "context.del" && (prevContexts[opToApply.id]?.shared || tracked.has(opToApply.id))) {
            toDelete.push(opToApply.id);
          } else if (opToApply.op === "card.del") {
            for (const [id, item] of Object.entries(prevContexts)) {
              if ((item.shared || tracked.has(id)) && !has(this.board.contexts, id)) toDelete.push(id);
            }
          }
          if (toDelete.length > 0) {
            try {
              await this.env.CONTENT_BUCKET.delete(toDelete.map((id) => `rooms/${this.board!.id}/items/${id}`));
              this.ctx.storage.transactionSync(() => {
                for (const id of toDelete) {
                  this.ctx.storage.sql.exec("DELETE FROM storage_objects WHERE item_id = ?", id);
                }
              });
              await this.syncAccountStorage();
            } catch {
              logEvent("error", "r2_delete_failed", { roomId, count: toDelete.length });
              await this.scheduleNextAlarm(60_000);
            }
          }
        }
        await this.recordActivity(Date.now(), true);
        this.broadcast({ t: "op", op: opToApply, by: joinedId });
        for (const entry of entries) this.broadcast({ t: "history", entry });
        const at = new Date().toISOString();
        for (const roomOp of effectsOf(prevBoard, this.board, opToApply, joinedId, { at, newId: () => crypto.randomUUID() })) {
          if (!roomOpFits(this.board, roomOp)) continue;
          if (this.apply(roomOp, joinedId) !== null) this.broadcast({ t: "op", op: roomOp, by: "room" });
        }
      }
    } catch {
      logEvent("error", "ws_internal_error", { roomId, code: 4500 });
      try {
        ws.close(4500, "internal error");
      } catch {}
    }
  }

  async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try {
      // Complete the close handshake. Codes like 1005/1006 cannot be echoed back.
      if (code >= 1000 && code < 5000 && ![1004, 1005, 1006, 1015].includes(code)) ws.close(code);
      else ws.close();
    } catch {}
    this.left(ws);
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    this.left(ws);
  }

  private left(ws: WebSocket): void {
    const att = ws.deserializeAttachment() as Attachment | null;
    if (att?.memberId) this.broadcast({ t: "presence", online: this.online(ws) }, ws);
  }

  /** Drops one offline member who owns no cards and has no open asks so the member map stays bounded. */
  private pruneOneMember(): boolean {
    const board = this.board!;
    const online = new Set(this.online());
    const referenced = new Set<string>();
    for (const c of Object.values(board.cards)) {
      referenced.add(ownerOf(c));
      if (c.kind === "thread" && c.assigneeId) referenced.add(c.assigneeId);
    }
    if (board.ownerId) referenced.add(board.ownerId);
    for (const m of Object.values(board.maps)) referenced.add(m.by);
    for (const a of Object.values(board.asks)) {
      referenced.add(a.from);
      if (a.to !== null) referenced.add(a.to);
    }
    for (const c of Object.values(board.contexts)) referenced.add(c.addedBy);
    for (const l of Object.values(board.ledger)) {
      if (l.ownerId) referenced.add(l.ownerId);
      if (l.ownerLeft) referenced.add(l.ownerLeft);
    }
    const victim = Object.keys(board.members).find((id) => !online.has(id) && !referenced.has(id));
    if (!victim) return false;
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec("DELETE FROM entities WHERE kind = 'member' AND id = ?", victim);
      this.ctx.storage.sql.exec("DELETE FROM meta WHERE key = ?", `memberSecret:${victim}`);
    });
    const { [victim]: _gone, ...members } = board.members;
    this.board = { ...board, members };
    return true;
  }

  /** Persist first, then update memory. Returns added history entries, or null when the op was a no-op. */
  private apply(op: Op, by: MemberId): HistoryEntry[] | null {
    const prev = this.board!;
    let next = applyOp(prev, op);
    if (next === prev) return null;
    const at = new Date().toISOString();
    let id = prev.history[prev.history.length - 1]?.id ?? 0;
    const entries: HistoryEntry[] = eventsOf(prev, next, op).map(({ cardId, event }) => ({ id: ++id, at, by, cardId, event }));
    for (const entry of entries) next = addHistory(next, entry);
    const evicted = [...prev.history, ...entries].slice(0, prev.history.length + entries.length - next.history.length);
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      if (next.name !== prev.name) sql.exec("UPDATE meta SET value = ? WHERE key = 'name'", next.name);
      if (next.sharingMode !== prev.sharingMode) {
        sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('sharingMode', ?)", next.sharingMode);
      }
      if (next.directLookup !== prev.directLookup) {
        if (next.directLookup) {
          sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('directLookup', ?)", JSON.stringify(next.directLookup));
        } else {
          sql.exec("DELETE FROM meta WHERE key = 'directLookup'");
        }
      }
      const sync = (kind: Kind, before: Record<string, unknown>, after: Record<string, unknown>) => {
        for (const id of Object.keys(before)) if (!has(after, id)) sql.exec("DELETE FROM entities WHERE kind = ? AND id = ?", kind, id);
        for (const [id, value] of Object.entries(after)) {
          if (!has(before, id) || before[id] !== value) sql.exec("INSERT OR REPLACE INTO entities (kind, id, json) VALUES (?, ?, ?)", kind, id, JSON.stringify(value));
        }
      };
      sync("member", prev.members, next.members);
      sync("card", prev.cards, next.cards);
      sync("wire", prev.wires, next.wires);
      sync("ask", prev.asks, next.asks);
      sync("context", prev.contexts, next.contexts);
      if (next.ownerId !== prev.ownerId) {
        if (next.ownerId) sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('ownerId', ?)", next.ownerId);
        else sql.exec("DELETE FROM meta WHERE key = 'ownerId'");
      }
      if (next.left !== prev.left) {
        if (next.left?.length) sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('left', ?)", JSON.stringify(next.left));
        else sql.exec("DELETE FROM meta WHERE key = 'left'");
      }
      if (next.project !== prev.project) {
        if (next.project) sql.exec("INSERT OR REPLACE INTO meta (key, value) VALUES ('project', ?)", JSON.stringify(next.project));
        else sql.exec("DELETE FROM meta WHERE key = 'project'");
      }
      // A map row holds the map without items; each item is its own row so no row grows past the SQLite value limit.
      if (next.maps !== prev.maps) {
        const itemKey = (mapId: string, itemId: string) => JSON.stringify([mapId, itemId]);
        for (const id of Object.keys(prev.maps)) {
          if (has(next.maps, id)) continue;
          sql.exec("DELETE FROM entities WHERE kind = 'map' AND id = ?", id);
          for (const itemId of Object.keys(prev.maps[id].items)) sql.exec("DELETE FROM entities WHERE kind = 'mapitem' AND id = ?", itemKey(id, itemId));
        }
        for (const [id, map] of Object.entries(next.maps)) {
          const old = has(prev.maps, id) ? prev.maps[id] : undefined;
          if (old === map) continue;
          const { items, ...row } = map;
          sql.exec("INSERT OR REPLACE INTO entities (kind, id, json) VALUES ('map', ?, ?)", id, JSON.stringify(row));
          const before = old?.items ?? {};
          for (const itemId of Object.keys(before)) if (!has(items, itemId)) sql.exec("DELETE FROM entities WHERE kind = 'mapitem' AND id = ?", itemKey(id, itemId));
          for (const [itemId, item] of Object.entries(items)) {
            if (!has(before, itemId) || before[itemId] !== item) {
              sql.exec("INSERT OR REPLACE INTO entities (kind, id, json) VALUES ('mapitem', ?, ?)", itemKey(id, itemId), JSON.stringify(item));
            }
          }
        }
      }
      sync("region", prev.regions, next.regions);
      sync("notice", prev.notices, next.notices);
      sync("proposal", prev.proposals, next.proposals);
      sync("decision", prev.decisions, next.decisions);
      sync("ledger", prev.ledger, next.ledger);
      for (const e of entries) sql.exec("INSERT INTO entities (kind, id, json) VALUES ('history', ?, ?)", String(e.id), JSON.stringify(e));
      for (const e of evicted) sql.exec("DELETE FROM entities WHERE kind = 'history' AND id = ?", String(e.id));
    });
    this.board = next;
    return entries;
  }

  /** Sockets that have said hello and are still open, optionally leaving one out. */
  private live(except?: WebSocket): WebSocket[] {
    return this.ctx.getWebSockets().filter((s) => {
      if (s === except || s.readyState !== WebSocket.OPEN) return false;
      const att = s.deserializeAttachment() as Attachment | null;
      return att !== null && att.memberId !== null;
    });
  }

  private online(except?: WebSocket): MemberId[] {
    return [...new Set(this.live(except).map((s) => (s.deserializeAttachment() as Attachment).memberId!))];
  }

  private send(ws: WebSocket, msg: ServerMessage): void {
    ws.send(JSON.stringify(msg));
  }

  private broadcast(msg: ServerMessage, except?: WebSocket): void {
    const text = JSON.stringify(msg);
    for (const s of this.live(except)) {
      try {
        s.send(text);
      } catch {
        // A socket that died mid-broadcast must not stop delivery to the rest.
      }
    }
  }
}
