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
  OAUTH_GITHUB_CLIENT_ID?: string;
  OAUTH_GITHUB_CLIENT_SECRET?: string;
  OAUTH_GITHUB_TOKEN_URL?: string;
  OAUTH_GOOGLE_DRIVE_CLIENT_ID?: string;
  OAUTH_GOOGLE_DRIVE_CLIENT_SECRET?: string;
  OAUTH_GOOGLE_DRIVE_TOKEN_URL?: string;
  OAUTH_SLACK_CLIENT_ID?: string;
  OAUTH_SLACK_CLIENT_SECRET?: string;
  OAUTH_SLACK_TOKEN_URL?: string;
}

type OAuthSource = "github" | "google-drive" | "slack";

interface OAuthProviderConfig {
  tokenUrl: string;
  expectedClientId?: string;
  clientSecret?: string;
  requireSecret: boolean;
}

const LOOPBACK_CALLBACK = /^http:\/\/(127\.0\.0\.1|localhost):\d{1,5}\/callback$/;
const PKCE_VERIFIER = /^[A-Za-z0-9._~-]{43,128}$/;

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

function oauthProviderConfig(source: unknown, env: Env): { source: OAuthSource; config: OAuthProviderConfig } | null {
  if (source === "github") {
    return {
      source,
      config: {
        tokenUrl: env.OAUTH_GITHUB_TOKEN_URL?.trim() || "https://github.com/login/oauth/access_token",
        expectedClientId: env.OAUTH_GITHUB_CLIENT_ID?.trim() || undefined,
        clientSecret: env.OAUTH_GITHUB_CLIENT_SECRET?.trim() || undefined,
        requireSecret: true,
      },
    };
  }
  if (source === "google-drive") {
    return {
      source,
      config: {
        tokenUrl: env.OAUTH_GOOGLE_DRIVE_TOKEN_URL?.trim() || "https://oauth2.googleapis.com/token",
        expectedClientId: env.OAUTH_GOOGLE_DRIVE_CLIENT_ID?.trim() || undefined,
        clientSecret: env.OAUTH_GOOGLE_DRIVE_CLIENT_SECRET?.trim() || undefined,
        requireSecret: true,
      },
    };
  }
  if (source === "slack") {
    return {
      source,
      config: {
        tokenUrl: env.OAUTH_SLACK_TOKEN_URL?.trim() || "https://slack.com/api/oauth.v2.user.access",
        expectedClientId: env.OAUTH_SLACK_CLIENT_ID?.trim() || undefined,
        clientSecret: env.OAUTH_SLACK_CLIENT_SECRET?.trim() || undefined,
        requireSecret: false,
      },
    };
  }
  return null;
}

function nonEmptyString(v: unknown, maxLen: number): string | null {
  if (typeof v !== "string") return null;
  const s = v.trim();
  if (!s || s.length > maxLen) return null;
  return s;
}

async function exchangeOAuthToken(request: Request, env: Env): Promise<Response> {
  if (env.CREATE_ROOM_LIMITER) {
    const { success } = await env.CREATE_ROOM_LIMITER.limit({ key: `oauth:${clientAddress(request)}` });
    if (!success) {
      logEvent("warn", "oauth_token_rate_limited", { status: 429 });
      return reply(request, JSON.stringify({ error: "rate_limited" }), 429, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
        "Retry-After": "60",
      });
    }
  }
  const rawBytes = await readBodyBounded(request, MAX_BODY_BYTES);
  if (rawBytes === "empty") {
    return reply(request, JSON.stringify({ error: "invalid_request" }), 400, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }
  if (rawBytes === "too_large") {
    return reply(request, JSON.stringify({ error: "request_too_large" }), 413, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }
  let body: Record<string, unknown>;
  try {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(rawBytes));
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return reply(request, JSON.stringify({ error: "invalid_request" }), 400, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
      });
    }
    body = parsed as Record<string, unknown>;
  } catch {
    return reply(request, JSON.stringify({ error: "invalid_request" }), 400, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  const provider = oauthProviderConfig(body.source, env);
  if (!provider) {
    return reply(request, JSON.stringify({ error: "unsupported_source" }), 400, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }
  const { source, config } = provider;

  const grantType = body.grant_type;
  if (grantType !== "authorization_code" && grantType !== "refresh_token") {
    return reply(request, JSON.stringify({ error: "unsupported_grant_type" }), 400, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  const clientId = nonEmptyString(body.client_id, 256);
  if (!clientId) {
    return reply(request, JSON.stringify({ error: "invalid_client" }), 400, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }
  if (config.expectedClientId && clientId !== config.expectedClientId) {
    logEvent("warn", "oauth_client_mismatch", { source, status: 403 });
    return reply(request, JSON.stringify({ error: "invalid_client" }), 403, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  if (config.requireSecret && !config.clientSecret) {
    logEvent("warn", "oauth_not_configured", { source, status: 503 });
    return reply(request, JSON.stringify({ error: "oauth_not_configured" }), 503, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  const form = new URLSearchParams();
  form.set("grant_type", grantType);
  form.set("client_id", clientId);
  if (config.clientSecret) {
    form.set("client_secret", config.clientSecret);
  }

  if (grantType === "authorization_code") {
    const code = nonEmptyString(body.code, 2048);
    const redirectUri = nonEmptyString(body.redirect_uri, 256);
    const codeVerifier = nonEmptyString(body.code_verifier, 128);
    if (!code || !redirectUri || !LOOPBACK_CALLBACK.test(redirectUri) || !codeVerifier || !PKCE_VERIFIER.test(codeVerifier)) {
      return reply(request, JSON.stringify({ error: "invalid_request" }), 400, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
      });
    }
    form.set("code", code);
    form.set("redirect_uri", redirectUri);
    form.set("code_verifier", codeVerifier);
  } else {
    const refreshToken = nonEmptyString(body.refresh_token, 4096);
    if (!refreshToken) {
      return reply(request, JSON.stringify({ error: "invalid_request" }), 400, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
      });
    }
    form.set("refresh_token", refreshToken);
  }

  let upstream: Response;
  try {
    upstream = await fetch(config.tokenUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/x-www-form-urlencoded",
        Accept: "application/json",
        "User-Agent": "CollabCore-OAuth/0.2",
      },
      body: form.toString(),
    });
  } catch {
    logEvent("warn", "oauth_upstream_unreachable", { source, status: 502 });
    return reply(request, JSON.stringify({ error: "upstream_unreachable" }), 502, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  const text = await upstream.text();
  try {
    JSON.parse(text);
  } catch {
    logEvent("warn", "oauth_upstream_invalid_json", { source, status: 502 });
    return reply(request, JSON.stringify({ error: "upstream_invalid_response" }), 502, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
  }

  if (upstream.status >= 400) {
    logEvent("warn", "oauth_token_exchange_failed", { source, grantType, status: upstream.status });
  }
  return reply(request, text, upstream.status, {
    "Content-Type": "application/json",
    "Cache-Control": "no-store",
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method === "OPTIONS") return reply(request, null, corsHeaders(request) ? 204 : 403);
    if (url.pathname === "/health") return reply(request, "ok");
    if (url.pathname === "/rooms" && request.method === "POST") return createRoom(request, env);
    if (url.pathname === "/oauth/token" && request.method === "POST") return exchangeOAuthToken(request, env);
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
