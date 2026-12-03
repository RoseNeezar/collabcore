import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const DATA_DIR = process.env.COLLABCORE_DATA ?? join(process.cwd(), ".data");
mkdirSync(DATA_DIR, { recursive: true, mode: 0o700 });

export function readJson<T>(name: string, fallback: T): T {
  try {
    return JSON.parse(readFileSync(join(DATA_DIR, name), "utf8")) as T;
  } catch {
    return fallback;
  }
}

export function writeJson(name: string, value: unknown) {
  const path = join(DATA_DIR, name);
  writeFileSync(path + ".tmp", JSON.stringify(value, null, 2), { mode: 0o600 });
  renameSync(path + ".tmp", path);
}
