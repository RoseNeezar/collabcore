// The local server's own connection to the shared room. It holds the board by applying the same ops as everyone else.
import { applyOp, type Board, type Member, type MemberId, type Op, type ServerMessage } from "../shared/board.js";

export class RoomLink {
  board: Board | null = null;
  online: MemberId[] = [];
  onChange: () => void = () => {};
  private ws: WebSocket | null = null;
  private closed = false;
  private retry: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly url: string,
    private member: () => Member,
  ) {
    this.open();
  }

  get connected() {
    return this.ws?.readyState === WebSocket.OPEN && this.board !== null;
  }

  private open() {
    const ws = new WebSocket(this.url);
    this.ws = ws;
    ws.addEventListener("open", () => ws.send(JSON.stringify({ t: "hello", member: this.member() })));
    ws.addEventListener("message", (e) => {
      const msg = JSON.parse(String(e.data)) as ServerMessage;
      if (msg.t === "snapshot") {
        this.board = msg.board;
        this.online = msg.online;
      } else if (msg.t === "op" && this.board) this.board = applyOp(this.board, msg.op);
      else if (msg.t === "presence") this.online = msg.online;
      this.onChange();
    });
    ws.addEventListener("close", () => {
      if (this.ws !== ws || this.closed) return;
      this.ws = null;
      this.retry = setTimeout(() => this.open(), 2000);
    });
    ws.addEventListener("error", () => {});
  }

  /** Sends an op; the room echoes it back, and that echo is what changes `board`. */
  send(op: Op) {
    if (!this.connected) throw new Error("Not connected to the board right now");
    this.ws!.send(JSON.stringify({ t: "op", op }));
  }

  /** Re-announces this member, e.g. after a name change. */
  hello() {
    if (this.connected) this.send({ op: "member.put", member: this.member() });
  }

  close() {
    this.closed = true;
    if (this.retry) clearTimeout(this.retry);
    this.ws?.close();
  }
}
