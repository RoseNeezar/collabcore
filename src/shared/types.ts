// What the local server tells this member's UI. The board itself comes from the room.
import type { Member } from "./board";

export type T3Connection = { state: "connected" } | { state: "needs-auth"; authUrl: string } | { state: "offline"; error: string };

export type MyThread = { threadId: string; environmentId: string; title: string; status: string; updatedAt: string };

export type AppState = {
  t3: T3Connection;
  /** Null until the member picks a display name. */
  me: Member | null;
  /** The board this member is on, or null before they create or join one. */
  room: { id: string; name: string; wsUrl: string; shareLink: string } | null;
  /** This member's own T3 Code threads, newest first, for attaching to a card. */
  threads: MyThread[];
  projects: { id: string; name: string }[];
  models: { instanceId: string; model: string; label: string }[];
};
