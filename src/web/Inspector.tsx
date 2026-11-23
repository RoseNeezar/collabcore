import { useEffect, useRef, useState } from "react";
import type { LiveNode, Message } from "../shared/types";
import { api } from "./api";
import { statusText } from "./NodeCard";

export function Inspector(props: {
  node: LiveNode;
  nodes: LiveNode[];
  onClose: () => void;
  onBranch: () => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
}) {
  const { node } = props;
  const [messages, setMessages] = useState<Message[] | null>(null);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [target, setTarget] = useState("");
  const bottom = useRef<HTMLDivElement>(null);

  const parent = props.nodes.find((n) => n.id === node.parentId);
  const targets = props.nodes.filter((n) => n.id !== node.id && n.threadId);

  useEffect(() => {
    setMessages(null);
    setTarget(parent?.id ?? "");
  }, [node.id]);

  useEffect(() => {
    let live = true;
    api.messages(node.id).then(
      (m) => live && setMessages(m),
      (e) => live && props.onError(e.message),
    );
    return () => {
      live = false;
    };
  }, [node.id, node.itemCount, node.preview, node.status, node.threadId]);

  useEffect(() => {
    bottom.current?.scrollIntoView({ block: "end" });
  }, [messages?.length, node.id]);

  async function send() {
    if (!draft.trim() || sending) return;
    setSending(true);
    try {
      await api.send(node.id, draft);
      setDraft("");
    } catch (e) {
      props.onError((e as Error).message);
    } finally {
      setSending(false);
    }
  }

  async function rollUp() {
    const to = props.nodes.find((n) => n.id === target);
    if (!to) return;
    try {
      await api.rollUp(node.id, to.id);
      props.onToast(`Rolled "${node.title}" up into "${to.title}"`);
    } catch (e) {
      props.onError((e as Error).message);
    }
  }

  return (
    <aside className="inspector" aria-label="Node details">
      <header className="insp-head">
        <div className="insp-meta">
          <span className={`kind k-${node.kind}`}>{node.kind === "build" ? "Build" : "Discuss"}</span>
          <span className={`status s-${node.status}`}>
            <i className="dot" />
            {statusText(node)}
          </span>
          <button className="ghost icon" aria-label="Close details" onClick={props.onClose}>
            ✕
          </button>
        </div>
        <h2>{node.title}</h2>
        <div className="insp-actions">
          <button onClick={props.onBranch} disabled={!node.threadId} title="Branch a tangent off this conversation (B)">
            Branch
          </button>
          {node.link ? (
            <a className="btn" href={node.link}>
              Open in T3
            </a>
          ) : null}
          {node.launchError ? <button onClick={() => api.retry(node.id).catch((e) => props.onError(e.message))}>Retry</button> : null}
          <button
            className="ghost danger"
            onClick={() => api.remove(node.id).then(props.onClose, (e) => props.onError(e.message))}
            title="Removes the node from the graph. The T3 thread stays."
          >
            {node.status === "queued" ? "Cancel" : "Remove"}
          </button>
        </div>
        {node.threadId && targets.length ? (
          <div className="rollup">
            <select aria-label="Roll up into" value={target} onChange={(e) => setTarget(e.target.value)}>
              <option value="">Roll up into…</option>
              {targets.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.id === parent?.id ? "↑ " : ""}
                  {t.title}
                </option>
              ))}
            </select>
            <button disabled={!target} onClick={rollUp}>
              Roll up
            </button>
          </div>
        ) : null}
      </header>

      <div className="transcript">
        {node.launchError ? <div className="error-box">{node.launchError}</div> : null}
        {!messages ? <div className="muted pad">Loading conversation…</div> : null}
        {messages?.length === 0 ? <div className="muted pad">No messages yet.</div> : null}
        {messages?.map((m) => (
          <div key={m.id} className={`msg m-${m.role}`}>
            {m.text}
          </div>
        ))}
        <div ref={bottom} />
      </div>

      <footer className="insp-compose">
        <textarea
          value={draft}
          disabled={!node.threadId}
          placeholder={node.threadId ? "Message this thread…" : node.launchError ? "Retry to start this thread" : "Starts when it leaves the build lane"}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && (e.metaKey || e.ctrlKey) && send()}
        />
        <button className="primary" disabled={!draft.trim() || sending || !node.threadId} onClick={send}>
          Send <kbd>⌘↵</kbd>
        </button>
      </footer>
    </aside>
  );
}
