import { useEffect, useMemo, useState } from "react";
import { progressOf, STATUS_LABEL, statusOf, threadLink, type Board, type Member, type Op, type ThreadCard } from "../shared/board";
import type { AppState } from "../shared/types";
import { ago, api } from "./api";
import { initial } from "./Canvas";

type Props = {
  board: Board;
  card: ThreadCard;
  me: Member;
  state: AppState;
  now: number;
  send: (op: Op) => void;
  onClose: () => void;
  onError: (msg: string) => void;
};

/** Cards that may be this card's parent: any thread card except itself and its descendants. */
export function parentChoices(board: Board, card: ThreadCard | null) {
  const all = Object.values(board.cards).filter((c): c is ThreadCard => c.kind === "thread");
  if (!card) return all;
  const below = new Set([card.id]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const c of all) if (c.parentId && below.has(c.parentId) && !below.has(c.id)) below.add(c.id), (grew = true);
  }
  return all.filter((c) => !below.has(c.id));
}

export function Panel({ board, card, me, state, now, send, onClose, onError }: Props) {
  const owner = board.members[card.ownerId];
  const mine = card.ownerId === me.id;
  const status = statusOf(card);
  const progress = progressOf(card);
  const prs = card.facts?.pullRequests ?? [];
  const latest = card.facts?.latest;

  return (
    <aside className="panel" aria-label={`${card.title} details`} data-testid="panel">
      <div className="panel-bar">
        <span className="avatar" style={{ background: owner?.color ?? "#888" }} aria-hidden>
          {initial(owner?.name)}
        </span>
        <span className="who">{mine ? "Your thread" : `${owner?.name ?? "Someone"}'s thread`}</span>
        <span className={`tag s-${status}`} data-testid="panel-status">
          {STATUS_LABEL[status]}
        </span>
        <button className="btn ghost" onClick={onClose}>
          Close
        </button>
      </div>

      <div className="panel-body">
        {mine ? <OwnFields key={card.id} board={board} card={card} send={send} /> : <TeammateFields card={card} />}

        {progress || prs.length ? (
          <section>
            <h3>Pull requests</h3>
            {progress ? <p className="mute">{progress}</p> : null}
            <ul className="prs">
              {prs.map((p) => (
                <li key={p.url}>
                  <a href={p.url} target="_blank" rel="noreferrer">
                    #{p.number} {p.title ?? ""}
                  </a>
                  <span className={`pr-${p.state}`}>{p.state}</span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}

        <section>
          <h3>Latest</h3>
          {latest ? (
            <p className="latest-full" data-testid="panel-latest">
              {latest.text} <span className="mute">· {ago(latest.at, now)}</span>
            </p>
          ) : (
            <p className="mute">{card.t3 ? "Nothing yet." : "Not started yet."}</p>
          )}
        </section>

        {mine ? <OwnActions card={card} me={me} state={state} send={send} onError={onError} onDeleted={onClose} /> : null}
      </div>
    </aside>
  );
}

function TeammateFields({ card }: { card: ThreadCard }) {
  return (
    <section>
      <h3>{card.title}</h3>
      <p className="goal-read" data-testid="panel-goal">
        {card.goal || <span className="mute">No goal written.</span>}
      </p>
      {card.closed?.reason ? <p className="mute">Dropped because: {card.closed.reason}</p> : null}
    </section>
  );
}

function OwnFields({ board, card, send }: { board: Board; card: ThreadCard; send: (op: Op) => void }) {
  const [title, setTitle] = useState(card.title);
  const [goal, setGoal] = useState(card.goal);
  const [parentId, setParentId] = useState(card.parentId ?? "");
  useEffect(() => {
    setTitle(card.title);
    setGoal(card.goal);
    setParentId(card.parentId ?? "");
  }, [card.title, card.goal, card.parentId]);
  const dirty = title !== card.title || goal !== card.goal || parentId !== (card.parentId ?? "");
  const parents = parentChoices(board, card);

  return (
    <form
      className="fields"
      onSubmit={(e) => {
        e.preventDefault();
        if (!title.trim()) return;
        send({ op: "card.patch", id: card.id, patch: { title: title.trim(), goal: goal.trim(), parentId: parentId || null, updatedAt: new Date().toISOString() } });
      }}
    >
      <label>
        Title
        <input value={title} onChange={(e) => setTitle(e.target.value)} required />
      </label>
      <label>
        Goal
        <textarea rows={3} value={goal} onChange={(e) => setGoal(e.target.value)} />
      </label>
      <label>
        Part of
        <select value={parentId} onChange={(e) => setParentId(e.target.value)}>
          <option value="">Nothing (top level)</option>
          {parents.map((c) => (
            <option key={c.id} value={c.id}>
              {c.title}
            </option>
          ))}
        </select>
      </label>
      {dirty ? (
        <button className="btn primary" type="submit">
          Save changes
        </button>
      ) : null}
    </form>
  );
}

function OwnActions(props: { card: ThreadCard; me: Member; state: AppState; send: (op: Op) => void; onError: (msg: string) => void; onDeleted: () => void }) {
  const { card, me, state, send, onError, onDeleted } = props;
  const [dropping, setDropping] = useState(false);
  const [reason, setReason] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const prs = (card.facts?.pullRequests ?? []).filter((p) => p.state !== "closed");
  const allMerged = !card.closed && prs.length > 0 && prs.every((p) => p.state === "merged");
  const close = (as: "done" | "dropped", why: string | null) =>
    send({ op: "card.patch", id: card.id, patch: { closed: { as, reason: why, by: me.id, at: new Date().toISOString() }, updatedAt: new Date().toISOString() } });

  return (
    <>
      <section>
        <h3>T3 Code</h3>
        {card.t3 ? (
          <a className="btn" href={threadLink(card.t3)} data-testid="open-in-t3">
            Open in T3 Code
          </a>
        ) : state.t3.state !== "connected" ? (
          <p className="mute">Connect T3 Code (top right) to start or attach a thread.</p>
        ) : (
          <StartThread card={card} state={state} onError={onError} />
        )}
      </section>

      {allMerged ? (
        <div className="suggest" role="status">
          Looks finished. Mark done?
          <button className="btn primary" onClick={() => close("done", null)}>
            Mark done
          </button>
        </div>
      ) : null}

      <section className="actions">
        {card.closed ? (
          <button className="btn" onClick={() => send({ op: "card.patch", id: card.id, patch: { closed: null, updatedAt: new Date().toISOString() } })}>
            Reopen
          </button>
        ) : dropping ? (
          <form
            className="drop"
            onSubmit={(e) => {
              e.preventDefault();
              close("dropped", reason.trim() || null);
              setDropping(false);
            }}
          >
            <label>
              Why drop it?
              <input value={reason} onChange={(e) => setReason(e.target.value)} placeholder="Optional" autoFocus />
            </label>
            <button className="btn" type="submit">
              Drop thread
            </button>
            <button className="btn ghost" type="button" onClick={() => setDropping(false)}>
              Cancel
            </button>
          </form>
        ) : (
          <>
            <button className="btn primary" onClick={() => close("done", null)}>
              Mark done
            </button>
            <button className="btn" onClick={() => setDropping(true)}>
              Drop
            </button>
          </>
        )}
        <button
          className="btn danger"
          onClick={() => {
            if (!confirmDelete) return setConfirmDelete(true);
            send({ op: "card.del", id: card.id });
            onDeleted();
          }}
          onBlur={() => setConfirmDelete(false)}
        >
          {confirmDelete ? "Really delete?" : "Delete card"}
        </button>
      </section>
    </>
  );
}

const LAST_MODEL = "collabcore:last-model";
const LAST_PROJECT = "collabcore:last-project";
const readPref = (k: string) => {
  try {
    return localStorage.getItem(k) ?? "";
  } catch {
    return "";
  }
};

function StartThread({ card, state, onError }: { card: ThreadCard; state: AppState; onError: (msg: string) => void }) {
  const [tab, setTab] = useState<"launch" | "attach">("launch");
  const modelKey = (m: { instanceId: string; model: string }) => `${m.instanceId}/${m.model}`;
  const [projectId, setProjectId] = useState(() => state.projects.find((p) => p.id === readPref(LAST_PROJECT))?.id ?? state.projects[0]?.id ?? "");
  const [model, setModel] = useState<AppState["models"][number] | undefined>(() => state.models.find((m) => modelKey(m) === readPref(LAST_MODEL)) ?? state.models[0]);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const found = useMemo(() => {
    const q = query.trim().toLowerCase();
    return state.threads.filter((t) => !q || t.title.toLowerCase().includes(q)).slice(0, 30);
  }, [state.threads, query]);

  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await fn();
    } catch (err) {
      onError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="start">
      <div className="tabs" role="tablist">
        <button role="tab" aria-selected={tab === "launch"} className={tab === "launch" ? "on" : ""} onClick={() => setTab("launch")}>
          Launch new
        </button>
        <button role="tab" aria-selected={tab === "attach"} className={tab === "attach" ? "on" : ""} onClick={() => setTab("attach")}>
          Attach existing
        </button>
      </div>
      {tab === "launch" ? (
        <form
          className="fields"
          onSubmit={(e) => {
            e.preventDefault();
            if (!projectId || !model) return;
            try {
              localStorage.setItem(LAST_PROJECT, projectId);
              localStorage.setItem(LAST_MODEL, modelKey(model));
            } catch {}
            run(() => api.launch(card.id, { projectId, instanceId: model.instanceId, model: model.model }));
          }}
        >
          <label>
            Project
            <select value={projectId} onChange={(e) => setProjectId(e.target.value)}>
              {state.projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </label>
          <label>
            Model
            <select value={model ? modelKey(model) : ""} onChange={(e) => setModel(state.models.find((m) => modelKey(m) === e.target.value))}>
              {state.models.map((m) => (
                <option key={modelKey(m)} value={modelKey(m)}>
                  {m.label}
                </option>
              ))}
            </select>
          </label>
          <p className="mute small">The goal and what it is part of become the first message.</p>
          <button className="btn primary" type="submit" disabled={busy || !projectId || !model}>
            {busy ? "Launching…" : "Launch in T3 Code"}
          </button>
        </form>
      ) : (
        <div className="fields">
          <label>
            Find a thread
            <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search by title" />
          </label>
          <ul className="thread-list">
            {found.map((t) => (
              <li key={t.threadId}>
                <button disabled={busy} onClick={() => run(() => api.attach(card.id, t.threadId))}>
                  <span>{t.title}</span>
                  <span className="mute small">{ago(t.updatedAt)}</span>
                </button>
              </li>
            ))}
            {!found.length ? <li className="mute">No threads match.</li> : null}
          </ul>
        </div>
      )}
    </div>
  );
}
