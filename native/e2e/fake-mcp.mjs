// Local test-only remote MCP server for e2e: speaks the exact RFC 9728 + RFC 8414 + RFC 7591 DCR +
// OAuth 2.1 PKCE (S256) + Streamable HTTP JSON-RPC 2.0 protocol used by Notion's official remote MCP.
import http from "node:http";
import { createHash, randomBytes } from "node:crypto";
import { createDriveTree, createFigmaFile, createLinearWorkspace, createNotionTree } from "./fixtures.mjs";

function base64url(buf) {
  return buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function readBody(req) {
  return new Promise((resolve) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
  });
}

export async function startFakeMcpServer(opts = {}) {
  const mode = opts.mode || "notion";
  const disableDcr = Boolean(opts.disableDcr);
  const preRegistered = opts.preRegisteredClient || null;

  const clients = new Map();
  if (preRegistered?.client_id) {
    clients.set(preRegistered.client_id, {
      client_id: preRegistered.client_id,
      client_secret: preRegistered.client_secret || null,
      redirect_uris: preRegistered.redirect_uris || [],
      allowLoopbackAnyPort: Boolean(preRegistered.allowLoopbackAnyPort),
    });
  }
  const codes = new Map();
  const tokens = new Set();
  const refreshTokens = new Map();
  const sessions = new Set();

  let version = 1;
  const control = {
    failSearch: false,
    failFetch: false,
    bumpVersion() {
      version += 1;
    },
    expireAccessTokens() {
      tokens.clear();
    },
    stats: {
      registrations: 0,
      authorizations: 0,
      tokenExchanges: 0,
      tokenRefreshes: 0,
      searches: 0,
      fetches: 0,
      // New counters. `resetCounts()` zeroes only these.
      perTool: {}, // tool name -> calls (every tools/call, any mode)
      pageFetches: {}, // notion-tree: page id -> notion-fetch calls that returned the page
      pageCommentReads: {}, // notion-tree: page id -> notion-get-comments calls
      frameReads: {}, // figma: node id -> get_design_context + get_screenshot calls
      imageRequests: 0, // figma: HTTP GETs of /img/...
    },
    resetCounts() {
      control.stats.perTool = {};
      control.stats.pageFetches = {};
      control.stats.pageCommentReads = {};
      control.stats.frameReads = {};
      control.stats.imageRequests = 0;
    },
    // mode "notion-tree": the tree object of fixtures.mjs (createNotionTree). Null in other modes.
    tree: mode === "notion-tree" ? createNotionTree({ small: Boolean(opts.small) }) : null,
    // mode "figma": the file object of fixtures.mjs (createFigmaFile). Null in other modes.
    figma: mode === "figma" ? createFigmaFile(() => origin) : null,
    // mode "gdrive": the folder tree of fixtures.mjs (createDriveTree). Null in other modes.
    drive: mode === "gdrive" ? createDriveTree() : null,
    fileRequests: 0, // notion-tree: HTTP GETs of /files/...
    // mode "linear": the workspace object of fixtures.mjs (createLinearWorkspace). Null in other modes.
    linear: mode === "linear" ? createLinearWorkspace() : null,
  };

  function docs() {
    const vSuffix = version > 1 ? ` (v${version})` : "";
    return [
      {
        id: "0123456789abcdef0123456789abcdef",
        url: "https://www.notion.so/Checkout-spec-0123456789abcdef0123456789abcdef",
        title: `Checkout spec${vSuffix}`,
        type: "page",
        highlight: "Payments & checkout architecture",
        text: `# Checkout spec${vSuffix}\n\nPrimary checkout latency target is ${version > 1 ? "150ms" : "200ms"}.\nUNIQUE_MCP_BODY_V${version}`,
      },
      {
        id: "fedcba9876543210fedcba9876543210",
        url: "https://www.notion.so/Auth-rollout-fedcba9876543210fedcba9876543210",
        title: "Auth rollout plan",
        type: "page",
        highlight: "OAuth PKCE workspace rollout",
        text: "# Auth rollout plan\n\nRoll out OAuth PKCE to 100% of workspaces.\nUNIQUE_PASTE_BODY_V1",
      },
      {
        id: "11112222333344445555666677778888",
        url: "https://www.notion.so/Failing-page-11112222333344445555666677778888",
        title: "Failing fetch page",
        type: "page",
        highlight: "Triggers fetch fallback",
        text: "# Never returned",
      },
    ];
  }

  let origin = "";

  const server = http.createServer(async (req, res) => {
    const u = new URL(req.url, origin);
    const json = (code, obj, extra = {}) => {
      const body = JSON.stringify(obj);
      res.writeHead(code, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body), ...extra });
      res.end(body);
    };

    // Frame images of the figma mode. No auth, so that the app or an agent can fetch the URL.
    if (req.method === "GET" && control.figma && u.pathname.startsWith(`/img/${control.figma.fileKey}/`)) {
      const m = /^\/img\/[^/]+\/([\d-]+)\.png$/.exec(u.pathname);
      if (m && control.figma.hasFrame(m[1])) {
        control.stats.imageRequests++;
        const png = control.figma.imagePng(m[1]);
        res.writeHead(200, { "Content-Type": "image/png", "Content-Length": png.length });
        return res.end(png);
      }
      res.writeHead(404);
      return res.end("No such frame");
    }

    // RFC 9728 Protected Resource Metadata
    if (req.method === "GET" && (u.pathname === "/.well-known/oauth-protected-resource/mcp" || u.pathname === "/.well-known/oauth-protected-resource")) {
      return json(200, {
        resource: `${origin}/mcp`,
        authorization_servers: [origin],
        scopes_supported: ["default"],
        bearer_methods_supported: ["header"],
        resource_name: "Fake Notion MCP (e2e)",
      });
    }

    // RFC 8414 Authorization Server Metadata
    if (req.method === "GET" && u.pathname === "/.well-known/oauth-authorization-server") {
      const meta = {
        issuer: origin,
        authorization_endpoint: `${origin}/authorize`,
        token_endpoint: `${origin}/token`,
        response_types_supported: ["code"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        code_challenge_methods_supported: ["S256"],
        token_endpoint_auth_methods_supported: [preRegistered?.client_secret ? "client_secret_post" : "none"],
      };
      if (!disableDcr) meta.registration_endpoint = `${origin}/register`;
      return json(200, meta);
    }

    // RFC 7591 Dynamic Client Registration
    if (req.method === "POST" && u.pathname === "/register") {
      if (disableDcr) {
        return json(404, { error: "registration_not_supported" });
      }
      const raw = await readBody(req);
      let body;
      try {
        body = JSON.parse(raw);
      } catch {
        return json(400, { error: "invalid_client_metadata" });
      }
      if (!Array.isArray(body.redirect_uris) || body.redirect_uris.length === 0) {
        return json(400, { error: "invalid_redirect_uri" });
      }
      const client_id = `fake_client_${randomBytes(8).toString("hex")}`;
      const client = {
        client_id,
        client_name: body.client_name || "CollabCore",
        redirect_uris: body.redirect_uris,
        grant_types: ["authorization_code", "refresh_token"],
        response_types: ["code"],
        token_endpoint_auth_method: "none",
      };
      clients.set(client_id, client);
      control.stats.registrations++;
      return json(201, client);
    }

    // OAuth Authorization Page (rendered inside the app's WKWebView)
    // Page attachments of the notion-tree mode. No auth, like Notion's signed file links.
    if (req.method === "GET" && control.tree && u.pathname.startsWith("/files/")) {
      const f = control.tree.files.get(decodeURIComponent(u.pathname.slice(7)));
      if (!f) {
        res.writeHead(404);
        return res.end("No such file");
      }
      control.fileRequests++;
      res.writeHead(200, { "Content-Type": f.mime, "Content-Length": f.bytes.length });
      return res.end(f.bytes);
    }

    if (req.method === "GET" && u.pathname === "/authorize") {
      const client_id = u.searchParams.get("client_id") || "";
      const redirect_uri = u.searchParams.get("redirect_uri") || "";
      const state = u.searchParams.get("state") || "";
      const code_challenge = u.searchParams.get("code_challenge") || "";
      const method = u.searchParams.get("code_challenge_method") || "";
      const client = clients.get(client_id);
      const redirectOk =
        client &&
        (client.redirect_uris.includes(redirect_uri) ||
          (client.allowLoopbackAnyPort && /^http:\/\/127\.0\.0\.1:\d+\/callback$/.test(redirect_uri)));
      if (!client || !redirectOk || method !== "S256" || !code_challenge) {
        res.writeHead(400, { "Content-Type": "text/plain" });
        return res.end("Invalid OAuth authorize request");
      }
      const code = `fake_code_${randomBytes(10).toString("hex")}`;
      codes.set(code, { client_id, redirect_uri, code_challenge });
      control.stats.authorizations++;
      const approveUrl = `${redirect_uri}?code=${encodeURIComponent(code)}&state=${encodeURIComponent(state)}`;
      const providerLabel = mode === "github" ? "GitHub" : mode === "figma" ? "Figma" : mode === "gdrive" ? "Google Drive" : mode === "linear" ? "Linear" : "Notion";
      const html = `<!doctype html><html><body style="margin:0;padding:36px;background:#15171c;color:#eceae4;font-family:-apple-system,sans-serif">
        <h2>Connect ${providerLabel} (e2e)</h2>
        <p>CollabCore wants read access to your workspace pages.</p>
        <button id="approve" style="padding:10px 18px;font-size:15px;cursor:pointer">Approve access</button>
        <script>document.getElementById("approve").addEventListener("click", function () { location.href = ${JSON.stringify(approveUrl)}; });</script>
      </body></html>`;
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Content-Length": Buffer.byteLength(html) });
      return res.end(html);
    }

    // OAuth Token Endpoint (PKCE S256 + optional client_secret verified)
    if (req.method === "POST" && u.pathname === "/token") {
      const raw = await readBody(req);
      const params = new URLSearchParams(raw);
      const grant = params.get("grant_type");
      const client_id = params.get("client_id") || "";
      const client = clients.get(client_id);
      if (client?.client_secret && params.get("client_secret") !== client.client_secret) {
        return json(401, { error: "invalid_client" });
      }
      if (grant === "authorization_code") {
        const code = params.get("code") || "";
        const verifier = params.get("code_verifier") || "";
        const redirect_uri = params.get("redirect_uri") || "";
        const rec = codes.get(code);
        codes.delete(code);
        if (!rec || rec.client_id !== client_id || rec.redirect_uri !== redirect_uri) {
          return json(400, { error: "invalid_grant" });
        }
        const computed = base64url(createHash("sha256").update(verifier).digest());
        if (computed !== rec.code_challenge) {
          return json(400, { error: "invalid_grant", error_description: "PKCE mismatch" });
        }
        const access_token = `fake_tok_${randomBytes(12).toString("hex")}`;
        const refresh_token = `fake_ref_${randomBytes(12).toString("hex")}`;
        tokens.add(access_token);
        refreshTokens.set(refresh_token, client_id);
        control.stats.tokenExchanges++;
        return json(200, { access_token, refresh_token, token_type: "Bearer", expires_in: 3600 });
      }
      if (grant === "refresh_token") {
        const refresh = params.get("refresh_token") || "";
        if (!refresh || refreshTokens.get(refresh) !== client_id) {
          return json(400, { error: "invalid_grant" });
        }
        refreshTokens.delete(refresh);
        const access_token = `fake_tok_${randomBytes(12).toString("hex")}`;
        const next_refresh = `fake_ref_${randomBytes(12).toString("hex")}`;
        tokens.add(access_token);
        refreshTokens.set(next_refresh, client_id);
        control.stats.tokenRefreshes++;
        return json(200, { access_token, refresh_token: next_refresh, token_type: "Bearer", expires_in: 3600 });
      }
      return json(400, { error: "unsupported_grant_type" });
    }

    // Streamable HTTP MCP Endpoint
    if (req.method === "POST" && u.pathname === "/mcp") {
      const auth = req.headers.authorization || "";
      const tok = auth.startsWith("Bearer ") ? auth.slice(7).trim() : "";
      if (!tok || !tokens.has(tok)) {
        res.writeHead(401, {
          "WWW-Authenticate": `Bearer realm="OAuth", resource_metadata="${origin}/.well-known/oauth-protected-resource/mcp", scope="default"`,
          "Content-Type": "text/plain",
        });
        return res.end("Unauthorized");
      }
      const raw = await readBody(req);
      let msg;
      try {
        msg = JSON.parse(raw);
      } catch {
        return json(400, { jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } });
      }
      if (msg.method === "initialize") {
        const sid = `sess_${randomBytes(8).toString("hex")}`;
        sessions.add(sid);
        return json(
          200,
          {
            jsonrpc: "2.0",
            id: msg.id,
            result: {
              protocolVersion: "2025-06-18",
              capabilities: { tools: {} },
              serverInfo: { name: "fake-notion-mcp", version: "0.1" },
            },
          },
          { "Mcp-Session-Id": sid },
        );
      }
      if (msg.method === "notifications/initialized") {
        res.writeHead(202);
        return res.end();
      }
      const sid = req.headers["mcp-session-id"];
      if (!sid || !sessions.has(sid)) {
        return json(404, { jsonrpc: "2.0", id: msg.id ?? null, error: { code: -32000, message: "Unknown session" } });
      }
      if (msg.method === "tools/list") {
        const treeTools = [
          { name: "notion-search", description: "Search Notion pages. Optional page_url limits the search to that page and its sub-pages. Results carry the last edited time as timestamp." },
          { name: "notion-fetch", description: "Fetch a Notion page by ID or URL. Sub-pages show as <page url=...>Title</page> lines." },
          { name: "notion-get-comments", description: "Get the comments of a page (page_id)" },
        ];
        const figmaTools = [
          { name: "get_metadata", description: "File metadata (version), pages and frames of a Figma file (fileKey)" },
          { name: "get_design_context", description: "Layers and input controls of a frame (fileKey, nodeId)" },
          { name: "get_screenshot", description: "Image of a frame (fileKey, nodeId). The fake returns an image URL." },
          { name: "get_comments", description: "Comment threads of a Figma file (fileKey)" },
          { name: "whoami", description: "The signed-in user" },
        ];
        // Tool names of Google's official Drive MCP server (developers.google.com/workspace/drive/api/reference/mcp).
        const driveTools = [
          { name: "search_files", description: "Search Drive files with a Drive query (query: \"'<folderId>' in parents and trashed = false\", title contains '...'), pageSize, pageToken." },
          { name: "read_file_content", description: "Read a file's content as text (fileId). A Google Doc comes back as Markdown." },
          { name: "get_file_metadata", description: "Metadata of one file (fileId): id, title, mimeType, modifiedTime, viewUrl, parents." },
          { name: "list_recent_files", description: "Recently modified files (pageSize)." },
        ];
        // Tool names of Linear's official MCP server (https://mcp.linear.app/mcp); the read tools only.
        const linearTools = [
          { name: "list_issues", description: "List issues (team, project, assignee, state, query, limit, orderBy)" },
          { name: "get_issue", description: "Get an issue by id or identifier, with its attachments" },
          { name: "list_comments", description: "List the comments of an issue (issueId)" },
          { name: "list_teams", description: "List teams" },
        ];
        const tools =
          mode === "linear"
            ? linearTools
            : mode === "notion-tree"
            ? treeTools
            : mode === "gdrive"
              ? driveTools
              : mode === "figma"
              ? figmaTools
              : mode === "github"
            ? [
                { name: "search_repositories", description: "Search repositories" },
                { name: "search_issues", description: "Search issues" },
                { name: "issue_read", description: "Read an issue" },
                { name: "pull_request_read", description: "Read a pull request" },
                { name: "get_file_contents", description: "Read file contents" },
              ]
            : [
                { name: "notion-list-recent-pages", description: "List recent Notion pages" },
                { name: "notion-search", description: "Search Notion pages" },
                { name: "notion-fetch", description: "Fetch a Notion page by ID or URL" },
              ];
        return json(200, {
          jsonrpc: "2.0",
          id: msg.id,
          result: { tools },
        });
      }
      if (msg.method === "tools/call") {
        const name = msg.params?.name;
        const args = msg.params?.arguments || {};
        control.stats.perTool[name] = (control.stats.perTool[name] || 0) + 1;
        const replyText = (text) => json(200, { jsonrpc: "2.0", id: msg.id, result: { content: [{ type: "text", text }] } });
        const replyJson = (obj) => replyText(JSON.stringify(obj));
        const replyError = (text) => json(200, { jsonrpc: "2.0", id: msg.id, result: { isError: true, content: [{ type: "text", text }] } });
        const unknownTool = () => json(200, { jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: `Unknown tool ${name}` } });

        if (mode === "notion-tree") {
          const tree = control.tree;
          // The id is the last 32 hex digits of a URL or id (a URL slug can hold hex letters, so match at the end).
          const pageIdOf = (s) => /([0-9a-f]{32})$/.exec(String(s || "").split(/[?#]/)[0].replace(/-/g, "").toLowerCase())?.[1] ?? "";
          if (name === "notion-search") {
            control.stats.searches++;
            if (control.failSearch) return replyError("Upstream workspace temporarily unavailable");
            const q = String(args.query || "").trim().toLowerCase();
            const scope = args.page_url ? pageIdOf(args.page_url) : "";
            const inScope = scope ? new Set([scope, ...(tree.isLive(scope) ? tree.descendantIds(scope) : [])]) : null;
            const results = tree
              .list()
              .filter((p) => !inScope || inScope.has(p.id))
              .filter((p) => !q || p.title.toLowerCase().includes(q) || tree.render(p.id).toLowerCase().includes(q))
              .slice(0, 100)
              .map((p) => ({ id: p.id, url: p.url, title: p.title, type: "page", highlight: p.title, timestamp: p.editedAt }));
            return replyJson({ results });
          }
          if (name === "notion-fetch") {
            control.stats.fetches++;
            if (control.failFetch) return replyError("Page could not be read from Notion");
            const id = pageIdOf(args.id);
            if (!id || !tree.isLive(id)) return replyError("Page not found");
            control.stats.pageFetches[id] = (control.stats.pageFetches[id] || 0) + 1;
            const p = tree.get(id);
            // The hosted Notion MCP's fetch result: metadata, title, url, and text that opens with a "Here is the result" line.
            // page_last_edited_at is named in Notion's MCP reference; its place in the result is not documented (assumed here).
            const what = p.kind === "database" ? "Database" : "Page";
            const text = `Here is the result of "fetch" for the ${what} with URL ${tree.urlOf(id)} as of ${new Date().toISOString()}:\n${tree.render(id)}`;
            return replyJson({ metadata: { type: p.kind, page_last_edited_at: p.editedAt }, title: p.title, url: tree.urlOf(id), text });
          }
          if (name === "notion-get-comments") {
            const id = pageIdOf(args.page_id);
            if (!id || !tree.isLive(id)) return replyError("Page not found");
            control.stats.pageCommentReads[id] = (control.stats.pageCommentReads[id] || 0) + 1;
            return replyJson({
              comments: tree.commentsOf(id).map((c) => ({ id: c.id, pageId: id, author: c.author, createdTime: c.createdTime, text: c.text, resolved: c.resolved })),
            });
          }
          return unknownTool();
        }

        if (mode === "gdrive") {
          // Result shape (unconfirmed for the hosted connector; matches the app's Drive adapter): { files: [...], nextPageToken }.
          const drive = control.drive;
          const meta = (f) => ({ id: f.id, title: f.title, mimeType: f.mimeType, modifiedTime: f.modifiedTime, viewUrl: drive.link(f), parents: f.parentId ? [f.parentId] : [] });
          if (name === "search_files") {
            const q = String(args.query || "");
            if (/\bname\s+contains\b/.test(q)) return replyError("Unsupported query field: name");
            const inParents = /'([^']+)'\s+in\s+parents/.exec(q)?.[1];
            const titleHas = /title\s+contains\s+'([^']*)'/.exec(q)?.[1]?.toLowerCase();
            const all = drive
              .list()
              .map((f) => drive.get(f.id))
              .filter((f) => (!inParents || f.parentId === inParents) && (!titleHas || f.title.toLowerCase().includes(titleHas)));
            // Two files per page, so the app must follow nextPageToken.
            const size = Math.min(Number(args.pageSize) || 20, 2);
            const start = Number(args.pageToken || 0);
            const page = all.slice(start, start + size);
            return replyJson({ files: page.map(meta), ...(start + size < all.length ? { nextPageToken: String(start + size) } : {}) });
          }
          if (name === "get_file_metadata" || name === "read_file_content") {
            const f = drive.get(String(args.fileId || ""));
            if (!f || f.trashed) return replyError("File not found");
            if (name === "get_file_metadata") return replyJson(meta(f));
            if (f.mimeType === drive.FOLDER) return replyError("A folder has no content");
            return replyJson({ ...meta(f), content: f.content });
          }
          if (name === "list_recent_files") return replyJson({ files: drive.list().map((f) => meta(drive.get(f.id))).slice(0, Number(args.pageSize) || 20) });
          return unknownTool();
        }

        if (mode === "linear") {
          const lin = control.linear;
          if (name === "list_issues") return replyJson(lin.issues().slice(0, args.limit ?? 50));
          if (name === "get_issue") return (lin.get(args.id) ? replyJson(lin.get(args.id)) : replyError(`Issue ${args.id} not found`));
          if (name === "list_comments") return replyJson([]);
          if (name === "list_teams") return replyJson([{ id: "team-e2e", key: "ENG", name: "Engineering" }]);
          return unknownTool();
        }

        if (mode === "figma") {
          const fig = control.figma;
          const fileKeyOk = !args.fileKey || args.fileKey === fig.fileKey;
          if (name === "whoami") return replyJson({ handle: "e2e-user", email: "e2e@example.com" });
          if (!fileKeyOk) return replyError("File not found");
          if (name === "get_metadata" && args.nodeId) {
            const id = fig.normId(args.nodeId);
            return fig.hasFrame(id) ? replyText(fig.frameMetadataXml(id)) : replyError(`Node ${id} not found`);
          }
          if (name === "get_metadata") return replyText(fig.metadataXml());
          if (name === "get_comments") return replyJson({ comments: fig.comments() });
          if (name === "get_design_context" || name === "get_screenshot") {
            const id = fig.normId(args.nodeId);
            if (!fig.hasFrame(id)) return replyError(`Node ${id} not found`);
            control.stats.frameReads[id] = (control.stats.frameReads[id] || 0) + 1;
            if (name === "get_design_context") return replyText(fig.designContext(id));
            return replyJson({ nodeId: id, mimeType: "image/png", imageUrl: fig.imageUrl(id) });
          }
          return unknownTool();
        }

        if (mode === "github" && (name === "search_repositories" || name === "search_issues")) {
          control.stats.searches++;
          const vSuffix = version > 1 ? ` (v${version})` : "";
          const payload = {
            items: [
              {
                html_url: "https://github.com/RoseNeezar/collabcore/issues/42",
                title: `Pre-registered MCP issue${vSuffix}`,
                state: "open",
              },
            ],
          };
          return json(200, {
            jsonrpc: "2.0",
            id: msg.id,
            result: { content: [{ type: "text", text: JSON.stringify(payload) }] },
          });
        }
        if (mode === "github" && (name === "issue_read" || name === "pull_request_read" || name === "get_file_contents")) {
          control.stats.fetches++;
          const vSuffix = version > 1 ? ` (v${version})` : "";
          const payload = {
            title: `Pre-registered MCP issue${vSuffix}`,
            body: `Fetched via pre-registered GitHub client + Worker token proxy. GH_BODY_V${version}`,
          };
          return json(200, {
            jsonrpc: "2.0",
            id: msg.id,
            result: { content: [{ type: "text", text: JSON.stringify(payload) }] },
          });
        }
        if (name === "notion-list-recent-pages" || name === "notion-search") {
          control.stats.searches++;
          if (control.failSearch) {
            return json(200, {
              jsonrpc: "2.0",
              id: msg.id,
              result: { isError: true, content: [{ type: "text", text: "Upstream workspace temporarily unavailable" }] },
            });
          }
          const q = String(args.query || "").trim().toLowerCase();
          const all = docs();
          const filtered = q ? all.filter((d) => d.title.toLowerCase().includes(q) || d.highlight.toLowerCase().includes(q)) : all;
          const payload = {
            results: filtered.map(({ id, url, title, type, highlight }) => ({ id, url, title, type, highlight })),
          };
          return json(200, {
            jsonrpc: "2.0",
            id: msg.id,
            result: { content: [{ type: "text", text: JSON.stringify(payload) }] },
          });
        }
        if (name === "notion-fetch") {
          control.stats.fetches++;
          const want = String(args.id || "");
          if (control.failFetch || want.includes("11112222333344445555666677778888")) {
            return json(200, {
              jsonrpc: "2.0",
              id: msg.id,
              result: { isError: true, content: [{ type: "text", text: "Page could not be read from Notion" }] },
            });
          }
          const clean = want.replace(/-/g, "").toLowerCase();
          const doc = docs().find((d) => clean.includes(d.id) || d.url === want);
          if (!doc) {
            return json(200, {
              jsonrpc: "2.0",
              id: msg.id,
              result: { isError: true, content: [{ type: "text", text: "Page not found" }] },
            });
          }
          const payload = { id: doc.id, url: doc.url, title: doc.title, type: doc.type, text: doc.text };
          return json(200, {
            jsonrpc: "2.0",
            id: msg.id,
            result: { content: [{ type: "text", text: JSON.stringify(payload) }] },
          });
        }
        return json(200, { jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: `Unknown tool ${name}` } });
      }
      return json(400, { jsonrpc: "2.0", id: msg.id ?? null, error: { code: -32601, message: "Unknown method" } });
    }

    res.writeHead(404);
    res.end("Not found");
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  origin = `http://127.0.0.1:${port}`;
  if (control.tree) control.tree.fileOrigin = origin;
  return {
    port,
    origin,
    url: `${origin}/mcp`,
    control,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

/**
 * A stand-in for T3 Code's MCP endpoint (never the user's live one), for checks of what the app sends to T3 Code.
 * It answers initialize, t3_project_list and t3_mcp_server_update, records every tools/call, and answers {} to the rest.
 * `control.refuseServerUpdate` makes t3_mcp_server_update fail the way T3 Code refuses a caller that is not full-access.
 */
export async function startFakeT3Server(opts = {}) {
  // opts.models: the model catalog orchestrator_capabilities lists (provider "claudeAgent"); none by default.
  // control.agent({ message, modelSelection }): the helper thread's reply, { output, activity } (output: the
  // agent's t3_submit_output object; activity: t3_thread_read items). Unset, a launched helper returns nothing.
  const control = { calls: [], refuseServerUpdate: false, agent: null };
  const helpers = new Map();
  const server = http.createServer(async (req, res) => {
    const u = new URL(req.url, "http://127.0.0.1");
    const json = (status, obj, headers = {}) => {
      const body = JSON.stringify(obj);
      res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body), ...headers });
      res.end(body);
    };
    if (req.method === "GET" && u.pathname.startsWith("/.well-known/oauth-authorization-server")) return json(200, { issuer: "fake-t3" });
    if (req.method !== "POST" || u.pathname !== "/mcp") {
      res.writeHead(404);
      return res.end();
    }
    if (!/^Bearer \S+/.test(req.headers.authorization || "")) return json(401, { error: "unauthorized" });
    const msg = JSON.parse((await readBody(req)) || "{}");
    if (msg.method === "initialize") return json(200, { jsonrpc: "2.0", id: msg.id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "fake-t3", version: "0" } } }, { "Mcp-Session-Id": "fake-t3-session" });
    if (msg.id === undefined || msg.id === null) {
      res.writeHead(202);
      return res.end();
    }
    if (msg.method !== "tools/call") return json(200, { jsonrpc: "2.0", id: msg.id, result: { tools: [] } });
    const name = msg.params?.name;
    const args = msg.params?.arguments || {};
    control.calls.push({ name, arguments: args });
    const ok = (structuredContent) => json(200, { jsonrpc: "2.0", id: msg.id, result: { isError: false, structuredContent, content: [{ type: "text", text: JSON.stringify(structuredContent) }] } });
    if (name === "t3_mcp_server_update") {
      if (control.refuseServerUpdate) {
        // T3 Code's text for a caller without full access (apps/server/src/mcp/McpToolAccess.ts).
        const error = { _tag: "OrchestratorMcpFailure", operation: name, message: "Changing projects or environment settings needs a live full-access/default calling thread or a full-access client." };
        return json(200, { jsonrpc: "2.0", id: msg.id, result: { isError: true, structuredContent: { error }, content: [{ type: "text", text: JSON.stringify({ error }) }] } });
      }
      const s = args.server;
      return ok({ servers: s ? { [args.name]: { enabled: true, url: s.url, headers: Object.fromEntries(Object.keys(s.headers || {}).map((k) => [k, { stored: true }])) } } : {} });
    }
    if (name === "t3_project_list") return ok({ projects: [{ id: "fake-project", title: "No project", workspaceRoot: "/tmp", archivedAt: null }] });
    if (name === "orchestrator_capabilities" && opts.models) {
      return ok({ providers: [{ providerInstanceId: "claudeAgent", displayName: "Claude", constraints: [], models: opts.models }] });
    }
    if (name === "t3_thread_launch" && control.agent) {
      const threadId = `fake-helper-${helpers.size + 1}`;
      helpers.set(threadId, control.agent(args) || {});
      return ok({ threadId });
    }
    if (name === "t3_thread_wait" && helpers.has(args.threadId)) {
      const h = helpers.get(args.threadId);
      return ok({ status: "completed", timedOut: false, ...(h.output ? { output: h.output } : {}) });
    }
    if (name === "t3_thread_read" && helpers.has(args.threadId)) {
      return ok(args.view === "activity" ? { items: helpers.get(args.threadId).activity || [] } : { thread: { pendingRequestCount: 0 } });
    }
    return ok({});
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  return { origin, control, close: () => new Promise((resolve) => server.close(resolve)) };
}
