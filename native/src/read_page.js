// Only looks: it never clicks, types or closes. The tab stays open, because a click on Close could hit another tab.
// Element names come in the Mac's language, so it goes by addresses and structure, never by names.
const want = new URL(__URL__);
const out = { page: null, title: "", signIn: false, why: "Chrome shows another page." };
const bare = (s) => s.replace(/^[a-z-]+:\/\//, "").replace(/^www\./, "");
const parse = (s) => { try { return new URL("https://" + bare(s)); } catch { return null; } };
const path = (u) => u.pathname.replace(/\/$/, "");
const ours = (shown) => {
  const u = parse(shown);
  const w = parse(want.href);
  if (!u || u.host !== w.host || !(path(u) === path(w) || path(u).startsWith(path(w) + "/"))) return false;
  return [...w.searchParams].every(([k, v]) => /^(usp|tab|utm_.*)$/.test(k) || u.searchParams.get(k) === v);
};
const depth = (l) => l.match(/^\t*/)[0].length;
const attr = (l, name) => (l.split(`, ${name}: `)[1] ?? "").split(/, [A-Z][A-Za-z ]*: |, Secondary/)[0].trim();
const end = Date.now() + 45000;
for (let look = 0, last = -1, missed = 0, app; Date.now() < end; look++) {
  let lines;
  try {
    app ??= await cua.getApp("Google Chrome");
    lines = (await app.getAXState({ emit: false, disableDiffing: true })).split("\n");
    missed = 0;
  } catch (e) {
    // One failed look (the person uses Chrome too) is not the end. Two in a row: computer use itself does not answer.
    out.why = String(e?.message ?? e).split("\n")[0].slice(0, 200);
    if (++missed === 2) break;
    await new Promise((r) => setTimeout(r, 500));
    continue;
  }
  // The window row has the active tab's address, and the page is the row deeper down with the same one.
  const top = lines.findIndex((l) => /^0 /.test(l));
  const url = attr(lines[top] ?? "", "URL");
  const at = lines.findIndex((l) => depth(l) > 1 && url && attr(l, "URL") === url);
  // A long page gives a cut address there. The address bar, above the page, has it in full.
  const bar = lines.slice(0, Math.max(at, 0)).map((l) => attr(l, "Value"));
  const shown = url.endsWith("…") ? (bar.find(ours) ?? "") : url;
  if (at >= 0 && ours(shown)) {
    let stop = at + 1;
    while (stop < lines.length && (!/^\t*\d+ /.test(lines[stop]) || depth(lines[stop]) > depth(lines[at]))) stop++;
    const page = lines.slice(at + 1, stop).join("\n");
    // Two looks with the same length: the page has settled. A long page is slow to read and has enough by then.
    if (page.length > 40 && (page.length === last || (last > 0 && page.length > 20000))) {
      out.page = page.slice(0, 80000);
      out.title = (lines[0].match(/^Window: "(.*)", App: /) ?? ["", ""])[1].replace(/ [-–—] Google Chrome.*$/, "");
      break;
    }
    last = page.length;
  } else if (look > 5 && /^accounts\.|^login\.|\/(login|log-in|signin|sign-in|sign_in|auth|sso)\b/i.test(bare(url))) {
    // Left open: the person signs in there.
    out.signIn = true;
    break;
  }
  await new Promise((r) => setTimeout(r, 500));
}
nodeRepl.write("COLLABCORE " + JSON.stringify(out));
