// Strict checks for the records that ingest writes into the room: MapItem and LedgerItem.
// Each check returns null when the record is good, or a short reason that names the bad field.

const MAX_URL = 2048;
const MAX_TITLE = 200;
const MAX_SUMMARY = 400;
const MAX_TEXT = 2000;
const MAX_QUOTE = 1200;
const MAX_ATTACHMENT_TEXT = 4000;
const MAX_CONTRACTS = 100;
const MAX_CONTRACT = 160;
const MAX_MODEL = 100;
const MAX_LEDGER_LIST = 100;
/** Most changed-node rectangles on one frame item. */
const MAX_CHANGED = 100;

/** Same shape as the item id of the content route. */
export const CONTENT_ID = /^[A-Za-z0-9_-]{1,128}$/;
const SHA256_HEX = /^[0-9a-f]{64}$/;

const MAP_ITEM_KEYS = new Set(["id", "parentId", "title", "url", "kind", "summary", "editedAt", "contracts", "contentId", "hash", "duplicateOf", "ingested"]);
const INGESTED_KEYS = new Set(["by", "model", "at"]);
const PROOF_KEYS = ["quote", "author", "at", "url", "source", "attachment", "frameId", "crop"];
const ASK_KEYS = new Set(PROOF_KEYS);
const ANSWER_KEYS = new Set([...PROOF_KEYS, "why", "sure", "left"]);
const ATTACHMENT_KEYS = new Set(["url", "text", "summary"]);
const LEDGER_KEYS = new Set([
  "id", "ask", "state", "flags", "candidates", "ownerId", "ownerLeft", "raisedBy", "answer", "regionId", "scope", "closedInSource", "decisionId", "ingested",
]);
const LEDGER_FLAGS = new Set(["orphaned", "conflict", "mismatch", "ambiguous", "no-owner", "duplicate", "reversed", "partial"]);

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isId = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 200 && v !== "__proto__";
const isStr = (v: unknown, max: number): v is string => typeof v === "string" && [...v].length <= max;
const isOptId = (v: unknown): boolean => v === null || isId(v);
/** Every key present and no other key. */
function exactKeys(o: Record<string, unknown>, keys: Set<string>): string | null {
  for (const k of Object.keys(o)) if (!keys.has(k)) return k;
  for (const k of keys) if (!Object.prototype.hasOwnProperty.call(o, k)) return k;
  return null;
}

/** Empty, or an https URL. */
function isUrl(v: unknown): boolean {
  if (v === "") return true;
  if (typeof v !== "string" || v.length > MAX_URL || /[\s\x00-\x1f\x7f]/.test(v)) return false;
  try {
    return new URL(v).protocol === "https:";
  } catch {
    return false;
  }
}

function isStrList(v: unknown, maxLen: number, maxEach: number): boolean {
  return Array.isArray(v) && v.length <= maxLen && v.every((s) => typeof s === "string" && s.length > 0 && isStr(s, maxEach));
}

function ingestedError(v: unknown, sender: string): string | null {
  if (!isObject(v)) return "ingested";
  const k = exactKeys(v, INGESTED_KEYS);
  if (k) return `ingested.${k}`;
  if (!isId(v.by) || v.by !== sender) return "ingested.by";
  if (typeof v.model !== "string" || v.model.length === 0 || !isStr(v.model, MAX_MODEL)) return "ingested.model";
  if (!isStr(v.at, 40) || v.at.length === 0) return "ingested.at";
  return null;
}

/** Returns null for a good MapItem, else the bad field. `ingested.by` must be the sender. */
export function mapItemError(v: unknown, sender: string): string | null {
  if (!isObject(v)) return "item";
  const { changed, nodeContentId, nodeHash, ...required } = v;
  const k = exactKeys(required, MAP_ITEM_KEYS);
  if (k) return k;
  if (changed !== undefined && changed !== null) {
    const isRect = (r: unknown) => Array.isArray(r) && r.length === 4 && r.every((n) => typeof n === "number" && Number.isFinite(n) && n >= 0 && n <= 1);
    if (v.kind !== "frame" || !Array.isArray(changed) || changed.length > MAX_CHANGED || !changed.every(isRect)) return "changed";
  }
  if (nodeContentId !== undefined && nodeContentId !== null && !(typeof nodeContentId === "string" && CONTENT_ID.test(nodeContentId))) return "nodeContentId";
  if (nodeHash !== undefined && nodeHash !== null && !(typeof nodeHash === "string" && SHA256_HEX.test(nodeHash))) return "nodeHash";
  if (!isId(v.id)) return "id";
  if (!isOptId(v.parentId)) return "parentId";
  if (!isStr(v.title, MAX_TITLE)) return "title";
  if (!isUrl(v.url)) return "url";
  if (v.kind !== "page" && v.kind !== "frame" && v.kind !== "attachment") return "kind";
  if (!isStr(v.summary, MAX_SUMMARY)) return "summary";
  if (!isStr(v.editedAt, 200)) return "editedAt";
  if (!isStrList(v.contracts, MAX_CONTRACTS, MAX_CONTRACT)) return "contracts";
  if (v.contentId !== null && !(typeof v.contentId === "string" && CONTENT_ID.test(v.contentId))) return "contentId";
  if (v.hash !== null && !(typeof v.hash === "string" && SHA256_HEX.test(v.hash))) return "hash";
  if (!isOptId(v.duplicateOf)) return "duplicateOf";
  return ingestedError(v.ingested, sender);
}

function proofError(v: unknown, keys: Set<string>, name: string): string | null {
  if (!isObject(v)) return name;
  const k = exactKeys(v, keys);
  if (k) return `${name}.${k}`;
  if (!isStr(v.quote, MAX_QUOTE)) return `${name}.quote`;
  if (!isStr(v.author, MAX_TITLE)) return `${name}.author`;
  if (!isStr(v.at, 40)) return `${name}.at`;
  if (!isUrl(v.url)) return `${name}.url`;
  if (!["figma", "notion", "email", "file", "manual", "linear"].includes(v.source as string)) return `${name}.source`;
  const a = v.attachment;
  if (a !== null) {
    if (!isObject(a) || exactKeys(a, ATTACHMENT_KEYS) || !isUrl(a.url) || !isStr(a.text, MAX_ATTACHMENT_TEXT) || !isStr(a.summary, MAX_SUMMARY)) {
      return `${name}.attachment`;
    }
  }
  if (!isOptId(v.frameId)) return `${name}.frameId`;
  if (v.crop !== null && !(typeof v.crop === "string" && CONTENT_ID.test(v.crop))) return `${name}.crop`;
  return null;
}

/** Returns null for a good LedgerItem, else the bad field. `ingested.by` must be the sender. */
export function ledgerItemError(v: unknown, sender: string): string | null {
  if (!isObject(v)) return "item";
  const k = exactKeys(v, LEDGER_KEYS);
  if (k) return k;
  if (!isId(v.id)) return "id";
  const ask = proofError(v.ask, ASK_KEYS, "ask");
  if (ask) return ask;
  if (!["open", "answered", "superseded", "confirmed"].includes(v.state as string)) return "state";
  if (!Array.isArray(v.flags) || v.flags.length > LEDGER_FLAGS.size || new Set(v.flags).size !== v.flags.length || !v.flags.every((f) => LEDGER_FLAGS.has(f as string))) {
    return "flags";
  }
  if (!Array.isArray(v.candidates) || v.candidates.length > MAX_LEDGER_LIST || !v.candidates.every(isId)) return "candidates";
  if (!isOptId(v.ownerId)) return "ownerId";
  if (!isOptId(v.ownerLeft)) return "ownerLeft";
  if (!isStr(v.raisedBy, MAX_TITLE)) return "raisedBy";
  if (v.answer !== null) {
    const answer = proofError(v.answer, ANSWER_KEYS, "answer");
    if (answer) return answer;
    const ans = v.answer as Record<string, unknown>;
    if (!isStr(ans.why, MAX_TEXT)) return "answer.why";
    if (typeof ans.sure !== "boolean") return "answer.sure";
    if (!isStr(ans.left, MAX_TEXT)) return "answer.left";
  }
  if (!isOptId(v.regionId)) return "regionId";
  if (!Array.isArray(v.scope) || v.scope.length > MAX_LEDGER_LIST || !v.scope.every(isId)) return "scope";
  if (typeof v.closedInSource !== "boolean") return "closedInSource";
  if (!isOptId(v.decisionId)) return "decisionId";
  return ingestedError(v.ingested, sender);
}
