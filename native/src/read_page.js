// Only looks: it never clicks, types or closes. The tab stays open, because a click on Close could hit another tab.
const want = new URL(__URL__);
const quiet = { emit: false, disableDiffing: true };
const out = { page: null, signIn: false, why: "Chrome shows another page." };
const bare = (s) => s.replace(/^[a-z-]+:\/\//, "").replace(/^www\./, "");
const parse = (s) => { try { return new URL("https://" + bare(s)); } catch { return null; } };
const path = (u) => decodeURI(u.pathname).replace(/\/$/, "");
// The active tab must show our page. A long address is cut with "…".
const ours = (shown) => {
  if (shown.endsWith("…")) return shown.length > 12 && bare(want.href).startsWith(bare(shown).slice(0, -1));
  const u = parse(shown);
  const w = parse(want.href);
  if (!u || u.host !== w.host || !(path(u) === path(w) || path(u).startsWith(path(w) + "/"))) return false;
  return [...w.searchParams].every(([k, v]) => /^(usp|tab|utm_.*)$/.test(k) || u.searchParams.get(k) === v);
};
const pause = () => new Promise((r) => setTimeout(r, 500));
const end = Date.now() + 45000;
for (let look = 0, last = -1, app; Date.now() < end; look++) {
  let lines;
  try {
    app ??= await cua.getApp("Google Chrome");
    lines = (await app.getAXState(quiet)).split("\n");
  } catch (e) {
    // One failed look (the person uses Chrome too) is not the end: look again.
    out.why = "Codex couldn't look at Chrome: " + String(e?.message ?? e).split("\n")[0].slice(0, 120);
    await pause();
    continue;
  }
  const at = lines.findIndex((l) => /^\t*\d+ HTML content/.test(l));
  const bar = lines.slice(0, Math.max(at, 0)).find((l) => /^\t*\d+ text field .*, Value: /.test(l));
  const shown = bar ? bar.replace(/^.*?, Value: /, "").replace(/, (Placeholder|Help|Secondary Actions): .*$/, "") : "";
  if (ours(shown)) {
    const depth = (l) => l.match(/^\t*/)[0].length;
    let stop = at + 1;
    while (stop < lines.length && (!/^\t*\d+ /.test(lines[stop]) || depth(lines[stop]) > depth(lines[at]))) stop++;
    const page = lines.slice(at, stop).join("\n");
    // Two looks with the same length: the page has settled. A long page is slow to read and has enough by then.
    if (page.length > 120 && (page.length === last || (last > 0 && page.length > 20000))) {
      out.page = page.slice(0, 80000);
      break;
    }
    last = page.length;
  } else if (look > 5 && /^accounts\.|^login\.|\/(login|log-in|signin|sign-in|sign_in|auth|sso)\b/i.test(bare(shown))) {
    // Left open: the person signs in there.
    out.signIn = true;
    break;
  }
  await pause();
}
nodeRepl.write("COLLABCORE " + JSON.stringify(out));
