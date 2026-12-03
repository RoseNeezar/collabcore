// Reads this member's T3 Code threads and keeps the facts on the cards they own up to date.
import type { Board, MemberId, PullRequest, ThreadFacts } from "../shared/board.js";
import type { MyThread } from "../shared/types.js";
import type { T3 } from "./t3.js";

type LinkedPr = { number: number; url: string; title: string | null; state: "open" | "closed" | "merged" | null };
type ListedThread = {
  threadId: string;
  title: string;
  link?: string;
  status: string;
  updatedAt: string;
  pullRequestCount?: number;
  openPullRequestCount?: number;
};
type Item = { type: string; text?: string; updatedAt: string };

const HEARTBEAT_MS = 30_000;

/** `https://app.t3.codes/threads/<environmentId>/<threadId>` -> environmentId. */
export function environmentOf(link: string | undefined): string | null {
  try {
    const [, kind, env] = new URL(link!).pathname.split("/");
    return kind === "threads" && env ? decodeURIComponent(env) : null;
  } catch {
    return null;
  }
}

export function runOf(status: string): ThreadFacts["run"] {
  if (["running", "starting", "preparing", "queued"].includes(status)) return "running";
  if (status === "waiting") return "waiting";
  return "idle";
}

/** First line of the agent's last message, without markdown decoration. */
function latestOf(items: Item[]): ThreadFacts["latest"] {
  const last = items.filter((i) => i.type === "assistant_message" && i.text?.trim()).at(-1);
  if (!last) return null;
  const line = last.text!.trim().split("\n").find((l) => l.trim())!;
  const text = line.replace(/[*_`#>]/g, "").replace(/\s+/g, " ").trim().slice(0, 240);
  return { text, at: last.updatedAt };
}


export class Bridge {
  threads: MyThread[] = [];
  private listed = new Map<string, ListedThread>();
  private reads = new Map<string, { key: string; latest: ThreadFacts["latest"]; pending: number; prs: PullRequest[] }>();

  constructor(private t3: T3) {}

  /** One paged list call; refreshes `threads` for the attach picker. */
  async list() {
    const all: ListedThread[] = [];
    let cursor: number | null = 0;
    while (cursor !== null) {
      const r: { threads: ListedThread[]; nextCursor: number | null } = await this.t3.call("t3_thread_list", {
        allProjects: true,
        includeSubagents: false,
        limit: 100,
        cursor,
      });
      all.push(...r.threads);
      cursor = r.nextCursor;
    }
    this.listed = new Map(all.map((t) => [t.threadId, t]));
    this.threads = all
      .map((t) => ({ threadId: t.threadId, environmentId: environmentOf(t.link) ?? "", title: t.title, status: t.status, updatedAt: t.updatedAt }))
      .filter((t) => t.environmentId)
      .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  }

  /** Card patches for the cards `me` owns whose facts changed (or whose heartbeat is due). */
  async patches(board: Board, me: MemberId): Promise<{ id: string; facts: ThreadFacts }[]> {
    const out: { id: string; facts: ThreadFacts }[] = [];
    for (const card of Object.values(board.cards)) {
      if (card.kind !== "thread" || card.ownerId !== me || !card.t3) continue;
      const thread = this.listed.get(card.t3.threadId);
      if (!thread) continue; // Gone from T3 Code: keep the last facts.
      const facts = await this.factsFor(thread);
      const prev = card.facts;
      const same = prev && JSON.stringify({ ...prev, seenAt: "" }) === JSON.stringify({ ...facts, seenAt: "" });
      if (!same || Date.now() - Date.parse(prev.seenAt) >= HEARTBEAT_MS) out.push({ id: card.id, facts });
    }
    return out;
  }

  /** Reads the thread (and its PRs, merged ones included) only when the list shows it changed. */
  private async factsFor(thread: ListedThread): Promise<ThreadFacts> {
    const key = `${thread.updatedAt}|${thread.pullRequestCount ?? 0}|${thread.openPullRequestCount ?? 0}`;
    let read = this.reads.get(thread.threadId);
    if (read?.key !== key) {
      const r: { thread: { pendingRequestCount?: number }; items: Item[] } = await this.t3.call("t3_thread_read", { threadId: thread.threadId });
      let prs: PullRequest[] = [];
      if (thread.pullRequestCount) {
        const p: { pullRequests: LinkedPr[] } = await this.t3.call("list_thread_pull_requests", { threadId: thread.threadId });
        prs = p.pullRequests.map((x) => ({ number: x.number, url: x.url, title: x.title, state: x.state ?? "open", review: null }));
      }
      read = { key, latest: latestOf(r.items), pending: r.thread.pendingRequestCount ?? 0, prs };
      this.reads.set(thread.threadId, read);
    }
    return {
      run: runOf(thread.status),
      pendingRequests: read.pending,
      pullRequests: read.prs,
      latest: read.latest,
      seenAt: new Date().toISOString(),
    };
  }
}
