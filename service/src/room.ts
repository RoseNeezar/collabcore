import { DurableObject } from "cloudflare:workers";
import { applyOp, type Board, type ClientMessage, type Member, type MemberId, type Op, type ServerMessage } from "../../src/shared/board";
import { hashSecret, hashesMatch } from "./secret";

const MAX_MESSAGE_BYTES = 256 * 1024;

type Attachment = { memberId: MemberId };
type Kind = "member" | "card" | "wire";
type Env = Record<string, never>;

// Storage layout (SQLite-backed Durable Object):
//   meta(key, value)               id, name, secretHash (SHA-256 hex; the secret itself is never stored)
//   entities(kind, id, json)       one row per member, card and wire
// One row per entity keeps every value far below the per-row cap, and an op rewrites only the rows it changed.

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isId = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 200 && v !== "__proto__";
const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

function parseMember(v: unknown): Member | null {
  if (!isObject(v) || !isId(v.id) || typeof v.name !== "string" || typeof v.color !== "string") return null;
  return { id: v.id, name: v.name, color: v.color };
}

function parseOp(v: unknown): Op | null {
  if (!isObject(v)) return null;
  switch (v.op) {
    case "board.rename":
      return typeof v.name === "string" && v.name.length <= 200 ? (v as Op) : null;
    case "member.put": {
      const member = parseMember(v.member);
      return member ? { op: "member.put", member } : null;
    }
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
    default:
      return null;
  }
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
  if (raw.t === "hello") {
    const member = parseMember(raw.member);
    return member ? { t: "hello", member } : "invalid member";
  }
  if (raw.t === "op") return parseOp(raw.op) ? { t: "op", op: raw.op as Op } : "unknown or invalid op";
  return "unknown message type";
}

export class BoardRoom extends DurableObject<Env> {
  /** Null until POST /rooms has created this room. Rebuilt from storage whenever the object wakes. */
  private board: Board | null;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.storage.sql.exec(`
      CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS entities (kind TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY (kind, id));
    `);
    this.board = this.load();
  }

  private load(): Board | null {
    const sql = this.ctx.storage.sql;
    const meta = new Map(sql.exec<{ key: string; value: string }>("SELECT key, value FROM meta").toArray().map((r) => [r.key, r.value]));
    const id = meta.get("id");
    const name = meta.get("name");
    if (id === undefined || name === undefined || !meta.has("secretHash")) return null;
    const board: Board = { id, name, members: {}, cards: {}, wires: {} };
    for (const row of sql.exec<{ kind: Kind; id: string; json: string }>("SELECT kind, id, json FROM entities").toArray()) {
      const value = JSON.parse(row.json);
      if (row.kind === "member") board.members[row.id] = value;
      else if (row.kind === "card") board.cards[row.id] = value;
      else board.wires[row.id] = value;
    }
    return board;
  }

  /** Called by the Worker when a room is created. */
  create(id: string, name: string, secretHash: string): void {
    if (this.board) throw new Error("room already exists");
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      sql.exec("INSERT INTO meta (key, value) VALUES ('id', ?), ('name', ?), ('secretHash', ?)", id, name, secretHash);
    });
    this.board = { id, name, members: {}, cards: {}, wires: {} };
  }

  async fetch(request: Request): Promise<Response> {
    if (!this.board) return new Response("room not found", { status: 404 });
    const secret = new URL(request.url).searchParams.get("secret") ?? "";
    const stored = this.ctx.storage.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = 'secretHash'").one().value;
    if (!hashesMatch(await hashSecret(secret), stored)) return new Response("forbidden", { status: 403 });
    if (request.headers.get("Upgrade") !== "websocket") return new Response("expected a WebSocket upgrade", { status: 426 });
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server);
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    try {
      if (typeof message !== "string") return void ws.close(4400, "text frames only");
      if (new TextEncoder().encode(message).byteLength > MAX_MESSAGE_BYTES) return void ws.close(4413, "message too large");
      const msg = parseClientMessage(message);
      if (typeof msg === "string") return void ws.close(4400, msg);
      const joined = ws.deserializeAttachment() as Attachment | null;
      if (msg.t === "hello") {
        if (joined) return void ws.close(4400, "already said hello");
        this.apply({ op: "member.put", member: msg.member });
        ws.serializeAttachment({ memberId: msg.member.id } satisfies Attachment);
        this.send(ws, { t: "snapshot", board: this.board!, online: this.online() });
        this.broadcast({ t: "op", op: { op: "member.put", member: msg.member }, by: msg.member.id }, ws);
        this.broadcast({ t: "presence", online: this.online() });
      } else {
        if (!joined) return void ws.close(4401, "send hello first");
        this.apply(msg.op);
        this.broadcast({ t: "op", op: msg.op, by: joined.memberId });
      }
    } catch (err) {
      console.error("room error", err);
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
    if (ws.deserializeAttachment()) this.broadcast({ t: "presence", online: this.online(ws) }, ws);
  }

  /** Persist first, then update memory. */
  private apply(op: Op): void {
    const prev = this.board!;
    const next = applyOp(prev, op);
    if (next === prev) return;
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      if (next.name !== prev.name) sql.exec("UPDATE meta SET value = ? WHERE key = 'name'", next.name);
      const sync = (kind: Kind, before: Record<string, unknown>, after: Record<string, unknown>) => {
        for (const id of Object.keys(before)) if (!(id in after)) sql.exec("DELETE FROM entities WHERE kind = ? AND id = ?", kind, id);
        for (const [id, value] of Object.entries(after)) {
          if (before[id] !== value) sql.exec("INSERT OR REPLACE INTO entities (kind, id, json) VALUES (?, ?, ?)", kind, id, JSON.stringify(value));
        }
      };
      sync("member", prev.members, next.members);
      sync("card", prev.cards, next.cards);
      sync("wire", prev.wires, next.wires);
    });
    this.board = next;
  }

  /** Sockets that have said hello and are still open, optionally leaving one out. */
  private live(except?: WebSocket): WebSocket[] {
    return this.ctx.getWebSockets().filter((s) => s !== except && s.readyState === WebSocket.OPEN && s.deserializeAttachment());
  }

  private online(except?: WebSocket): MemberId[] {
    return [...new Set(this.live(except).map((s) => (s.deserializeAttachment() as Attachment).memberId))];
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
