// The browser's own connection to the shared room. The room's echo of an op is the commit.
import { useCallback, useEffect, useRef, useState } from "react";
import { applyOp, type Board, type Member, type MemberId, type Op, type ServerMessage } from "../shared/board";

export function useRoom(url: string | null, me: Member | null) {
  const [board, setBoard] = useState<Board | null>(null);
  const [online, setOnline] = useState<MemberId[]>([]);
  const [live, setLive] = useState(false);
  const ws = useRef<WebSocket | null>(null);
  const meRef = useRef(me);
  meRef.current = me;

  useEffect(() => {
    if (!url || !me) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const open = () => {
      const s = new WebSocket(url);
      ws.current = s;
      s.onopen = () => s.send(JSON.stringify({ t: "hello", member: meRef.current }));
      s.onmessage = (e) => {
        const msg = JSON.parse(String(e.data)) as ServerMessage;
        if (msg.t === "snapshot") {
          setBoard(msg.board);
          setOnline(msg.online);
          setLive(true);
        } else if (msg.t === "op") setBoard((b) => (b ? applyOp(b, msg.op) : b));
        else setOnline(msg.online);
      };
      s.onclose = () => {
        setLive(false);
        if (!stopped) timer = setTimeout(open, 1500);
      };
    };
    open();
    return () => {
      stopped = true;
      clearTimeout(timer);
      ws.current?.close();
    };
    // Reconnect only when the room or the member's id changes.
  }, [url, me?.id]);

  const send = useCallback((op: Op, optimistic = false) => {
    if (ws.current?.readyState !== WebSocket.OPEN) return;
    ws.current.send(JSON.stringify({ t: "op", op }));
    if (optimistic) setBoard((b) => (b ? applyOp(b, op) : b));
  }, []);

  return { board, online, live, send };
}
