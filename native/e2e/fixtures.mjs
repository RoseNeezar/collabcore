// Test fixtures for the CollabCore context ingest e2e. No network, no private data.
// - makePng: a small generated PNG.
// - createNotionTree: a fake Notion workspace of about 50 nested pages, with edit controls.
// - createFigmaFile: a fake Figma file with frames, input controls and comments, with edit controls.
// - makeEmlFixtures: three .eml files written into a temp dir.
// fake-mcp.mjs serves the first three over MCP and HTTP. The EML files are read by the app as dropped files.
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";

// ---------- PNG ----------

const CRC_TABLE = (() => {
  const t = new Int32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c;
  }
  return t;
})();

function crc32(buf) {
  let c = -1;
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
}

/** A valid RGB PNG, w x h pixels, one colour with a darker line every 8 rows. `seed` picks the colour. */
export function makePng(w = 40, h = 80, seed = "default") {
  const d = createHash("md5").update(String(seed)).digest();
  const rgb = [100 + (d[0] % 120), 100 + (d[1] % 120), 100 + (d[2] % 120)];
  const rows = [];
  for (let y = 0; y < h; y++) {
    const row = Buffer.alloc(1 + w * 3);
    const f = y % 8 === 0 ? 0.7 : 1;
    for (let x = 0; x < w; x++) {
      row[1 + x * 3] = Math.round(rgb[0] * f);
      row[2 + x * 3] = Math.round(rgb[1] * f);
      row[3 + x * 3] = Math.round(rgb[2] * f);
    }
    rows.push(row);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // colour type RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", zlib.deflateSync(Buffer.concat(rows))),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}


// A 5x7 bitmap font (capitals, digits and a few signs) so a fixture image holds real, readable text for a vision model.
const FONT = {
  A: ["01110", "10001", "10001", "11111", "10001", "10001", "10001"], B: ["11110", "10001", "10001", "11110", "10001", "10001", "11110"],
  C: ["01110", "10001", "10000", "10000", "10000", "10001", "01110"], D: ["11110", "10001", "10001", "10001", "10001", "10001", "11110"],
  E: ["11111", "10000", "10000", "11110", "10000", "10000", "11111"], F: ["11111", "10000", "10000", "11110", "10000", "10000", "10000"],
  G: ["01110", "10001", "10000", "10111", "10001", "10001", "01111"], H: ["10001", "10001", "10001", "11111", "10001", "10001", "10001"],
  I: ["01110", "00100", "00100", "00100", "00100", "00100", "01110"], J: ["00111", "00010", "00010", "00010", "00010", "10010", "01100"],
  K: ["10001", "10010", "10100", "11000", "10100", "10010", "10001"], L: ["10000", "10000", "10000", "10000", "10000", "10000", "11111"],
  M: ["10001", "11011", "10101", "10101", "10001", "10001", "10001"], N: ["10001", "11001", "10101", "10011", "10001", "10001", "10001"],
  O: ["01110", "10001", "10001", "10001", "10001", "10001", "01110"], P: ["11110", "10001", "10001", "11110", "10000", "10000", "10000"],
  Q: ["01110", "10001", "10001", "10001", "10101", "10010", "01101"], R: ["11110", "10001", "10001", "11110", "10100", "10010", "10001"],
  S: ["01111", "10000", "10000", "01110", "00001", "00001", "11110"], T: ["11111", "00100", "00100", "00100", "00100", "00100", "00100"],
  U: ["10001", "10001", "10001", "10001", "10001", "10001", "01110"], V: ["10001", "10001", "10001", "10001", "10001", "01010", "00100"],
  W: ["10001", "10001", "10001", "10101", "10101", "10101", "01010"], X: ["10001", "10001", "01010", "00100", "01010", "10001", "10001"],
  Y: ["10001", "10001", "01010", "00100", "00100", "00100", "00100"], Z: ["11111", "00001", "00010", "00100", "01000", "10000", "11111"],
  0: ["01110", "10001", "10011", "10101", "11001", "10001", "01110"], 1: ["00100", "01100", "00100", "00100", "00100", "00100", "01110"],
  2: ["01110", "10001", "00001", "00010", "00100", "01000", "11111"], 3: ["11110", "00001", "00001", "01110", "00001", "00001", "11110"],
  4: ["00010", "00110", "01010", "10010", "11111", "00010", "00010"], 5: ["11111", "10000", "11110", "00001", "00001", "10001", "01110"],
  6: ["00110", "01000", "10000", "11110", "10001", "10001", "01110"], 7: ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
  8: ["01110", "10001", "10001", "01110", "10001", "10001", "01110"], 9: ["01110", "10001", "10001", "01111", "00001", "00010", "01100"],
  ":": ["00000", "00100", "00100", "00000", "00100", "00100", "00000"], ".": ["00000", "00000", "00000", "00000", "00000", "01100", "01100"],
  ",": ["00000", "00000", "00000", "00000", "01100", "00100", "01000"], "-": ["00000", "00000", "00000", "11111", "00000", "00000", "00000"],
  " ": ["00000", "00000", "00000", "00000", "00000", "00000", "00000"],
};

/** A PNG with dark text on white: one entry of `lines` per line, drawn in capitals at `scale` pixels per font dot. */
export function makeTextPng(lines, scale = 4) {
  const cols = Math.max(...lines.map((l) => l.length));
  const pad = 4 * scale;
  const w = cols * 6 * scale + pad * 2;
  const h = lines.length * 10 * scale + pad * 2;
  const px = Buffer.alloc(w * h, 255);
  lines.forEach((line, row) => {
    [...line.toUpperCase()].forEach((ch, col) => {
      const g = FONT[ch] || FONT[" "];
      for (let gy = 0; gy < 7; gy++)
        for (let gx = 0; gx < 5; gx++) {
          if (g[gy][gx] !== "1") continue;
          for (let dy = 0; dy < scale; dy++)
            for (let dx = 0; dx < scale; dx++) px[(pad + row * 10 * scale + gy * scale + dy) * w + pad + col * 6 * scale + gx * scale + dx] = 20;
        }
    });
  });
  const rows = [];
  for (let y = 0; y < h; y++) {
    const r = Buffer.alloc(1 + w * 3);
    for (let x = 0; x < w; x++) r[1 + x * 3] = r[2 + x * 3] = r[3 + x * 3] = px[y * w + x];
    rows.push(r);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", zlib.deflateSync(Buffer.concat(rows))),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

// ---------- Notion tree ----------

const NOTION_BASE_MS = Date.parse("2026-12-01T09:00:00.000Z");

function notionId(slug) {
  return createHash("sha1").update(`collabcore-tree:${slug}`).digest("hex").slice(0, 32);
}

function notionUrl(title, id) {
  const slug = title.replace(/[^A-Za-z0-9]+/g, "-").replace(/^-|-$/g, "");
  return `https://www.notion.so/${slug}-${id}`;
}

/** Contract names of one page by the contract rule: "POST /quotes" and "POST /quotes > amount". Sorted, unique. */
function contractNames(endpoints) {
  const out = new Set();
  for (const e of endpoints || []) {
    out.add(`${e.method} ${e.path}`);
    for (const f of [...e.request, ...e.response]) out.add(`${e.method} ${e.path} > ${f}`);
  }
  return [...out].sort();
}

const AREAS = [
  { title: "Quotes", slug: "quotes", topics: ["Rating factors", "Discount rules", "Quote expiry", "Broker notes", "Referral flow", "Quote PDF layout", "Rate table updates"] },
  { title: "Policies", slug: "policies", topics: ["Policy lifecycle", "Renewal rules", "Cancellation terms", "Endorsements", "Document templates", "Grace periods"] },
  { title: "Payments", slug: "payments", topics: ["Card handling", "Refund policy", "Instalment plans", "Failed payment retries", "Reconciliation job"] },
  { title: "Claims", slug: "claims", topics: ["First notice of loss", "Assessor assignment", "Fraud signals", "Settlement limits", "Photo evidence rules", "Appeal process"] },
  { title: "Identity", slug: "identity", topics: ["Sign-in methods", "Session length", "Role matrix", "Audit log retention", "Consent records", "Password reset"] },
  { title: "Underwriting", slug: "underwriting", topics: ["Risk bands", "Referral thresholds", "Manual review queue", "Exclusions list", "Appetite guide"] },
];

const QUOTE_API = [
  { method: "POST", path: "/quotes", request: ["vehicleYear", "coverType", "amount"], response: ["quoteId", "premium"] },
  { method: "GET", path: "/quotes/{id}", request: [], response: ["quoteId", "premium", "status"] },
];

/** `small`: only the root, Quotes, Quotes API and the two near-duplicate final specs (one summary batch). */
export function createNotionTree({ small = false } = {}) {
  let tick = 7 * 24 * 60; // the live clock starts 7 days after the base, so every initial time is older
  const clock = () => new Date(NOTION_BASE_MS + tick++ * 60_000).toISOString();
  let seq = 0;
  let commentSeq = 0;
  const pages = new Map(); // id -> page
  const comments = []; // { id, pageId, author, createdTime, text, resolved }

  // Attachment files the fake serves at <fileOrigin>/files/<name>. The fake sets fileOrigin once it listens.
  const files = new Map(); // name -> { mime, bytes }
  function add({ slug, title, parentId, body, endpoints = null, editedAt, kind = "page" }) {
    const id = notionId(slug);
    const page = { id, slug, title, parentId, body, endpoints, kind, attachments: [], editedAt: editedAt ?? new Date(NOTION_BASE_MS + seq * 60_000).toISOString(), deleted: false, order: seq++ };
    pages.set(id, page);
    return page;
  }

  const root = add({ slug: "root", title: "Platform docs", parentId: null, body: "Entry page for the platform documentation. UNIQUE_ROOT_V1" });
  let n = 0;
  for (const area of small ? AREAS.filter((a) => a.slug === "quotes").map((a) => ({ ...a, topics: [] })) : AREAS) {
    const areaPage = add({ slug: area.slug, title: area.title, parentId: root.id, body: `Overview of the ${area.title} area. UNIQUE_AREA_${area.slug.toUpperCase()}_V1` });
    const api = area.slug === "quotes" ? QUOTE_API : [
      { method: "POST", path: `/${area.slug}`, request: [`${area.slug}Ref`, "amount"], response: ["id", "status"] },
      { method: "GET", path: `/${area.slug}/{id}`, request: [], response: ["id", "status"] },
    ];
    add({ slug: `${area.slug}-api`, title: `${area.title} API`, parentId: areaPage.id, body: `OpenAPI notes for the ${area.title} service. UNIQUE_${area.slug.toUpperCase()}_API_V1`, endpoints: structuredClone(api) });
    for (const topic of area.topics) {
      n += 1;
      const s = `${area.slug}-${topic.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
      add({ slug: s, title: topic, parentId: areaPage.id, body: `${topic} for ${area.title}. Rule ${n}: the team reviews this page every ${n % 5 + 2} weeks. UNIQUE_${s.toUpperCase().replace(/-/g, "_")}_V1` });
    }
  }
  // Two near-duplicate "final spec" pages under Quotes. Same endpoints, nearly the same words.
  const quotes = pages.get(notionId("quotes"));
  const dupBody = (tag) => `This is the final spec for the quote service. Quotes expire after 30 days. Brokers may request a re-quote once. ${tag}`;
  const dupA = add({ slug: "final-spec", title: "Quote API final spec", parentId: quotes.id, body: dupBody("UNIQUE_FINAL_SPEC_A_V1"), endpoints: structuredClone(QUOTE_API) });
  const dupB = add({ slug: "final-spec-v2", title: "Quote API - FINAL spec v2", parentId: quotes.id, body: dupBody("UNIQUE_FINAL_SPEC_B_V1"), endpoints: structuredClone(QUOTE_API) });

  function seedComment(pageId, author, text, createdTime, resolved = false) {
    comments.push({ id: `cmt${String(++commentSeq).padStart(3, "0")}`, pageId, author, createdTime, text, resolved });
  }
  seedComment(pages.get(notionId("quotes-api")).id, "Dana Reyes", "Should POST /quotes accept a currency field?", "2026-12-03T11:00:00.000Z");
  seedComment(dupB.id, "Priya Shah", "Which of the two final specs is the real one?", "2026-12-04T09:30:00.000Z");
  if (!small) seedComment(pages.get(notionId("payments-refund-policy")).id, "Lee Park", "Refunds over 500 need a second approver.", "2026-12-05T14:00:00.000Z", true);

  const live = () => [...pages.values()].filter((p) => !p.deleted).sort((a, b) => a.order - b.order);
  const need = (id) => {
    const p = pages.get(id);
    if (!p || p.deleted) throw new Error(`no live page ${id}`);
    return p;
  };
  const childrenOf = (id) => live().filter((p) => p.parentId === id);

  function descendantsOf(id) {
    const out = [];
    for (const c of childrenOf(id)) out.push(c, ...descendantsOf(c.id));
    return out;
  }

  const tree = {
    fileOrigin: "http://127.0.0.1",
    files,
    rootId: root.id,
    rootUrl: notionUrl(root.title, root.id),
    /** Ids of the two near-duplicate pages. */
    duplicateIds: [dupA.id, dupB.id],
    /** Id by exact title (live pages only). */
    idByTitle: (title) => live().find((p) => p.title === title)?.id ?? null,
    get: (id) => pages.get(id) ?? null,
    isLive: (id) => Boolean(pages.get(id) && !pages.get(id).deleted),
    /** All live pages in tree order: { id, title, parentId, url, editedAt }. */
    list: () => live().map((p) => ({ id: p.id, title: p.title, parentId: p.parentId, url: notionUrl(p.title, p.id), editedAt: p.editedAt })),
    childrenOf: (id) => childrenOf(id).map((p) => p.id),
    descendantIds: (id) => descendantsOf(id).map((p) => p.id),
    urlOf: (id) => notionUrl(pages.get(id).title, id),
    /**
     * The page text inside notion-fetch's `text`, after its first line ("Here is the result of "fetch" for the Page with URL
     * ... as of ...:"), in Notion-flavored Markdown: the page wrapped in <page url>, its title in <properties>, then <content>
     * with the body, endpoint sections, <image source>/<pdf source> attachments, and one <page url="...">Title</page> per
     * live sub-page or <database url="..." inline="false">Title</database> per child database.
     * A database renders as <database url> with a <data-source url="collection://..."> block.
     */
    render(id) {
      const p = need(id);
      const url = notionUrl(p.title, p.id);
      if (p.kind === "database") {
        return [`<database url="${url}" inline="false">`, "<properties>", JSON.stringify({ title: p.title }), "</properties>", `<data-source url="collection://${p.id}">`, p.body, "</data-source>", "</database>"].join("\n");
      }
      const parts = [`<page url="${url}">`, "<properties>", JSON.stringify({ title: p.title }), "</properties>", "<content>", p.body];
      for (const e of p.endpoints || []) {
        parts.push(`## ${e.method} ${e.path}`, `Request fields: ${e.request.join(", ") || "none"}`, `Response fields: ${e.response.join(", ") || "none"}`);
      }
      for (const a of p.attachments) parts.push(`<${a.kind} source="${tree.fileOrigin}/files/${a.name}">${a.caption}</${a.kind}>`);
      for (const k of childrenOf(id)) {
        const ku = notionUrl(k.title, k.id);
        parts.push(k.kind === "database" ? `<database url="${ku}" inline="false">${k.title}</database>` : `<page url="${ku}">${k.title}</page>`);
      }
      parts.push("</content>", "</page>");
      return parts.join("\n");
    },
    /** Add an image or PDF file to a page. `kind` is "image" or "pdf". The page's edit time moves. */
    addAttachment(pageId, { kind, name, caption, bytes }) {
      const p = need(pageId);
      files.set(name, { mime: kind === "pdf" ? "application/pdf" : "image/png", bytes });
      p.attachments.push({ kind, name, caption });
      p.editedAt = clock();
    },
    /** Add a child database (fetched as a node; its rows are not modelled). The parent's edit time moves. */
    addDatabase(parentId, title, body) {
      const parent = need(parentId);
      const page = add({ slug: `db-${seq}-${title}`, title, parentId, body, kind: "database", editedAt: clock() });
      parent.editedAt = clock();
      return page.id;
    },
    /** Sorted contract names of a page. Empty for a page with no endpoints. */
    contractsOf: (id) => contractNames(need(id).endpoints),
    commentsOf: (id) => comments.filter((c) => c.pageId === id),

    // --- controls (each edit moves the page's edit time forward) ---
    /** Replace the body text of a page. New edit time. Contracts stay the same. */
    editPage(id, newBody) {
      const p = need(id);
      p.body = newBody;
      p.editedAt = clock();
      return p.editedAt;
    },
    /** Add a field to an endpoint of an API page. `where` is "request" or "response". */
    addField(id, endpoint, field, where = "request") {
      const p = need(id);
      const e = p.endpoints.find((x) => `${x.method} ${x.path}` === endpoint);
      if (!e) throw new Error(`no endpoint ${endpoint} on ${p.title}`);
      e[where].push(field);
      p.editedAt = clock();
      return p.editedAt;
    },
    removeField(id, endpoint, field) {
      const p = need(id);
      const e = p.endpoints.find((x) => `${x.method} ${x.path}` === endpoint);
      if (!e) throw new Error(`no endpoint ${endpoint} on ${p.title}`);
      e.request = e.request.filter((f) => f !== field);
      e.response = e.response.filter((f) => f !== field);
      p.editedAt = clock();
      return p.editedAt;
    },
    addEndpoint(id, endpoint, { request = [], response = [] } = {}) {
      const p = need(id);
      const [method, ...rest] = endpoint.split(" ");
      p.endpoints = p.endpoints || [];
      p.endpoints.push({ method, path: rest.join(" "), request, response });
      p.editedAt = clock();
      return p.editedAt;
    },
    removeEndpoint(id, endpoint) {
      const p = need(id);
      p.endpoints = (p.endpoints || []).filter((x) => `${x.method} ${x.path}` !== endpoint);
      p.editedAt = clock();
      return p.editedAt;
    },
    /** Add a child page. The parent's edit time also moves (Notion does this when a sub-page is added). Returns the new id. */
    addChild(parentId, title, body, endpoints = null) {
      const parent = need(parentId);
      const page = add({ slug: `added-${seq}-${title}`, title, parentId, body, endpoints, editedAt: clock() });
      parent.editedAt = clock();
      return page.id;
    },
    /** Delete a page and its sub-pages. The parent's edit time moves. */
    deletePage(id) {
      const p = need(id);
      const parent = pages.get(p.parentId);
      for (const d of [p, ...descendantsOf(id)]) d.deleted = true;
      if (parent) parent.editedAt = clock();
    },
    /** Add a comment to a page. A comment does NOT move the page's edit time. Returns the comment id. */
    addComment(pageId, { author = "Dana Reyes", text, resolved = false } = {}) {
      need(pageId);
      const c = { id: `cmt${String(++commentSeq).padStart(3, "0")}`, pageId, author, createdTime: clock(), text, resolved };
      comments.push(c);
      return c.id;
    },
  };
  return tree;
}

/** A one-page PDF whose text layer holds `lines` (Helvetica, real text a PDF reader extracts). */
export function makePdf(lines) {
  const esc = (s) => s.replace(/[\\()]/g, (c) => `\\${c}`);
  const stream = `BT /F1 18 Tf 72 720 Td 24 TL ${lines.map((l) => `(${esc(l)}) Tj T*`).join(" ")} ET`;
  const objs = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    `<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream`,
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  let out = "%PDF-1.4\n";
  const offsets = [];
  objs.forEach((o, i) => {
    offsets.push(Buffer.byteLength(out));
    out += `${i + 1} 0 obj\n${o}\nendobj\n`;
  });
  const xref = Buffer.byteLength(out);
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n${offsets.map((o) => `${String(o).padStart(10, "0")} 00000 n \n`).join("")}`;
  out += `trailer\n<< /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, "latin1");
}

// ---------- Google Drive folder ----------

const DRIVE_BASE_MS = Date.parse("2026-12-02T10:00:00.000Z");
const FOLDER = "application/vnd.google-apps.folder";
const GDOC = "application/vnd.google-apps.document";

/**
 * A Drive folder tree for the fake Google Drive MCP: a root folder, one sub-folder, and Google Docs with markdown text.
 * File ids look like Drive ids (33 characters). A spreadsheet sits in the root to show that the map skips non-Docs.
 */
export function createDriveTree() {
  let tick = 0;
  const clock = () => new Date(DRIVE_BASE_MS + 7 * 24 * 3600_000 + tick++ * 60_000).toISOString();
  const files = new Map(); // id -> { id, title, mimeType, parentId, content, modifiedTime, trashed }
  let seq = 0;
  const idOf = (slug) => `1${createHash("sha1").update(`collabcore-drive:${slug}`).digest("base64url").slice(0, 32)}`;
  const add = (slug, title, mimeType, parentId, content = "") => {
    const id = idOf(slug);
    files.set(id, { id, title, mimeType, parentId, content, modifiedTime: new Date(DRIVE_BASE_MS + seq++ * 60_000).toISOString(), trashed: false });
    return id;
  };
  const root = add("root", "Mobile app specs", FOLDER, null);
  const onboarding = add("onboarding", "Onboarding", FOLDER, root);
  add("overview", "App overview", GDOC, root, "# App overview\n\nThe mobile app sells car cover in three steps. UNIQUE_DRIVE_OVERVIEW_V1\n");
  add("sheet", "Pricing sheet", "application/vnd.google-apps.spreadsheet", root, "a,b\n1,2\n");
  add("signup", "Sign-up flow", GDOC, onboarding, "# Sign-up flow\n\nA new user signs up with email and a one-time code. UNIQUE_DRIVE_SIGNUP_V1\n\n## POST /signup\nRequest fields: email\nResponse fields: userId\n");
  add("kyc", "Identity check", GDOC, onboarding, "# Identity check\n\nThe app checks a driving licence photo before the first quote. UNIQUE_DRIVE_KYC_V1\n");
  const live = () => [...files.values()].filter((f) => !f.trashed);
  const link = (f) => (f.mimeType === FOLDER ? `https://drive.google.com/drive/folders/${f.id}` : f.mimeType === GDOC ? `https://docs.google.com/document/d/${f.id}/edit` : `https://docs.google.com/spreadsheets/d/${f.id}/edit`);
  return {
    rootId: root,
    rootUrl: `https://drive.google.com/drive/folders/${root}`,
    FOLDER,
    GDOC,
    get: (id) => files.get(id) ?? null,
    link,
    /** Live files in creation order: { id, title, mimeType, parentId, modifiedTime, url }. */
    list: () => live().map((f) => ({ id: f.id, title: f.title, mimeType: f.mimeType, parentId: f.parentId, modifiedTime: f.modifiedTime, url: link(f) })),
    childrenOf: (id) => live().filter((f) => f.parentId === id),
    /** Replace a Doc's text. Its modifiedTime moves. */
    editDoc(id, content) {
      const f = files.get(id);
      f.content = content;
      f.modifiedTime = clock();
    },
  };
}

// ---------- Figma file ----------

const FIGMA_BASE_MS = Date.parse("2026-12-01T08:00:00.000Z");

export function createFigmaFile(getOrigin = () => "http://127.0.0.1") {
  const fileKey = "FIGKEY123";
  const name = "Quote flow";
  let version = 1;
  let tick = 7 * 24 * 60;
  let lastModified = new Date(FIGMA_BASE_MS).toISOString();
  const clock = () => new Date(FIGMA_BASE_MS + tick++ * 60_000).toISOString();
  const pages = [{ id: "0:1", name: "Quote" }];
  const frames = [
    { id: "1:10", pageId: "0:1", name: "Vehicle details", x: 0, y: 0, w: 390, h: 844, rev: 0, deleted: false, controls: [{ kind: "input", label: "Vehicle year" }, { kind: "select", label: "Cover type" }] },
    { id: "1:11", pageId: "0:1", name: "Driver details", x: 450, y: 0, w: 390, h: 844, rev: 0, deleted: false, controls: [{ kind: "input", label: "Driver age" }, { kind: "input", label: "Licence number" }] },
    { id: "1:12", pageId: "0:1", name: "Quote summary", x: 900, y: 0, w: 390, h: 844, rev: 0, deleted: false, controls: [] },
    { id: "1:13", pageId: "0:1", name: "Payment", x: 1350, y: 0, w: 390, h: 844, rev: 0, deleted: false, controls: [{ kind: "input", label: "Card number" }, { kind: "input", label: "Card expiry" }] },
  ];
  let commentSeq = 0;
  const comments = [];
  function seed(c) {
    comments.push({ id: `fc${++commentSeq}`, parent_id: "", user: { handle: c.author, id: `u-${c.author.toLowerCase().replace(/\W+/g, "")}` }, created_at: c.at, resolved_at: c.resolvedAt ?? null, message: c.message, client_meta: c.parent ? undefined : { node_id: c.nodeId, node_offset: c.offset ?? { x: 40, y: 120 } }, order_id: String(commentSeq) });
    if (c.parent) comments[comments.length - 1].parent_id = c.parent;
  }
  seed({ author: "Dana Reyes", at: "2026-12-02T10:00:00Z", message: "Should the vehicle year be mandatory?", nodeId: "1:10", offset: { x: 60, y: 140 } });
  seed({ author: "Lee Park", at: "2026-12-03T09:00:00Z", message: "I think so, but we are waiting for product.", parent: "fc1" });
  seed({ author: "Dana Reyes", at: "2026-12-03T15:00:00Z", message: "Do we need the licence number here, or only at the payment step?", nodeId: "1:11", offset: { x: 80, y: 300 } });
  seed({ author: "Sam Ortiz", at: "2026-12-04T12:00:00Z", message: "Do we store the card number? Ask legal.", nodeId: "1:13", offset: { x: 50, y: 200 } });
  seed({ author: "Lee Park", at: "2026-12-04T13:00:00Z", message: "Is this summary layout final?", nodeId: "1:12", offset: { x: 100, y: 400 }, resolvedAt: "2026-12-05T08:00:00Z" });

  const live = () => frames.filter((f) => !f.deleted);
  const need = (id) => {
    const f = frames.find((x) => x.id === id && !x.deleted);
    if (!f) throw new Error(`no live frame ${id}`);
    return f;
  };
  const bump = () => {
    version += 1;
    lastModified = clock();
  };
  const ctl = (c) => `${c.kind}: ${c.label}`;
  const normId = (id) => String(id || "").replace(/-/g, ":");

  return {
    fileKey,
    name,
    fileUrl: `https://www.figma.com/design/${fileKey}/${name.replace(/\W+/g, "-")}`,
    get version() {
      return version;
    },
    get lastModified() {
      return lastModified;
    },
    pages: () => pages.map((p) => ({ ...p, frames: live().filter((f) => f.pageId === p.id).map((f) => f.id) })),
    frameIds: () => live().map((f) => f.id),
    hasFrame: (id) => live().some((f) => f.id === normId(id)),
    normId,
    comments: () => comments.map((c) => structuredClone(c)),
    /** Sorted control names of a frame, such as "input: Vehicle year". */
    contractsOf: (id) => need(normId(id)).controls.map(ctl).sort(),
    /** get_metadata text: file with version, pages and frames. */
    metadataXml() {
      const lines = [`<file key="${fileKey}" name="${name}" url="${this.fileUrl}" version="${version}" lastModified="${lastModified}">`];
      for (const p of pages) {
        lines.push(`  <page id="${p.id}" name="${p.name}">`);
        for (const f of live().filter((x) => x.pageId === p.id)) {
          lines.push(`    <frame id="${f.id}" name="${f.name}" x="${f.x}" y="${f.y}" width="${f.w}" height="${f.h}" />`);
        }
        lines.push("  </page>");
      }
      lines.push("</file>");
      return lines.join("\n");
    },
    /** get_design_context text for one frame: layers, input controls, and a visual style that the visual-only bump changes. */
    designContext(id) {
      const f = need(normId(id));
      const lines = [`<frame id="${f.id}" name="${f.name}" width="${f.w}" height="${f.h}">`, `  <text>${f.name}</text>`];
      f.controls.forEach((c, i) => lines.push(`  <${c.kind} id="${f.id}:c${i + 1}" label="${c.label}" />`));
      lines.push(`  <button id="${f.id}:cta" radius="${4 + f.rev * 4}">Continue</button>`, "</frame>");
      return lines.join("\n");
    },
    /** get_metadata text for one frame (nodeId): the frame and its layers with bounds; child x and y are relative to the frame. */
    frameMetadataXml(id) {
      const f = need(normId(id));
      const lines = [`<frame id="${f.id}" name="${f.name}" x="${f.x}" y="${f.y}" width="${f.w}" height="${f.h}">`, `  <text id="${f.id}:title" name="Title" x="24" y="24" width="342" height="40" />`];
      f.controls.forEach((c, i) => lines.push(`  <${c.kind} id="${f.id}:c${i + 1}" name="${c.label}" x="24" y="${100 + i * 72}" width="342" height="56" />`));
      lines.push(`  <button id="${f.id}:cta" name="Continue" x="24" y="380" width="342" height="56" />`, "</frame>");
      return lines.join("\n");
    },
    /** PNG bytes for a frame image. The colour depends on the visual revision and on the controls. */
    imagePng(id) {
      const f = need(normId(id));
      return makePng(39, 84, `${f.id}|${f.rev}|${f.controls.map(ctl).sort().join(",")}`);
    },
    imageUrl: (id) => `${getOrigin()}/img/${fileKey}/${normId(id).replace(":", "-")}.png?v=${version}`,

    // --- controls (each one moves the file version forward by 1) ---
    /** New version where only the look of a frame changes. Control names stay the same. */
    bumpVisualOnly(frameId = "1:10") {
      need(normId(frameId)).rev += 1;
      bump();
      return version;
    },
    /** New version where a frame gets new input controls. `labels` are "kind: label" strings. */
    bumpAddInputs(frameId = "1:11", labels = ["input: Employer name", "select: Marital status"]) {
      const f = need(normId(frameId));
      for (const l of labels) {
        const [kind, ...rest] = l.split(": ");
        f.controls.push({ kind, label: rest.join(": ") });
      }
      bump();
      return version;
    },
    /** Delete a frame. Its comments stay in the file and point at a node that is gone. Default: the Payment frame, which has a comment. */
    deleteFrame(frameId = "1:13") {
      need(normId(frameId)).deleted = true;
      bump();
      return version;
    },
    /** Add a comment (or a reply when parentId is set). Does not change the version. Returns the comment id. */
    addComment({ nodeId = "1:10", message, author = "Dana Reyes", parentId = "", at } = {}) {
      const c = { id: `fc${++commentSeq}`, parent_id: parentId, user: { handle: author, id: `u-${author.toLowerCase().replace(/\W+/g, "")}` }, created_at: at || clock(), resolved_at: null, message, order_id: String(commentSeq) };
      if (!parentId) c.client_meta = { node_id: normId(nodeId), node_offset: { x: 40, y: 120 } };
      comments.push(c);
      return c.id;
    },
    resolveComment(id) {
      const c = comments.find((x) => x.id === id);
      if (!c) throw new Error(`no comment ${id}`);
      c.resolved_at = clock();
    },
  };
}

// ---------- EML files ----------

/** Constants that tests compare against. The fake agent returns these, because no model reads the files in the fake. */
export const EML = {
  // Thread 1 answers the Figma comment "Should the vehicle year be mandatory?" (comment fc1 in createFigmaFile).
  answer: {
    file: "answers-figma-comment.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-09T10:15:00Z",
    answerQuote: "Yes, vehicle year is mandatory on the Vehicle details screen.",
    questionQuote: "Is vehicle year mandatory on the Vehicle details screen?",
    answersFigmaCommentId: "fc1",
  },
  // Thread 2 ends with a bare "yes" under three questions from three people.
  ambiguous: {
    file: "ambiguous-yes.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-10T08:05:00Z",
    answerQuote: "yes",
    questions: [
      { author: "Dana Reyes", quote: "Do we show the quote before the card step?" },
      { author: "Lee Park", quote: "Should the licence number move to the payment step?" },
      { author: "Sam Ortiz", quote: "Can brokers request a second re-quote?" },
    ],
  },
  // Thread 3: the only answer is the text inside the attached PNG.
  png: {
    file: "answer-in-png.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-11T13:40:00Z",
    attachmentName: "decision.png",
    /** What the image says. The body of the email does not say it. */
    imageText: "Decision 11 Dec: the licence number moves to the Payment step.",
    imageSummary: "Screenshot of a decision note about the licence number field.",
    bodyText: "See the screenshot for the decision.",
    questionQuote: "Where should the licence number go?",
    answersFigmaCommentId: "fc3",
  },
};

function crlf(lines) {
  return lines.join("\r\n") + "\r\n";
}

function quoted(lines) {
  return lines.map((l) => `> ${l}`);
}

/** Writes the three .eml files into `dir` (a new temp dir when omitted). Returns { dir, files: { answer, ambiguous, png }, EML }. */
export function makeEmlFixtures(dir) {
  const target = dir || fs.mkdtempSync(path.join(os.tmpdir(), "collabcore-eml-"));
  fs.mkdirSync(target, { recursive: true });
  const rfcDate = (iso) => new Date(iso).toUTCString().replace("GMT", "+0000");

  const a = EML.answer;
  const answer = crlf([
    `From: ${a.from}`,
    "To: Dana Reyes <dana@example.com>",
    "Subject: Re: Quote flow - vehicle year",
    `Date: ${rfcDate(a.date)}`,
    "Message-ID: <answer-1@example.com>",
    "In-Reply-To: <ask-1@example.com>",
    "References: <ask-1@example.com>",
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "",
    "Hi Dana,",
    "",
    a.answerQuote,
    "We reject quotes without it.",
    "",
    "Priya",
    "",
    "On Wed, 9 Dec 2026 at 09:30, Dana Reyes <dana@example.com> wrote:",
    ...quoted([`Priya, quick check on the quote flow. ${a.questionQuote}`, "It is the same question I left in Figma on 2 Dec."]),
  ]);

  const b = EML.ambiguous;
  const ambiguous = crlf([
    `From: ${b.from}`,
    "To: Quote flow team <team@example.com>",
    "Subject: Re: Quote flow - open questions",
    `Date: ${rfcDate(b.date)}`,
    "Message-ID: <amb-4@example.com>",
    "In-Reply-To: <amb-3@example.com>",
    "References: <amb-1@example.com> <amb-2@example.com> <amb-3@example.com>",
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "",
    b.answerQuote,
    "",
    "On Thu, 10 Dec 2026 at 08:00, Sam Ortiz <sam@example.com> wrote:",
    ...quoted([b.questions[2].quote]),
    ">",
    "> On Wed, 9 Dec 2026 at 17:20, Lee Park <lee@example.com> wrote:",
    ...quoted(quoted([b.questions[1].quote])),
    ">",
    "> On Wed, 9 Dec 2026 at 12:10, Dana Reyes <dana@example.com> wrote:",
    ...quoted(quoted(quoted([b.questions[0].quote]))),
  ]);

  const c = EML.png;
  const boundary = "----=_collabcore_fixture_boundary";
  // The decision text is drawn into the image; the body of the email does not say it.
  const b64 = makeTextPng(["DECISION LOG", "DECISION 11 DEC: THE LICENCE", "NUMBER MOVES TO THE PAYMENT", "STEP."]).toString("base64").replace(/(.{76})/g, "$1\r\n");
  const png = crlf([
    `From: ${c.from}`,
    "To: Dana Reyes <dana@example.com>",
    "Subject: Re: Licence number question",
    `Date: ${rfcDate(c.date)}`,
    "Message-ID: <png-2@example.com>",
    "In-Reply-To: <png-1@example.com>",
    "References: <png-1@example.com>",
    "MIME-Version: 1.0",
    `Content-Type: multipart/mixed; boundary="${boundary}"`,
    "",
    `--${boundary}`,
    "Content-Type: text/plain; charset=utf-8",
    "",
    c.bodyText,
    "",
    "On Thu, 10 Dec 2026 at 16:00, Dana Reyes <dana@example.com> wrote:",
    ...quoted([c.questionQuote]),
    "",
    `--${boundary}`,
    `Content-Type: image/png; name="${c.attachmentName}"`,
    "Content-Transfer-Encoding: base64",
    `Content-Disposition: attachment; filename="${c.attachmentName}"`,
    "",
    b64,
    `--${boundary}--`,
  ]);

  const files = {
    answer: path.join(target, a.file),
    ambiguous: path.join(target, b.file),
    png: path.join(target, c.file),
  };
  fs.writeFileSync(files.answer, answer);
  fs.writeFileSync(files.ambiguous, ambiguous);
  fs.writeFileSync(files.png, png);
  return { dir: target, files, EML };
}

/** Email files for the question ledger scenario: a conflicting answer, and a later update that reverses a decision. */
export const LEDGER_EML = {
  currency: {
    file: "currency-answer.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-12T09:00:00Z",
    quote: "Yes, POST /quotes accepts a currency field. We take EUR only for now.",
  },
  update: {
    file: "requote-update.eml",
    from: "Priya Shah <priya@example.com>",
    quote: "Update from product: brokers can now request a second re-quote. This replaces the earlier rule.",
  },
};

export function makeLedgerEmails(dir, { updateAt = new Date().toISOString() } = {}) {
  fs.mkdirSync(dir, { recursive: true });
  const rfcDate = (iso) => new Date(iso).toUTCString().replace("GMT", "+0000");
  const c = LEDGER_EML.currency;
  const currency = crlf([
    `From: ${c.from}`,
    "To: Dana Reyes <dana@example.com>",
    "Subject: POST /quotes currency",
    `Date: ${rfcDate(c.date)}`,
    "Message-ID: <currency-1@example.com>",
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "",
    c.quote,
  ]);
  const u = LEDGER_EML.update;
  const update = crlf([
    `From: ${u.from}`,
    "To: Quote flow team <team@example.com>",
    "Subject: Re: Quote flow - open questions",
    `Date: ${rfcDate(updateAt)}`,
    "Message-ID: <requote-1@example.com>",
    "In-Reply-To: <amb-4@example.com>",
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "",
    u.quote,
  ]);
  const files = { currency: path.join(dir, c.file), update: path.join(dir, u.file) };
  fs.writeFileSync(files.currency, currency);
  fs.writeFileSync(files.update, update);
  return files;
}

/** Scenario 20: an answer in the second of two screenshots, and a reply that answers only part of a question. */
export const ATT_EML = {
  shots: {
    file: "summary-notes.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-15T09:00:00Z",
    subject: "Quote summary: excess amount",
    bodyText: "Notes from the review are attached.",
    // The first screenshot is about something else; the answer is only in the second.
    first: { name: "logo-notes.png", lines: ["REVIEW NOTES", "THE LOGO COLOUR STAYS BLUE."] },
    second: { name: "summary-decision.png", lines: ["DECISION 15 DEC:", "THE QUOTE SUMMARY SHOWS", "THE EXCESS AMOUNT."] },
  },
  partial: {
    file: "cover-amounts.eml",
    from: "Priya Shah <priya@example.com>",
    date: "2026-12-16T09:00:00Z",
    asker: "Sam Ortiz",
    question: "What are the minimum and the maximum cover amounts for a quote?",
    reply: "The minimum cover amount is 5,000 GBP. We have not decided the maximum yet.",
  },
};

export function makeAttachmentEmails(dir) {
  fs.mkdirSync(dir, { recursive: true });
  const rfcDate = (iso) => new Date(iso).toUTCString().replace("GMT", "+0000");
  const s = ATT_EML.shots;
  const boundary = "----=_collabcore_two_shots";
  const b64 = (png) => png.toString("base64").replace(/(.{76})/g, "$1\r\n");
  const pngs = { first: makeTextPng(s.first.lines), second: makeTextPng(s.second.lines) };
  const part = (a, png) => [`--${boundary}`, `Content-Type: image/png; name="${a.name}"`, "Content-Transfer-Encoding: base64", `Content-Disposition: attachment; filename="${a.name}"`, "", b64(png)];
  const shots = crlf([
    `From: ${s.from}`,
    "To: Quote flow team <team@example.com>",
    `Subject: ${s.subject}`,
    `Date: ${rfcDate(s.date)}`,
    "Message-ID: <shots-1@example.com>",
    "MIME-Version: 1.0",
    `Content-Type: multipart/mixed; boundary="${boundary}"`,
    "",
    `--${boundary}`,
    "Content-Type: text/plain; charset=utf-8",
    "",
    s.bodyText,
    "",
    ...part(s.first, pngs.first),
    ...part(s.second, pngs.second),
    `--${boundary}--`,
  ]);
  const p = ATT_EML.partial;
  const partial = crlf([
    `From: ${p.from}`,
    "To: Sam Ortiz <sam@example.com>",
    "Subject: Re: Cover amounts",
    `Date: ${rfcDate(p.date)}`,
    "Message-ID: <cover-2@example.com>",
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "",
    p.reply,
    "",
    "On Mon, 14 Dec 2026 at 09:00, Sam Ortiz <sam@example.com> wrote:",
    ...quoted([p.question]),
  ]);
  const files = { shots: path.join(dir, s.file), partial: path.join(dir, p.file) };
  fs.writeFileSync(files.shots, shots);
  fs.writeFileSync(files.partial, partial);
  return { files, pngs };
}

/** A fake Linear workspace for the Linear MCP fake. Issues follow Linear's API shape: `identifier`, `state` {name, type},
 * `createdAt`, `completedAt`, and `attachments` that link to the Figma frame. */
export function createLinearWorkspace() {
  const issues = [];
  const find = (key) => {
    const i = issues.find((x) => x.identifier === key || x.id === key);
    if (!i) throw new Error(`no issue ${key}`);
    return i;
  };
  return {
    issues: () => structuredClone(issues),
    get: (key) => structuredClone(issues.find((x) => x.identifier === key || x.id === key) ?? null),
    addIssue({ title, figmaUrl, at = new Date().toISOString() }) {
      const identifier = `ENG-${101 + issues.length}`;
      const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      issues.push({
        id: createHash("sha256").update(identifier).digest("hex").slice(0, 32),
        identifier,
        title,
        description: `Design: ${figmaUrl}`,
        url: `https://linear.app/e2e/issue/${identifier}/${slug}`,
        state: { name: "In Progress", type: "started" },
        priority: 2,
        createdAt: at,
        updatedAt: at,
        completedAt: null,
        attachments: [{ title: "Design", url: figmaUrl, sourceType: "figma" }],
      });
      return identifier;
    },
    close(key, at = new Date().toISOString()) {
      const i = find(key);
      i.state = { name: "Done", type: "completed" };
      i.completedAt = at;
      i.updatedAt = at;
    },
  };
}
