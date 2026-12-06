import type { DirectLookup, SharingMode } from "../../src/shared/board";
import {
  ENCRYPTION_OVERHEAD_BYTES,
  SERVICE_VERSION,
  logEvent,
  parseDirectLookup,
  type BoardRoom,
} from "./room";
import { hashSecret, randomToken } from "./secret";

export { BoardRoom } from "./room";

export interface RateLimiter {
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

export interface Env {
  ROOMS: DurableObjectNamespace<BoardRoom>;
  CONTENT_BUCKET: R2Bucket;
  CREATE_ROOM_LIMITER?: RateLimiter;
  MIN_PROTOCOL_VERSION?: string;
}

const ORIGIN = /^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?$/;
const WS_ROUTE = /^\/rooms\/([A-Za-z0-9_-]{1,64})\/ws$/;
const CONTENT_ROUTE = /^\/rooms\/([A-Za-z0-9_-]{1,64})\/content\/([A-Za-z0-9_-]{1,128})$/;
const SECRET = /^[A-Za-z0-9_-]{43}$/;
const MAX_BODY_BYTES = 4096;
const charLen = (s: string): number => {
  let n = 0;
  for (const _ of s) n++;
  return n;
};

function corsHeaders(request: Request): Record<string, string> | null {
  const origin = request.headers.get("Origin");
  if (!origin || !ORIGIN.test(origin)) return null;
  return {
    "Access-Control-Allow-Origin": origin,
    "Access-Control-Allow-Methods": "GET, POST, PUT, DELETE, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type, Authorization, X-Member-Id",
    "Access-Control-Max-Age": "600",
    Vary: "Origin",
  };
}

function reply(request: Request, body: BodyInit | null, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(body, {
    status,
    headers: { "X-CollabCore-Service": SERVICE_VERSION, ...headers, ...corsHeaders(request) },
  });
}

function isSharingMode(v: unknown): v is SharingMode {
  return v === "none" || v === "direct" || v === "stored";
}

function clientAddress(request: Request): string {
  const cfIp = request.headers.get("CF-Connecting-IP")?.trim();
  if (cfIp) return cfIp;
  const xff = request.headers.get("X-Forwarded-For")?.split(",")[0]?.trim();
  if (xff) return xff;
  return "local";
}

/** Reads the request body from the real stream, aborting immediately if total bytes exceed `maxBytes`. */
async function readBodyBounded(request: Request, maxBytes: number): Promise<Uint8Array | "empty" | "too_large"> {
  if (!request.body) return "empty";
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        try {
          await reader.cancel();
        } catch {}
        return "too_large";
      }
      chunks.push(value);
    }
  } finally {
    try {
      reader.releaseLock();
    } catch {}
  }
  if (total === 0) return "empty";
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out;
}

async function createRoom(request: Request, env: Env): Promise<Response> {
  if (env.CREATE_ROOM_LIMITER) {
    const { success } = await env.CREATE_ROOM_LIMITER.limit({ key: `create:${clientAddress(request)}` });
    if (!success) {
      logEvent("warn", "create_room_rate_limited", { status: 429 });
      return reply(request, "too many boards created, try again in a minute", 429, { "Retry-After": "60" });
    }
  }
  const rawBytes = await readBodyBounded(request, MAX_BODY_BYTES);
  if (rawBytes === "empty") return reply(request, "body must be JSON", 400);
  if (rawBytes === "too_large") return reply(request, "body too large", 413);
  const text = new TextDecoder().decode(rawBytes);
  let parsed: { name?: unknown; sharingMode?: unknown; directLookup?: unknown } | null;
  try {
    parsed = JSON.parse(text) as { name?: unknown; sharingMode?: unknown; directLookup?: unknown } | null;
  } catch {
    return reply(request, "body must be JSON", 400);
  }
  const name = parsed?.name;
  const rawMode = parsed?.sharingMode;
  if (rawMode !== undefined && !isSharingMode(rawMode)) {
    return reply(request, "invalid sharingMode", 400);
  }
  const sharingMode: SharingMode = rawMode ?? "none";
  let directLookup: DirectLookup | undefined;
  if (parsed?.directLookup !== undefined) {
    if (sharingMode !== "direct") {
      return reply(request, "directLookup requires direct sharingMode", 400);
    }
    const validLookup = parseDirectLookup(parsed.directLookup);
    if (!validLookup) {
      return reply(request, "invalid directLookup", 400);
    }
    directLookup = validLookup;
  }
  if (typeof name !== "string" || !name.trim() || charLen(name) > 200) {
    return reply(request, "body must be {name: string}", 400);
  }
  const id = randomToken(12);
  const secret = randomToken(32);
  await env.ROOMS.getByName(id).create(id, name, await hashSecret(secret), sharingMode, directLookup);
  return reply(
    request,
    JSON.stringify({ id, secret, name, sharingMode, ...(directLookup ? { directLookup } : {}) }),
    200,
    { "Content-Type": "application/json" },
  );
}

function bearerSecret(request: Request): string | null {
  const auth = request.headers.get("Authorization") ?? "";
  if (!auth.startsWith("Bearer ")) return null;
  const token = auth.slice("Bearer ".length);
  return SECRET.test(token) ? token : null;
}

async function handleContent(request: Request, env: Env, roomId: string, itemId: string): Promise<Response> {
  const action = request.method === "PUT" ? "put" : request.method === "GET" ? "get" : request.method === "DELETE" ? "delete" : null;
  if (!action) return reply(request, "method not allowed", 405);

  // Check secret shape and member header BEFORE touching the Durable Object or R2.
  const secret = bearerSecret(request);
  const memberId = request.headers.get("X-Member-Id") ?? "";
  if (!secret || !memberId || memberId.length > 128) {
    logEvent("warn", "content_auth_rejected", { roomId, reason: "invalid_headers", status: 403 });
    return reply(request, "forbidden", 403);
  }

  const stub = env.ROOMS.getByName(roomId);
  const auth = await stub.authorizeContent(action, secret, memberId, itemId);
  if (!auth.ok) {
    logEvent("warn", "content_auth_rejected", { roomId, reason: auth.reason, status: auth.status });
    const msg =
      auth.status === 404
        ? "not found"
        : auth.status === 413
          ? "room storage limit reached"
          : "forbidden";
    return reply(request, msg, auth.status);
  }

  const key = `rooms/${roomId}/items/${itemId}`;
  if (action === "put") {
    const contentLength = request.headers.get("Content-Length");
    const itemLimit = auth.maxBytes + ENCRYPTION_OVERHEAD_BYTES;
    const effectiveLimit = Math.min(itemLimit, auth.remainingBytes);
    if (contentLength !== null) {
      const declared = Number(contentLength);
      if (!Number.isFinite(declared) || declared < 1) return reply(request, "empty body", 400);
      if (declared > itemLimit) {
        logEvent("warn", "content_size_rejected", { roomId, reason: "declared_over_item_limit", status: 413 });
        return reply(request, "payload too large", 413);
      }
      if (declared > auth.remainingBytes) {
        logEvent("warn", "content_size_rejected", { roomId, reason: "declared_over_room_quota", status: 413 });
        return reply(request, "room storage limit reached", 413);
      }
    }
    const body = await readBodyBounded(request, effectiveLimit);
    if (body === "empty") return reply(request, "empty body", 400);
    if (body === "too_large") {
      const reason = effectiveLimit < itemLimit ? "stream_over_room_quota" : "stream_over_item_limit";
      logEvent("warn", "content_size_rejected", { roomId, reason, status: 413 });
      return reply(request, effectiveLimit < itemLimit ? "room storage limit reached" : "payload too large", 413);
    }
    const recorded = await stub.recordUpload(itemId, body.byteLength);
    if (!recorded.ok) {
      logEvent("warn", "content_quota_rejected", { roomId, reason: recorded.reason, status: recorded.status });
      return reply(request, recorded.status === 404 ? "not found" : "room storage limit reached", recorded.status);
    }
    try {
      await env.CONTENT_BUCKET.put(key, body);
    } catch {
      logEvent("error", "r2_put_failed", { roomId, status: 502 });
      try {
        await env.CONTENT_BUCKET.delete(key);
      } catch {}
      await stub.clearUpload(itemId);
      return reply(request, "storage error", 502);
    }
    return reply(request, null, 204);
  }
  if (action === "get") {
    const obj = await env.CONTENT_BUCKET.get(key);
    if (!obj) return reply(request, "not found", 404);
    return reply(request, obj.body, 200, { "Content-Type": "application/octet-stream" });
  }
  await env.CONTENT_BUCKET.delete(key);
  await stub.clearUpload(itemId);
  return reply(request, null, 204);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method === "OPTIONS") return reply(request, null, corsHeaders(request) ? 204 : 403);
    if (url.pathname === "/health") return reply(request, "ok");
    if (url.pathname === "/rooms" && request.method === "POST") return createRoom(request, env);
    const ws = WS_ROUTE.exec(url.pathname);
    if (ws && request.method === "GET") {
      const roomId = ws[1];
      if (url.searchParams.has("secret")) {
        logEvent("warn", "ws_secret_in_url_rejected", { roomId, reason: "secret_in_query", status: 403 });
        return reply(request, "forbidden", 403);
      }
      if (!bearerSecret(request)) {
        logEvent("warn", "ws_auth_rejected", { roomId, reason: "missing_bearer", status: 403 });
        return reply(request, "forbidden", 403);
      }
      return env.ROOMS.getByName(roomId).fetch(request);
    }
    const content = CONTENT_ROUTE.exec(url.pathname);
    if (content) {
      return handleContent(request, env, content[1], content[2]);
    }
    return reply(request, "not found", 404);
  },
};
