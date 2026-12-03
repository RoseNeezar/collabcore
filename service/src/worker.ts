import type { BoardRoom } from "./room";
import { hashSecret, randomToken } from "./secret";

export { BoardRoom } from "./room";

export interface Env {
  ROOMS: DurableObjectNamespace<BoardRoom>;
}

const ORIGIN = /^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?$/;
const WS_ROUTE = /^\/rooms\/([A-Za-z0-9_-]{1,64})\/ws$/;
const MAX_BODY_BYTES = 4096;

function corsHeaders(request: Request): Record<string, string> | null {
  const origin = request.headers.get("Origin");
  if (!origin || !ORIGIN.test(origin)) return null;
  return {
    "Access-Control-Allow-Origin": origin,
    "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
    "Access-Control-Max-Age": "600",
    Vary: "Origin",
  };
}

function reply(request: Request, body: BodyInit | null, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(body, { status, headers: { ...headers, ...corsHeaders(request) } });
}

async function createRoom(request: Request, env: Env): Promise<Response> {
  const text = await request.text();
  let name: unknown;
  try {
    name = (JSON.parse(text) as { name?: unknown } | null)?.name;
  } catch {
    return reply(request, "body must be JSON", 400);
  }
  if (text.length > MAX_BODY_BYTES || typeof name !== "string" || !name.trim() || name.length > 200) {
    return reply(request, "body must be {name: string}", 400);
  }
  const id = randomToken(12);
  const secret = randomToken(32);
  await env.ROOMS.getByName(id).create(id, name, await hashSecret(secret));
  return reply(request, JSON.stringify({ id, secret, name }), 200, { "Content-Type": "application/json" });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method === "OPTIONS") return reply(request, null, corsHeaders(request) ? 204 : 403);
    if (url.pathname === "/health") return reply(request, "ok");
    if (url.pathname === "/rooms" && request.method === "POST") return createRoom(request, env);
    const ws = WS_ROUTE.exec(url.pathname);
    if (ws && request.method === "GET") return env.ROOMS.getByName(ws[1]).fetch(request);
    return reply(request, "not found", 404);
  },
};
