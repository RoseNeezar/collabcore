// MCP client for the local T3 Code server, signed in through T3's documented OAuth flow.
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { UnauthorizedError, type OAuthClientProvider } from "@modelcontextprotocol/sdk/client/auth.js";
import type {
  OAuthClientInformationMixed,
  OAuthClientMetadata,
  OAuthTokens,
} from "@modelcontextprotocol/sdk/shared/auth.js";
import { McpError } from "@modelcontextprotocol/sdk/types.js";
import { randomUUID } from "node:crypto";
import { readJson, writeJson } from "./files.js";

type AuthState = {
  client?: OAuthClientInformationMixed;
  tokens?: OAuthTokens;
  verifier?: string;
};

const AUTH_FILE = "auth.json";

class FileAuthProvider implements OAuthClientProvider {
  data: AuthState = readJson<AuthState>(AUTH_FILE, {});
  pendingAuthUrl: string | null = null;
  /** OAuth `state` of the sign-in in progress; the callback must echo it back. */
  expectedState: string | null = null;

  constructor(private callbackUrl: string) {}

  get redirectUrl() {
    return this.callbackUrl;
  }
  get clientMetadata(): OAuthClientMetadata {
    return {
      client_name: "CollabCore",
      redirect_uris: [this.callbackUrl],
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
      token_endpoint_auth_method: "none",
      scope: "orchestration:read orchestration:operate",
    };
  }
  clientInformation() {
    return this.data.client;
  }
  saveClientInformation(info: OAuthClientInformationMixed) {
    this.save({ client: info });
  }
  tokens() {
    return this.data.tokens;
  }
  saveTokens(tokens: OAuthTokens) {
    this.save({ tokens });
  }
  state() {
    this.expectedState = randomUUID();
    return this.expectedState;
  }
  redirectToAuthorization(url: URL) {
    this.pendingAuthUrl = url.toString();
  }
  saveCodeVerifier(verifier: string) {
    this.save({ verifier });
  }
  codeVerifier() {
    if (!this.data.verifier) throw new Error("No PKCE verifier saved");
    return this.data.verifier;
  }
  invalidateCredentials(scope: "all" | "client" | "tokens" | "verifier" | "discovery") {
    if (scope === "all") this.data = {};
    if (scope === "client") delete this.data.client;
    if (scope === "tokens") delete this.data.tokens;
    if (scope === "verifier") delete this.data.verifier;
    writeJson(AUTH_FILE, this.data);
  }
  private save(patch: AuthState) {
    this.data = { ...this.data, ...patch };
    writeJson(AUTH_FILE, this.data);
  }
}

export type ConnectionStatus =
  | { state: "connected" }
  | { state: "needs-auth"; authUrl: string }
  | { state: "offline"; error: string };

export class T3 {
  private client: Client | null = null;
  private transport: StreamableHTTPClientTransport | null = null;
  private auth: FileAuthProvider;
  private connecting: Promise<ConnectionStatus> | null = null;
  status: ConnectionStatus = { state: "offline", error: "not started" };

  constructor(
    readonly origin: () => string,
    callbackUrl: string,
  ) {
    this.auth = new FileAuthProvider(callbackUrl);
  }

  /** Single-flight: concurrent callers share one attempt, so only one sign-in URL/verifier exists. */
  connect(): Promise<ConnectionStatus> {
    this.connecting ??= this.doConnect().finally(() => (this.connecting = null));
    return this.connecting;
  }

  private async doConnect(): Promise<ConnectionStatus> {
    this.auth.pendingAuthUrl = null;
    await this.transport?.close().catch(() => {});
    this.transport = new StreamableHTTPClientTransport(new URL("/mcp", this.origin()), {
      authProvider: this.auth,
    });
    const client = new Client({ name: "collabcore", version: "0.1.0" });
    try {
      await client.connect(this.transport);
      this.client = client;
      this.status = { state: "connected" };
    } catch (err) {
      this.client = null;
      if (err instanceof UnauthorizedError && this.auth.pendingAuthUrl) {
        this.status = { state: "needs-auth", authUrl: this.auth.pendingAuthUrl };
      } else {
        this.status = { state: "offline", error: String((err as Error)?.message ?? err) };
      }
    }
    return this.status;
  }

  async finishAuth(code: string, state: string | undefined) {
    if (!this.transport || !this.auth.expectedState) throw new Error("No sign-in in progress");
    if (state !== this.auth.expectedState) throw new Error("Sign-in state didn't match; start the connection again");
    this.auth.expectedState = null;
    await this.transport.finishAuth(code);
    return this.connect();
  }

  /** Calls a T3 MCP tool and returns its structured result (or parsed text). */
  async call<T = any>(name: string, args: Record<string, unknown> = {}, retried = false): Promise<T> {
    if (!this.client) throw new Error("Not connected to T3 Code");
    let result;
    try {
      result = await this.client.callTool({ name, arguments: args });
    } catch (err) {
      if (err instanceof UnauthorizedError) {
        // Token rejected: reconnect once (refresh) and repeat the call if that worked.
        if ((await this.connect()).state === "connected" && !retried) return this.call(name, args, true);
      } else if (!(err instanceof McpError)) {
        // Transport failure (T3 restarted, session gone): let the poll loop reconnect.
        this.client = null;
        this.status = { state: "offline", error: String((err as Error)?.message ?? err) };
      }
      throw err;
    }
    const text = (result.content as { type: string; text?: string }[] | undefined)
      ?.filter((c) => c.type === "text")
      .map((c) => c.text)
      .join("\n");
    if (result.isError) throw new Error(`${name}: ${text ?? "tool error"}`);
    if (result.structuredContent) return result.structuredContent as T;
    try {
      return JSON.parse(text ?? "null") as T;
    } catch {
      return text as T;
    }
  }
}
