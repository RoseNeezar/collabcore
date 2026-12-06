import { DurableObject } from "cloudflare:workers";
import type { SharingMode } from "../../src/shared/board";
import type { VerifiedAccount } from "./auth";
import { formatBytesPlain, resolvePlanLimits, type LimitsEnv, type PlanLimits, type PlanTier } from "./limits";

export interface AccountUsage {
  storedBoards: number;
  directBoards: number;
  storageBytes: number;
}

export interface AccountBoardRow {
  id: string;
  name: string;
  sharingMode: SharingMode;
  storageBytes: number;
  createdAt: number;
  lastActivityAt: number;
}

export interface AccountSummary {
  account: {
    id: string;
    login: string;
    name: string;
    tier: PlanTier;
  };
  usage: AccountUsage;
  limits: PlanLimits;
  boards: AccountBoardRow[];
}

export type ReserveBoardResult =
  | { ok: true; usage: AccountUsage; limits: PlanLimits }
  | { ok: false; code: "stored_board_limit_reached" | "direct_board_limit_reached"; message: string; used: number; limit: number; tier: PlanTier };

export type ReserveStorageResult =
  | { ok: true; usedBytes: number; limitBytes: number }
  | { ok: false; code: "account_storage_limit_reached"; message: string; usedBytes: number; limitBytes: number; tier: PlanTier };

/**
 * Strongly consistent per-account usage ledger (one SQLite Durable Object per verified account).
 * Serializes board creation, mode upgrades, and cross-board storage reservations without an external database.
 */
export class AccountLedger extends DurableObject<LimitsEnv> {
  private ready = false;

  private ensureSchema(): void {
    if (this.ready) return;
    const sql = this.ctx.storage.sql;
    sql.exec(`
      CREATE TABLE IF NOT EXISTS account_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS boards (
        room_id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        sharing_mode TEXT NOT NULL,
        storage_bytes INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        last_activity_at INTEGER NOT NULL,
        status TEXT NOT NULL DEFAULT 'active'
      );
    `);
    this.ready = true;
  }

  private upsertProfile(account: VerifiedAccount): void {
    const sql = this.ctx.storage.sql;
    const now = String(Date.now());
    sql.exec("INSERT OR REPLACE INTO account_meta (key, value) VALUES ('id', ?), ('login', ?), ('name', ?), ('updatedAt', ?)", account.id, account.login, account.name, now);
    sql.exec("INSERT OR IGNORE INTO account_meta (key, value) VALUES ('createdAt', ?)", now);
  }

  private tierOverride(): PlanTier | undefined {
    const row = this.ctx.storage.sql
      .exec<{ value: string }>("SELECT value FROM account_meta WHERE key = 'tierOverride'")
      .toArray()[0];
    return row?.value === "pro" ? "pro" : row?.value === "free" ? "free" : undefined;
  }

  private limitsFor(accountId?: string): PlanLimits {
    return resolvePlanLimits(this.env, accountId, this.tierOverride());
  }

  private currentUsage(): AccountUsage {
    const sql = this.ctx.storage.sql;
    const rows = sql
      .exec<{ sharing_mode: string; cnt: number; bytes: number | null }>(
        "SELECT sharing_mode, COUNT(*) AS cnt, COALESCE(SUM(storage_bytes), 0) AS bytes FROM boards WHERE status = 'active' GROUP BY sharing_mode",
      )
      .toArray();
    let storedBoards = 0;
    let directBoards = 0;
    let storageBytes = 0;
    for (const r of rows) {
      if (r.sharing_mode === "stored") {
        storedBoards += Number(r.cnt);
        storageBytes += Number(r.bytes ?? 0);
      } else {
        directBoards += Number(r.cnt);
      }
    }
    return { storedBoards, directBoards, storageBytes };
  }

  private activeBoards(): AccountBoardRow[] {
    return this.ctx.storage.sql
      .exec<{
        room_id: string;
        name: string;
        sharing_mode: string;
        storage_bytes: number;
        created_at: number;
        last_activity_at: number;
      }>(
        "SELECT room_id, name, sharing_mode, storage_bytes, created_at, last_activity_at FROM boards WHERE status = 'active' ORDER BY last_activity_at DESC",
      )
      .toArray()
      .map((r) => ({
        id: r.room_id,
        name: r.name,
        sharingMode: r.sharing_mode === "stored" || r.sharing_mode === "direct" ? r.sharing_mode : "none",
        storageBytes: Number(r.storage_bytes),
        createdAt: Number(r.created_at),
        lastActivityAt: Number(r.last_activity_at),
      }));
  }

  getSummary(account: VerifiedAccount): AccountSummary {
    this.ensureSchema();
    this.upsertProfile(account);
    const limits = this.limitsFor(account.id);
    const usage = this.currentUsage();
    return {
      account: { id: account.id, login: account.login, name: account.name, tier: limits.tier },
      usage,
      limits,
      boards: this.activeBoards(),
    };
  }

  reserveBoard(
    account: VerifiedAccount,
    roomId: string,
    name: string,
    sharingMode: SharingMode,
    enforceLimits: boolean,
  ): ReserveBoardResult {
    this.ensureSchema();
    this.upsertProfile(account);
    const limits = this.limitsFor(account.id);
    const usage = this.currentUsage();
    if (enforceLimits) {
      if (sharingMode === "stored") {
        if (usage.storedBoards >= limits.maxStoredBoards) {
          const noun = limits.maxStoredBoards === 1 ? "stored board" : "stored boards";
          return {
            ok: false,
            code: "stored_board_limit_reached",
            used: usage.storedBoards,
            limit: limits.maxStoredBoards,
            tier: limits.tier,
            message: `You reached the free limit of ${limits.maxStoredBoards} ${noun}. Use Direct between teammates for new boards, remove an old board, or switch to your own room.`,
          };
        }
      } else {
        if (usage.directBoards >= limits.maxDirectBoards) {
          const noun = limits.maxDirectBoards === 1 ? "board" : "boards";
          return {
            ok: false,
            code: "direct_board_limit_reached",
            used: usage.directBoards,
            limit: limits.maxDirectBoards,
            tier: limits.tier,
            message: `You reached the free limit of ${limits.maxDirectBoards} ${noun}. Remove an old board or switch to your own room.`,
          };
        }
      }
    }
    const now = Date.now();
    this.ctx.storage.sql.exec(
      "INSERT OR REPLACE INTO boards (room_id, name, sharing_mode, storage_bytes, created_at, last_activity_at, status) VALUES (?, ?, ?, 0, ?, ?, 'active')",
      roomId,
      name,
      sharingMode,
      now,
      now,
    );
    return { ok: true, usage: this.currentUsage(), limits };
  }

  releaseBoard(roomId: string): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec("DELETE FROM boards WHERE room_id = ?", roomId);
  }

  upgradeBoardToStored(roomId: string, enforceLimits: boolean): ReserveBoardResult {
    this.ensureSchema();
    const row = this.ctx.storage.sql
      .exec<{ sharing_mode: string; status: string }>("SELECT sharing_mode, status FROM boards WHERE room_id = ?", roomId)
      .toArray()[0];
    const limits = this.limitsFor();
    if (!row || row.status !== "active") {
      return { ok: true, usage: this.currentUsage(), limits };
    }
    if (row.sharing_mode === "stored") {
      return { ok: true, usage: this.currentUsage(), limits };
    }
    const usage = this.currentUsage();
    if (enforceLimits && usage.storedBoards >= limits.maxStoredBoards) {
      return {
        ok: false,
        code: "stored_board_limit_reached",
        used: usage.storedBoards,
        limit: limits.maxStoredBoards,
        tier: limits.tier,
        message: `You reached the free limit of ${limits.maxStoredBoards} stored boards. Use Direct between teammates, remove an old board, or switch to your own room.`,
      };
    }
    this.ctx.storage.sql.exec(
      "UPDATE boards SET sharing_mode = 'stored', last_activity_at = ? WHERE room_id = ?",
      Date.now(),
      roomId,
    );
    return { ok: true, usage: this.currentUsage(), limits };
  }

  reserveStorage(roomId: string, newRoomTotalBytes: number, enforceLimits: boolean): ReserveStorageResult {
    this.ensureSchema();
    const limits = this.limitsFor();
    const row = this.ctx.storage.sql
      .exec<{ storage_bytes: number }>("SELECT storage_bytes FROM boards WHERE room_id = ? AND status = 'active'", roomId)
      .toArray()[0];
    const prevRoomBytes = row ? Number(row.storage_bytes) : 0;
    const usage = this.currentUsage();
    const projected = Math.max(0, usage.storageBytes - prevRoomBytes) + newRoomTotalBytes;
    if (enforceLimits && projected > limits.maxAccountStorageBytes) {
      return {
        ok: false,
        code: "account_storage_limit_reached",
        usedBytes: usage.storageBytes,
        limitBytes: limits.maxAccountStorageBytes,
        tier: limits.tier,
        message: `Free storage limit reached (${formatBytesPlain(limits.maxAccountStorageBytes)} across your stored boards). Unshare older files, use Direct between teammates, or switch to your own room.`,
      };
    }
    if (row) {
      this.ctx.storage.sql.exec(
        "UPDATE boards SET storage_bytes = ?, last_activity_at = ? WHERE room_id = ?",
        newRoomTotalBytes,
        Date.now(),
        roomId,
      );
    }
    return { ok: true, usedBytes: projected, limitBytes: limits.maxAccountStorageBytes };
  }

  setBoardStorage(roomId: string, totalBytes: number): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec(
      "UPDATE boards SET storage_bytes = ?, last_activity_at = ? WHERE room_id = ? AND status = 'active'",
      Math.max(0, totalBytes),
      Date.now(),
      roomId,
    );
  }

  touchBoard(roomId: string, at: number): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec("UPDATE boards SET last_activity_at = ? WHERE room_id = ? AND status = 'active'", at, roomId);
  }

  renameBoard(roomId: string, name: string): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec("UPDATE boards SET name = ?, last_activity_at = ? WHERE room_id = ? AND status = 'active'", name, Date.now(), roomId);
  }

  markBoardExpired(roomId: string): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec("UPDATE boards SET status = 'expired', storage_bytes = 0 WHERE room_id = ?", roomId);
  }

  markBoardDeleted(roomId: string): void {
    this.ensureSchema();
    this.ctx.storage.sql.exec("UPDATE boards SET status = 'deleted', storage_bytes = 0 WHERE room_id = ?", roomId);
  }

  /** Paid-tier seam: sets or clears a per-account tier override. */
  setTierOverride(tier: PlanTier | null): void {
    this.ensureSchema();
    if (tier === null) {
      this.ctx.storage.sql.exec("DELETE FROM account_meta WHERE key = 'tierOverride'");
    } else {
      this.ctx.storage.sql.exec("INSERT OR REPLACE INTO account_meta (key, value) VALUES ('tierOverride', ?)", tier);
    }
  }
}
