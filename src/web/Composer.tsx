import { useEffect, useRef, useState } from "react";
import type { LiveNode, ModelSelection, NodeKind, Snapshot } from "../shared/types";
import { api, type ThreadSummary } from "./api";

export type ComposerTarget =
  | { type: "root"; position?: { x: number; y: number } }
  | { type: "branch"; parent: LiveNode; position?: { x: number; y: number } };

const LAST_PROJECT = "graph-t3:last-project";
const LAST_MODEL = "graph-t3:last-model";
const key = (m: ModelSelection) => `${m.instanceId}/${m.model}`;

function remembered(name: string): string | null {
  try {
    return localStorage.getItem(name);
  } catch {
    return null;
  }
}

export function Composer(props: {
  target: ComposerTarget;
  projects: Snapshot["projects"];
  models: Snapshot["models"];
  onClose: () => void;
  onError: (msg: string) => void;
  onCreated: (id: string) => void;
}) {
  const { target, projects } = props;
  const [tab, setTab] = useState<"new" | "import">("new");
  const [prompt, setPrompt] = useState("");
  const [kind, setKind] = useState<NodeKind>("discuss");
  const [projectId, setProjectId] = useState(() => {
    const last = remembered(LAST_PROJECT);
    return projects.find((p) => p.id === last)?.id ?? projects[0]?.id ?? "";
  });
  // "" = same model as the parent (branches only).
  const [modelKey, setModelKey] = useState(() => {
    if (target.type === "branch") return "";
    const last = remembered(LAST_MODEL);
    const ms = props.models;
    const pick = ms.find((m) => key(m) === last) ?? ms.find((m) => m.model === "claude-opus-5-5") ?? ms[0];
    return pick ? key(pick) : "";
  });
  const [busy, setBusy] = useState(false);
  const [threads, setThreads] = useState<ThreadSummary[] | null>(null);
  const ref = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    ref.current?.focus();
  }, [tab]);
  useEffect(() => {
    if (tab === "import" && !threads) api.threads().then(setThreads, (e) => props.onError(e.message));
  }, [tab]);

  async function submit() {
    if (!prompt.trim() || busy) return;
    setBusy(true);
    try {
      const picked = props.models.find((m) => key(m) === modelKey);
      const modelSelection = picked ? { instanceId: picked.instanceId, model: picked.model } : undefined;
      const node =
        target.type === "root"
          ? await api.addRoot({ projectId, prompt, kind, position: target.position, modelSelection })
          : await api.branch(target.parent.id, { prompt, kind, modelSelection });
      try {
        if (target.type === "root") localStorage.setItem(LAST_PROJECT, projectId);
        if (picked) localStorage.setItem(LAST_MODEL, modelKey);
      } catch {}
      if (target.type === "branch" && target.position) await api.move((node as LiveNode).id, target.position);
      props.onCreated((node as LiveNode).id);
      props.onClose();
    } catch (e) {
      props.onError((e as Error).message);
      setBusy(false);
    }
  }

  async function importThread(t: ThreadSummary) {
    try {
      const node = await api.importThread(t);
      props.onCreated((node as LiveNode).id);
      props.onClose();
    } catch (e) {
      props.onError((e as Error).message);
    }
  }

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && props.onClose()}>
      <div className="composer" role="dialog" aria-label={target.type === "root" ? "New root" : "Branch"}>
        <div className="composer-head">
          {target.type === "root" ? (
            <div className="tabs">
              <button className={tab === "new" ? "on" : ""} onClick={() => setTab("new")}>
                New root
              </button>
              <button className={tab === "import" ? "on" : ""} onClick={() => setTab("import")}>
                Add an existing T3 thread
              </button>
            </div>
          ) : (
            <div className="composer-title">
              <span className="muted">Branch off</span> {target.parent.title}
            </div>
          )}
          <button className="ghost icon" aria-label="Close" onClick={props.onClose}>
            ✕
          </button>
        </div>

        {tab === "new" ? (
          <>
            <textarea
              ref={ref}
              value={prompt}
              placeholder={
                target.type === "root"
                  ? "What do you want to work through?"
                  : "Which tangent should this branch chase?"
              }
              onChange={(e) => setPrompt(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) submit();
                if (e.key === "Escape") props.onClose();
              }}
            />
            <div className="composer-row">
              <div className="seg" role="radiogroup" aria-label="Kind">
                <button role="radio" aria-checked={kind === "discuss"} className={kind === "discuss" ? "on" : ""} onClick={() => setKind("discuss")}>
                  Discuss
                </button>
                <button role="radio" aria-checked={kind === "build"} className={kind === "build" ? "on" : ""} onClick={() => setKind("build")}>
                  Build
                </button>
              </div>
              {target.type === "root" ? (
                <select aria-label="Project" value={projectId} onChange={(e) => setProjectId(e.target.value)}>
                  {projects.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
              ) : null}
              <select aria-label="Model" value={modelKey} onChange={(e) => setModelKey(e.target.value)}>
                {target.type === "branch" ? <option value="">Same model as parent</option> : null}
                {props.models.map((m) => (
                  <option key={key(m)} value={key(m)}>
                    {m.label}
                  </option>
                ))}
              </select>
              <span className="hint">
                {kind === "build" ? "Builds run one at a time." : "Discussions run in parallel."}
              </span>
              <button className="primary" disabled={!prompt.trim() || busy || !projectId || (target.type === "root" && !modelKey)} onClick={submit}>
                {busy ? "Starting…" : target.type === "root" ? "Start" : "Branch"} <kbd>⌘↵</kbd>
              </button>
            </div>
          </>
        ) : (
          <div className="thread-list">
            {!threads ? <div className="muted pad">Loading threads…</div> : null}
            {threads?.length === 0 ? <div className="muted pad">Every recent thread is already on the graph.</div> : null}
            {threads?.map((t) => (
              <button key={t.threadId} className="thread-row" onClick={() => importThread(t)}>
                <span>{t.title}</span>
                <span className="muted">
                  {projects.find((p) => p.id === t.projectId)?.name ?? ""} · {t.status}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
