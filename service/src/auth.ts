import { idleCleanupEnabled, limitsEnabled, resolvePlanLimits, storedModeEnabled, type LimitsEnv } from "./limits";
import { randomToken } from "./secret";

export interface AuthEnv extends LimitsEnv {
  AUTH_MODE?: string;
  AUTH_GITHUB_CLIENT_ID?: string;
  AUTH_GITHUB_CLIENT_SECRET?: string;
  AUTH_SESSION_SECRET?: string;
  AUTH_GITHUB_AUTHORIZE_URL?: string;
  AUTH_GITHUB_TOKEN_URL?: string;
  AUTH_GITHUB_USER_URL?: string;
}

export type AuthMode = "off" | "github";

export interface VerifiedAccount {
  id: string;
  login: string;
  name: string;
}

interface SessionPayload {
  v: 1;
  sub: string;
  login: string;
  name: string;
  iat: number;
  exp: number;
}

interface StatePayload {
  redirectUri: string;
  clientState: string;
  nonce: string;
  exp: number;
}

interface ExchangePayload {
  sub: string;
  login: string;
  name: string;
  clientState: string;
  exp: number;
}

const LOOPBACK_CALLBACK = /^http:\/\/(127\.0\.0\.1|localhost):\d{1,5}\/callback$/;
const CLIENT_STATE_RE = /^[A-Za-z0-9._~-]{16,128}$/;
const STATE_TTL_MS = 10 * 60 * 1000;
const EXCHANGE_TTL_MS = 60 * 1000;
const SESSION_TTL_MS = 30 * 24 * 60 * 60 * 1000;
const MAX_DISPLAY_NAME = 60;

export function authMode(env: AuthEnv): AuthMode {
  return (env.AUTH_MODE ?? "off").trim().toLowerCase() === "github" ? "github" : "off";
}

export function authRequired(env: AuthEnv): boolean {
  return authMode(env) === "github";
}

export function authConfigured(env: AuthEnv): boolean {
  if (!authRequired(env)) return true;
  return Boolean(
    env.AUTH_GITHUB_CLIENT_ID?.trim() &&
      env.AUTH_GITHUB_CLIENT_SECRET?.trim() &&
      env.AUTH_SESSION_SECRET?.trim(),
  );
}

export function publicServiceConfig(env: AuthEnv, serviceVersion: string) {
  const mode = authMode(env);
  const limits = resolvePlanLimits(env);
  return {
    serviceVersion: Number(serviceVersion) || 2,
    authRequired: mode === "github",
    authProvider: mode === "github" ? "github" : "none",
    authConfigured: authConfigured(env),
    limitsEnabled: limitsEnabled(env),
    storedModeEnabled: storedModeEnabled(env),
    idleCleanupEnabled: idleCleanupEnabled(env),
    limits: {
      tier: limits.tier,
      maxStoredBoards: limits.maxStoredBoards,
      maxDirectBoards: limits.maxDirectBoards,
      maxAccountStorageBytes: limits.maxAccountStorageBytes,
      maxRoomStorageBytes: limits.maxRoomStorageBytes,
      idleWarnSeconds: limits.idleWarnSeconds,
      idleExpireSeconds: limits.idleExpireSeconds,
    },
  };
}

function toBase64Url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(str: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]+$/.test(str)) return null;
  const pad = str.length % 4 === 0 ? "" : "=".repeat(4 - (str.length % 4));
  try {
    const raw = atob(str.replace(/-/g, "+").replace(/_/g, "/") + pad);
    const out = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

async function importHmacKey(secret: string): Promise<CryptoKey> {
  return crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"],
  );
}

async function signPayload(prefix: string, payload: object, secret: string): Promise<string> {
  const body = toBase64Url(new TextEncoder().encode(JSON.stringify(payload)));
  const data = `${prefix}.${body}`;
  const key = await importHmacKey(secret);
  const sig = new Uint8Array(await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(data)));
  return `${data}.${toBase64Url(sig)}`;
}

async function verifyPayload<T>(prefix: string, token: string, secret: string): Promise<T | null> {
  if (!token || token.length > 4096) return null;
  const parts = token.split(".");
  if (parts.length !== 3 || parts[0] !== prefix) return null;
  const sig = fromBase64Url(parts[2]);
  if (!sig) return null;
  const key = await importHmacKey(secret);
  const ok = await crypto.subtle.verify("HMAC", key, sig, new TextEncoder().encode(`${parts[0]}.${parts[1]}`));
  if (!ok) return null;
  const raw = fromBase64Url(parts[1]);
  if (!raw) return null;
  try {
    return JSON.parse(new TextDecoder().decode(raw)) as T;
  } catch {
    return null;
  }
}

function clampName(raw: string): string {
  const trimmed = raw.trim().replace(/[\r\n\t]+/g, " ");
  const chars = [...trimmed];
  return chars.slice(0, MAX_DISPLAY_NAME).join("").trim();
}

export async function mintSessionToken(account: VerifiedAccount, env: AuthEnv): Promise<{ token: string; expiresAt: number }> {
  const secret = env.AUTH_SESSION_SECRET?.trim();
  if (!secret) throw new Error("AUTH_SESSION_SECRET not configured");
  const now = Date.now();
  const exp = now + SESSION_TTL_MS;
  const payload: SessionPayload = {
    v: 1,
    sub: account.id,
    login: account.login,
    name: account.name,
    iat: now,
    exp,
  };
  return { token: await signPayload("cc1", payload, secret), expiresAt: exp };
}

export async function verifySessionToken(token: string | null | undefined, env: AuthEnv): Promise<VerifiedAccount | null> {
  if (!token) return null;
  const secret = env.AUTH_SESSION_SECRET?.trim();
  if (!secret) return null;
  const payload = await verifyPayload<SessionPayload>("cc1", token, secret);
  if (!payload || payload.v !== 1) return null;
  if (typeof payload.exp !== "number" || Date.now() >= payload.exp) return null;
  if (typeof payload.sub !== "string" || !payload.sub.startsWith("github:") || payload.sub.length > 100) return null;
  if (typeof payload.login !== "string" || !payload.login || payload.login.length > 60) return null;
  if (typeof payload.name !== "string" || !payload.name || payload.name.length > MAX_DISPLAY_NAME) return null;
  return { id: payload.sub, login: payload.login, name: payload.name };
}

export async function verifyAccountBearer(request: Request, env: AuthEnv): Promise<VerifiedAccount | null> {
  const auth = request.headers.get("Authorization") ?? "";
  if (!auth.startsWith("Bearer ")) return null;
  return verifySessionToken(auth.slice("Bearer ".length).trim(), env);
}

export async function startGitHubAuth(request: Request, env: AuthEnv): Promise<{ redirect?: string; error?: { status: number; code: string; message: string } }> {
  if (!authRequired(env)) {
    return { error: { status: 404, code: "auth_disabled", message: "Sign in is turned off on this room." } };
  }
  if (!authConfigured(env)) {
    return { error: { status: 503, code: "auth_not_configured", message: "Sign in is not configured on this room yet." } };
  }
  const url = new URL(request.url);
  const redirectUri = url.searchParams.get("redirect_uri") ?? "";
  const clientState = url.searchParams.get("client_state") ?? "";
  if (!LOOPBACK_CALLBACK.test(redirectUri)) {
    return { error: { status: 400, code: "invalid_redirect_uri", message: "Callback address must be a local app address." } };
  }
  if (!CLIENT_STATE_RE.test(clientState)) {
    return { error: { status: 400, code: "invalid_state", message: "Invalid sign in state." } };
  }
  const signedState = await signPayload(
    "ccs1",
    {
      redirectUri,
      clientState,
      nonce: randomToken(16),
      exp: Date.now() + STATE_TTL_MS,
    } satisfies StatePayload,
    env.AUTH_SESSION_SECRET!.trim(),
  );
  const workerCallback = `${url.origin}/auth/callback`;
  const authorizeBase = env.AUTH_GITHUB_AUTHORIZE_URL?.trim() || "https://github.com/login/oauth/authorize";
  const target = new URL(authorizeBase);
  target.searchParams.set("client_id", env.AUTH_GITHUB_CLIENT_ID!.trim());
  target.searchParams.set("redirect_uri", workerCallback);
  target.searchParams.set("scope", "read:user");
  target.searchParams.set("state", signedState);
  return { redirect: target.toString() };
}

export async function handleGitHubCallback(
  request: Request,
  env: AuthEnv,
): Promise<{ redirect?: string; error?: { status: number; code: string; message: string } }> {
  if (!authConfigured(env)) {
    return { error: { status: 503, code: "auth_not_configured", message: "Sign in is not configured on this room yet." } };
  }
  const url = new URL(request.url);
  const stateParam = url.searchParams.get("state") ?? "";
  const state = await verifyPayload<StatePayload>("ccs1", stateParam, env.AUTH_SESSION_SECRET!.trim());
  if (!state || typeof state.exp !== "number" || Date.now() >= state.exp || !LOOPBACK_CALLBACK.test(state.redirectUri)) {
    return { error: { status: 400, code: "invalid_state", message: "Sign in expired or invalid. Please try again." } };
  }
  const errParam = url.searchParams.get("error");
  if (errParam) {
    const back = new URL(state.redirectUri);
    back.searchParams.set("error", errParam.slice(0, 64));
    back.searchParams.set("state", state.clientState);
    return { redirect: back.toString() };
  }
  const code = url.searchParams.get("code") ?? "";
  if (!code || code.length > 2048) {
    const back = new URL(state.redirectUri);
    back.searchParams.set("error", "missing_code");
    back.searchParams.set("state", state.clientState);
    return { redirect: back.toString() };
  }

  const tokenUrl = env.AUTH_GITHUB_TOKEN_URL?.trim() || "https://github.com/login/oauth/access_token";
  const form = new URLSearchParams({
    client_id: env.AUTH_GITHUB_CLIENT_ID!.trim(),
    client_secret: env.AUTH_GITHUB_CLIENT_SECRET!.trim(),
    code,
    redirect_uri: `${url.origin}/auth/callback`,
  });
  let accessToken: string | null = null;
  try {
    const tokenRes = await fetch(tokenUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/x-www-form-urlencoded",
        Accept: "application/json",
        "User-Agent": "CollabCore-Room",
      },
      body: form.toString(),
    });
    if (!tokenRes.ok) {
      return { redirect: buildErrorRedirect(state, "token_exchange_failed") };
    }
    const tokenJson = (await tokenRes.json()) as { access_token?: unknown };
    if (typeof tokenJson.access_token === "string" && tokenJson.access_token.trim()) {
      accessToken = tokenJson.access_token.trim();
    }
  } catch {
    return { redirect: buildErrorRedirect(state, "upstream_unreachable") };
  }
  if (!accessToken) {
    return { redirect: buildErrorRedirect(state, "no_access_token") };
  }

  const userUrl = env.AUTH_GITHUB_USER_URL?.trim() || "https://api.github.com/user";
  let account: VerifiedAccount | null = null;
  try {
    const userRes = await fetch(userUrl, {
      headers: {
        Authorization: `Bearer ${accessToken}`,
        Accept: "application/vnd.github+json",
        "User-Agent": "CollabCore-Room",
      },
    });
    if (!userRes.ok) {
      return { redirect: buildErrorRedirect(state, "user_lookup_failed") };
    }
    const u = (await userRes.json()) as { id?: unknown; login?: unknown; name?: unknown };
    const idOk = (typeof u.id === "number" && Number.isInteger(u.id) && u.id > 0) || (typeof u.id === "string" && /^[0-9]{1,30}$/.test(u.id));
    if (!idOk || typeof u.login !== "string" || !u.login.trim()) {
      return { redirect: buildErrorRedirect(state, "invalid_user_profile") };
    }
    const login = clampName(u.login);
    const displayName = (typeof u.name === "string" && clampName(u.name)) || login;
    account = { id: `github:${String(u.id)}`, login, name: displayName };
  } catch {
    return { redirect: buildErrorRedirect(state, "user_lookup_unreachable") };
  }

  // Mint a short-lived one-step exchange code bound to clientState so the session token never sits in a browser URL.
  const exchangeCode = await signPayload(
    "ccx1",
    {
      sub: account.id,
      login: account.login,
      name: account.name,
      clientState: state.clientState,
      exp: Date.now() + EXCHANGE_TTL_MS,
    } satisfies ExchangePayload,
    env.AUTH_SESSION_SECRET!.trim(),
  );
  const back = new URL(state.redirectUri);
  back.searchParams.set("code", exchangeCode);
  back.searchParams.set("state", state.clientState);
  return { redirect: back.toString() };
}

function buildErrorRedirect(state: StatePayload, code: string): string {
  const back = new URL(state.redirectUri);
  back.searchParams.set("error", code);
  back.searchParams.set("state", state.clientState);
  return back.toString();
}

export async function verifyExchangeCode(
  code: string,
  clientState: string,
  env: AuthEnv,
): Promise<VerifiedAccount | null> {
  const secret = env.AUTH_SESSION_SECRET?.trim();
  if (!secret || !code || !clientState) return null;
  const payload = await verifyPayload<ExchangePayload>("ccx1", code, secret);
  if (!payload || typeof payload.exp !== "number" || Date.now() >= payload.exp) return null;
  if (payload.clientState !== clientState) return null;
  if (typeof payload.sub !== "string" || !payload.sub.startsWith("github:")) return null;
  if (typeof payload.login !== "string" || !payload.login || typeof payload.name !== "string" || !payload.name) return null;
  return { id: payload.sub, login: payload.login, name: payload.name };
}
