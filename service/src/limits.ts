// Single configuration place for hosted free allowance, idle cleanup timings,
// and the seam where a future paid tier raises limits.

export type PlanTier = "free" | "pro";

export interface PlanLimits {
  tier: PlanTier;
  /** Boards using "Stored, encrypted" content sharing (uses hosted R2 storage). */
  maxStoredBoards: number;
  /** Boards using "Not shared" or "Direct between teammates" (metadata + ephemeral signaling only). */
  maxDirectBoards: number;
  /** Total encrypted R2 storage across all active stored boards owned by one account. */
  maxAccountStorageBytes: number;
  /** Per-room R2 storage cap (never higher than maxAccountStorageBytes). */
  maxRoomStorageBytes: number;
  /** Seconds of inactivity before members see an in-app expiry warning banner. */
  idleWarnSeconds: number;
  /** Seconds of inactivity before an abandoned board and its stored files are removed. */
  idleExpireSeconds: number;
}

const DAY_SECONDS = 24 * 60 * 60;
const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

/** Default limits per plan tier. Keep all hosted allowance numbers here. */
export const PLAN_LIMITS: Record<PlanTier, PlanLimits> = {
  free: {
    tier: "free",
    maxStoredBoards: 3,
    maxDirectBoards: 15,
    maxAccountStorageBytes: 250 * MIB,
    maxRoomStorageBytes: 100 * MIB,
    idleWarnSeconds: 23 * DAY_SECONDS,
    idleExpireSeconds: 30 * DAY_SECONDS,
  },
  // Paid-tier seam: no billing or checkout system is wired yet.
  // A future billing integration only needs to resolve "pro" in resolvePlanLimits().
  pro: {
    tier: "pro",
    maxStoredBoards: 25,
    maxDirectBoards: 100,
    maxAccountStorageBytes: 5 * GIB,
    maxRoomStorageBytes: 500 * MIB,
    idleWarnSeconds: 170 * DAY_SECONDS,
    idleExpireSeconds: 180 * DAY_SECONDS,
  },
};

export interface LimitsEnv {
  AUTH_MODE?: string;
  LIMITS_ENABLED?: string;
  STORED_MODE_ENABLED?: string;
  IDLE_CLEANUP_ENABLED?: string;
  LIMIT_FREE_STORED_BOARDS?: string;
  LIMIT_FREE_DIRECT_BOARDS?: string;
  LIMIT_FREE_STORAGE_BYTES?: string;
  LIMIT_ROOM_STORAGE_BYTES?: string;
  IDLE_WARN_SECONDS?: string;
  IDLE_EXPIRE_SECONDS?: string;
}

export function isTruthyFlag(v: string | undefined): boolean {
  if (!v) return false;
  const s = v.trim().toLowerCase();
  return s === "true" || s === "1" || s === "yes" || s === "on";
}

export function limitsEnabled(env: LimitsEnv): boolean {
  return isTruthyFlag(env.LIMITS_ENABLED);
}

/** Stored (encrypted, kept in the room) sharing is off unless the room sets STORED_MODE_ENABLED="true". Existing stored boards keep working either way. */
export function storedModeEnabled(env: LimitsEnv): boolean {
  return env.STORED_MODE_ENABLED?.trim().toLowerCase() === "true";
}

export function idleCleanupEnabled(env: LimitsEnv): boolean {
  return isTruthyFlag(env.IDLE_CLEANUP_ENABLED);
}

function parsePositiveInt(raw: string | undefined, fallback: number): number {
  if (!raw) return fallback;
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 ? n : fallback;
}

/**
 * Single seam for resolving an account's active plan and limits.
 *
 * Today: reads `PLAN_LIMITS.free` (or an account's stored `tierOverride` / `limitsOverride`)
 * and applies any operator env overrides.
 * Future paid tier: plug a billing/entitlement lookup right here to return `tier = "pro"`.
 */
export function resolvePlanLimits(
  env: LimitsEnv,
  _accountId?: string,
  tierOverride?: PlanTier,
  limitsOverride?: Partial<PlanLimits>,
): PlanLimits {
  const tier: PlanTier = tierOverride === "pro" ? "pro" : "free";
  const base = PLAN_LIMITS[tier];

  const maxStoredBoards =
    limitsOverride?.maxStoredBoards ??
    (tier === "free" ? parsePositiveInt(env.LIMIT_FREE_STORED_BOARDS, base.maxStoredBoards) : base.maxStoredBoards);
  const maxDirectBoards =
    limitsOverride?.maxDirectBoards ??
    (tier === "free" ? parsePositiveInt(env.LIMIT_FREE_DIRECT_BOARDS, base.maxDirectBoards) : base.maxDirectBoards);
  const maxAccountStorageBytes =
    limitsOverride?.maxAccountStorageBytes ??
    (tier === "free" ? parsePositiveInt(env.LIMIT_FREE_STORAGE_BYTES, base.maxAccountStorageBytes) : base.maxAccountStorageBytes);
  const rawRoomCap =
    limitsOverride?.maxRoomStorageBytes ??
    parsePositiveInt(env.LIMIT_ROOM_STORAGE_BYTES, base.maxRoomStorageBytes);
  const maxRoomStorageBytes = Math.min(rawRoomCap, maxAccountStorageBytes);

  const idleExpireSeconds =
    limitsOverride?.idleExpireSeconds ??
    parsePositiveInt(env.IDLE_EXPIRE_SECONDS, base.idleExpireSeconds);
  const rawWarn =
    limitsOverride?.idleWarnSeconds ??
    parsePositiveInt(env.IDLE_WARN_SECONDS, base.idleWarnSeconds);
  const idleWarnSeconds = Math.min(rawWarn, Math.max(1, idleExpireSeconds - 1));

  return {
    tier,
    maxStoredBoards,
    maxDirectBoards,
    maxAccountStorageBytes,
    maxRoomStorageBytes,
    idleWarnSeconds,
    idleExpireSeconds,
  };
}

export function formatBytesPlain(bytes: number): string {
  if (bytes >= GIB) {
    const gb = bytes / GIB;
    return Number.isInteger(gb) ? `${gb} GB` : `${gb.toFixed(1)} GB`;
  }
  if (bytes >= MIB) {
    const mb = bytes / MIB;
    return Number.isInteger(mb) ? `${mb} MB` : `${mb.toFixed(1)} MB`;
  }
  if (bytes >= 1024) {
    return `${Math.round(bytes / 1024)} KB`;
  }
  return `${bytes} B`;
}
