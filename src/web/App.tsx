import { useReactFlow } from "@xyflow/react";
import { useCallback, useEffect, useState } from "react";
import type { Board, Member, MemberId, Op, ThreadCard } from "../shared/board";
import type { AppState } from "../shared/types";
import { api } from "./api";
import { Canvas, initial } from "./Canvas";
import { Panel, parentChoices } from "./Panel";
import { useRoom } from "./useRoom";

function useAppState() {
  const [state, setState] = useState<AppState | null>(null);
  useEffect(() => {
    let es: EventSource;
    let heard = Date.now();
    const open = () => {
      es = new EventSource("/api/events");
      es.onmessage = (e) => {
        heard = Date.now();
        setState(JSON.parse(e.data));
      };
      es.addEventListener("ping", () => (heard = Date.now()));
    };
    open();
    const watchdog = setInterval(() => {
      if (Date.now() - heard > 25_000) {
        es.close();
        heard = Date.now();
        open();
      }
    }, 5_000);
    return () => {
      clearInterval(watchdog);
      es.close();
    };
  }, []);
  return [state, setState] as const;
}

export function App() {
  const [state, setState] = useAppState();
  const [error, setError] = useState<string | null>(null);
  const { board, online, live, send } = useRoom(state?.room?.wsUrl ?? null, state?.me ?? null);

  useEffect(() => {
    if (!error) return;
    const t = setTimeout(() => setError(null), 6000);
    return () => clearTimeout(t);
  }, [error]);

  const run = useCallback(
    async (fn: () => Promise<AppState>) => {
      try {
        setState(await fn());
      } catch (err) {
        setError((err as Error).message);
      }
    },
    [setState],
  );

  let body;
  if (!state) body = <div className="first">Starting…</div>;
  else if (!state.me) body = <FirstRunName onSubmit={(name) => run(() => api.setName(name))} />;
  else if (!state.room) body = <FirstRunBoard onCreate={(name) => run(() => api.createRoom(name))} onJoin={(link) => run(() => api.joinRoom(link))} />;
  else if (!board) body = <div className="first">Opening the board…</div>;
  else body = <BoardView state={state} me={state.me} board={board} online={online} live={live} send={send} onError={setError} />;

  return (
    <>
      {body}
      {error ? (
        <div className="toast" role="alert">
          {error}
        </div>
      ) : null}
    </>
  );
}

function FirstRunName({ onSubmit }: { onSubmit: (name: string) => void }) {
  const [name, setName] = useState("");
  return (
    <div className="first">
      <form
        className="first-card"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim()) onSubmit(name.trim());
        }}
      >
        <h1>Welcome to CollabCore</h1>
        <p className="mute">Share what your agents are working on with your team. Your chats stay on your machine.</p>
        <label>
          Your name
          <input value={name} onChange={(e) => setName(e.target.value)} autoFocus placeholder="How teammates will see you" />
        </label>
        <button className="btn primary" type="submit" disabled={!name.trim()}>
          Continue
        </button>
      </form>
    </div>
  );
}

function FirstRunBoard({ onCreate, onJoin }: { onCreate: (name: string) => void; onJoin: (link: string) => void }) {
  const [boardName, setBoardName] = useState("");
  const [link, setLink] = useState("");
  return (
    <div className="first">
      <div className="first-card">
        <h1>Pick a board</h1>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (boardName.trim()) onCreate(boardName.trim());
          }}
        >
          <label>
            Board name
            <input value={boardName} onChange={(e) => setBoardName(e.target.value)} placeholder="e.g. Checkout revamp" />
          </label>
          <button className="btn primary" type="submit" disabled={!boardName.trim()}>
            Create a board
          </button>
        </form>
        <div className="or">or</div>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (link.trim()) onJoin(link.trim());
          }}
        >
          <label>
            Link from a teammate
            <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste the board link" />
          </label>
          <button className="btn" type="submit" disabled={!link.trim()}>
            Join with a link
          </button>
        </form>
      </div>
    </div>
  );
}

function BoardView(props: {
  state: AppState;
  me: Member;
  board: Board;
  online: MemberId[];
  live: boolean;
  send: (op: Op, optimistic?: boolean) => void;
  onError: (msg: string) => void;
}) {
  const { state, me, board, online, live, send, onError } = props;
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [copied, setCopied] = useState(false);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);

  const selected = selectedId ? board.cards[selectedId] : undefined;
  const members = Object.values(board.members).sort((a, b) => Number(online.includes(b.id)) - Number(online.includes(a.id)));

  const copyLink = async () => {
    try {
      await navigator.clipboard.writeText(state.room!.shareLink);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      onError("Couldn't copy. The link is: " + state.room!.shareLink);
    }
  };

  return (
    <div className={`app${selected?.kind === "thread" ? " with-panel" : ""}`}>
      <div className="stage">
        <Canvas board={board} meId={me.id} selectedId={selectedId} now={now} send={send} onSelect={setSelectedId} />
      </div>

      <header className="topbar">
        <div className="chip">
          <strong data-testid="board-name">{board.name}</strong>
          <span className="mute">{live ? plural(Object.values(board.cards).length, "thread") : "Reconnecting…"}</span>
        </div>
        <div className="chip right">
          <ul className="people" aria-label="People on this board">
            {members.map((m) => {
              const on = online.includes(m.id);
              return (
                <li key={m.id} className={on ? "on" : "off"} title={`${m.name}${m.id === me.id ? " (you)" : ""} · ${on ? "online" : "away"}`} data-testid="member" data-online={on}>
                  <span className="avatar" style={{ background: m.color }}>
                    {initial(m.name)}
                  </span>
                  <span className="sr">
                    {m.name} {on ? "online" : "away"}
                  </span>
                </li>
              );
            })}
          </ul>
          <span className="me">{me.name}</span>
          <T3Status state={state} onError={onError} />
          <button className="btn dark" onClick={copyLink}>
            {copied ? "Link copied" : "Share link"}
          </button>
        </div>
      </header>

      <div className="tools">
        <button className="tool" onClick={() => setCreating(true)}>
          New thread
        </button>
      </div>

      {selected?.kind === "thread" ? (
        <Panel board={board} card={selected} me={me} state={state} now={now} send={send} onClose={() => setSelectedId(null)} onError={onError} />
      ) : null}

      {creating ? (
        <NewThread
          board={board}
          me={me}
          parentId={selected?.kind === "thread" ? selected.id : ""}
          send={send}
          onDone={(id) => {
            setCreating(false);
            if (id) setSelectedId(id);
          }}
        />
      ) : null}
    </div>
  );
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

function T3Status({ state, onError }: { state: AppState; onError: (msg: string) => void }) {
  const t3 = state.t3;
  if (t3.state === "connected")
    return (
      <span className="t3 ok" data-testid="t3-status">
        T3 Code connected
      </span>
    );
  return (
    <span className="t3 off" data-testid="t3-status">
      T3 Code not connected
      {t3.state === "needs-auth" ? (
        <a className="btn" href={t3.authUrl}>
          Connect
        </a>
      ) : (
        <button className="btn" onClick={() => api.connect().catch((e) => onError(e.message))}>
          Try again
        </button>
      )}
    </span>
  );
}

function NewThread(props: { board: Board; me: Member; parentId: string; send: (op: Op) => void; onDone: (id: string | null) => void }) {
  const { board, me, send, onDone } = props;
  const [parentId, setParentId] = useState(props.parentId);
  const [title, setTitle] = useState("");
  const [goal, setGoal] = useState("");
  const flow = useReactFlow();

  const place = () => {
    const parent = board.cards[parentId];
    if (parent) {
      const siblings = Object.values(board.cards).filter((c) => c.kind === "thread" && c.parentId === parent.id).length;
      return { x: parent.x + siblings * 300 - 150 * Math.min(siblings, 1), y: parent.y + 240 };
    }
    const p = flow.screenToFlowPosition({ x: window.innerWidth / 2, y: window.innerHeight / 2 });
    return { x: p.x - 130, y: p.y - 60 };
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onDone(null)}>
      <form
        className="dialog"
        aria-label="New thread"
        onSubmit={(e) => {
          e.preventDefault();
          if (!title.trim()) return;
          const { x, y } = place();
          const card: ThreadCard = {
            kind: "thread",
            id: crypto.randomUUID(),
            x: Math.round(x),
            y: Math.round(y),
            updatedAt: new Date().toISOString(),
            ownerId: me.id,
            parentId: parentId || null,
            title: title.trim(),
            goal: goal.trim(),
            t3: null,
            facts: null,
            closed: null,
          };
          send({ op: "card.add", card });
          onDone(card.id);
        }}
        onKeyDown={(e) => e.key === "Escape" && onDone(null)}
      >
        <h2>New thread</h2>
        <label>
          Title
          <input value={title} onChange={(e) => setTitle(e.target.value)} autoFocus placeholder="What is this thread for?" />
        </label>
        <label>
          Goal
          <textarea rows={3} value={goal} onChange={(e) => setGoal(e.target.value)} placeholder="What does done look like?" />
        </label>
        <label>
          Part of
          <select value={parentId} onChange={(e) => setParentId(e.target.value)}>
            <option value="">Nothing (top level)</option>
            {parentChoices(board, null).map((c) => (
              <option key={c.id} value={c.id}>
                {c.title}
              </option>
            ))}
          </select>
        </label>
        <div className="row">
          <button className="btn ghost" type="button" onClick={() => onDone(null)}>
            Cancel
          </button>
          <button className="btn primary" type="submit" disabled={!title.trim()}>
            Add to board
          </button>
        </div>
      </form>
    </div>
  );
}
