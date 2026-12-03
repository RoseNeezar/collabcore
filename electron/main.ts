// Native shell: runs the CollabCore server inside the app and shows the UI in its own window.
import { app, BrowserWindow, dialog, shell } from "electron";
import { join } from "node:path";

const PORT = Number(process.env.PORT ?? 4317);
const UI = `http://127.0.0.1:${PORT}`;

// Identity, boards and T3 sign-in live in the app's own data folder; the built UI ships next to this file.
process.env.NODE_ENV = "production";
process.env.COLLABCORE_DATA ??= join(app.getPath("userData"), "data"); // ~/Library/Application Support/CollabCore/data
process.chdir(app.getAppPath());

/** Only web pages and T3 thread links may leave the app; other schemes (file:, smb:, app schemes) are dropped. */
function openOutside(url: string) {
  try {
    if (["http:", "https:", "t3code:"].includes(new URL(url).protocol)) shell.openExternal(url);
  } catch {}
}

/** The app itself and T3 Code's sign-in page open in the window; everything else opens outside it. */
function isLocal(url: string) {
  try {
    const u = new URL(url);
    return (u.protocol === "http:" || u.protocol === "https:") && (u.hostname === "127.0.0.1" || u.hostname === "localhost");
  } catch {
    return false;
  }
}

async function waitForServer() {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`${UI}/api/state`)).ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`The CollabCore server didn't start on port ${PORT}. Is another copy already running?`);
}

function createWindow() {
  const win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 760,
    minHeight: 520,
    title: "CollabCore",
    backgroundColor: "#0b0c0e",
    titleBarStyle: "hiddenInset",
    trafficLightPosition: { x: 16, y: 19 },
    show: false,
  });
  win.once("ready-to-show", () => win.show());
  win.webContents.setWindowOpenHandler(({ url }) => {
    openOutside(url);
    return { action: "deny" };
  });
  win.webContents.on("will-navigate", (e, url) => {
    if (isLocal(url)) return;
    e.preventDefault();
    openOutside(url); // e.g. "Open in T3 Code" (t3code://) links
  });
  win.webContents.session.setPermissionRequestHandler((_wc, permission, done) => done(permission === "fullscreen" || permission === "pointerLock" || permission === "clipboard-sanitized-write"));
  win.loadURL(UI);
}

app.whenReady().then(async () => {
  try {
    await import("../src/server/index.js");
    await waitForServer();
  } catch (err) {
    dialog.showErrorBox("CollabCore couldn't start", String((err as Error)?.message ?? err));
    app.quit();
    return;
  }
  createWindow();
  app.on("activate", () => {
    if (!BrowserWindow.getAllWindows().length) createWindow();
  });
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});
