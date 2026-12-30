# Todo MCP and private ChatGPT access

`backmux mcp --todo` exposes Todo tools for registered projects. It uses the
same journal, actor attribution, role checks, revision checks and supervisor
rules as the Todo API. The full `backmux mcp --broker` remains separate.

## Local stdio

```sh
backmux mcp --todo --project /path/to/project --role worker
```

Use `operator` for an authorized reviewer, `worker` for contributions without
human approval authority, or `viewer` for reads. The default is `operator` for
the local account. Managed agent origin and supervised worker restrictions
still apply. `--client NAME` pins the attribution label; otherwise the MCP
initialization client name supplies a display label. It is not an identity
proof. A project argument selects the initial project; tools can select another
project already registered in the same Backmux store.

The tools find work, read tickets and proposals, read journal attachments and
external attachment links, inspect runs and supervisor usage, answer comments,
record decisions, create linked follow-ups, and update tickets. Replies include
project IDs and native ticket/event IDs. External attachment links are returned
as metadata; Backmux does not fetch arbitrary URLs. Journal attachment responses
include base64 content and UTF-8 text when applicable, with known Vault values
masked in the decoded chunk. Chunk boundaries and transformed secrets retain the
existing masking limitations described in [secrets.md](secrets.md).

Start with `initialize`, `notifications/initialized` and `tools/list`. Use
`todo_find`, `todo_show`, `todo_read_attachment`, `todo_answer`, `todo_decide`
and `todo_create` for a proposal-to-follow-up review. Decisions on proposals
require the exact revision from `todo_show`. Tool annotations distinguish reads
and writes; a viewer cannot invoke hidden write tools directly either.

## Direct HTTP

Open the Server window's **MCP** tab (`5`), select **Todo HTTP**, and choose the
Todo project. The service is disabled by default. It shares the existing web
listener at `/mcp/todo`; starting Todo MCP does not create a separate listener.
The tab shows the endpoint and whether the web server is running. Configure
trusted HTTPS through the existing Server settings for remote clients.

Direct MCP OAuth is separate from browser OIDC login. Discovery is served at
`/.well-known/oauth-protected-resource` and
`/.well-known/oauth-authorization-server`. Authorization requires local operator
consent, PKCE S256, the exact Todo resource and registered redirect URI. Dynamic
client registration supports public clients and `client_secret_post`; client
metadata document URLs are not supported. Grants use `todo:read`, `todo:write`
and `todo:decide` scopes. Tokens are bound to this resource, and refreshed tokens
rotate. The browser login cookie alone is not a remote MCP access token.

An operator can inspect grants with `GET /api/mcp/todo/status` and revoke one with
`POST /api/mcp/todo/config` and `{"revoke_grant_id":"..."}` using the normal web
operator authentication and CSRF rules. The OAuth revocation endpoint is
advertised in authorization metadata. Revocation invalidates requests and open
SSE sessions. Reconnecting requires a valid grant and a new MCP initialization.
HTTP supports the implemented session protocols `2025-03-26` and `2025-06-18`;
stdio also accepts `2024-11-05`. Later protocol revisions are not advertised.

## Private outbound tunnel

Install OpenAI's supported `tunnel-client` using its
[official installation instructions](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels).
Backmux launches that client through its process manager; it does not implement
an alternative relay protocol. The client uses outbound HTTPS and can serve the
local Todo stdio command while the web listener is stopped.

1. Create a workspace-associated tunnel in
   [OpenAI tunnel settings](https://platform.openai.com/settings/organization/tunnels).
2. In Server → MCP, set the tunnel ID, client executable and runtime API key.
   Key entry is masked and saved to the local Backmux Vault. The launch plan
   contains a credential reference; the running client receives the key through
   its environment.
3. Start **Private tunnel**. Open [ChatGPT Plugins](https://chatgpt.com/plugins),
   choose **Add custom MCP server → Tunnel**, and select the workspace tunnel.
4. Discover tools and perform the proposal review. Use Stop or Reconnect in the
   MCP tab to stop or restart the same managed service.

The equivalent non-secret configuration and lifecycle commands are:

```sh
backmux mcp tunnel configure --tunnel-id tunnel_0123456789abcdef0123456789abcdef --client /path/to/tunnel-client --project /path/to/project
backmux mcp tunnel start
backmux mcp tunnel status --json
backmux mcp tunnel restart
backmux mcp tunnel stop
```

`configure --token-stdin` accepts the runtime key on standard input. Avoid keys
in shell arguments. The default target is private stdio; `--target http` and
`--http-url` select a loopback `/mcp/todo` endpoint with connector authorization
forwarded unchanged. The HTTP target needs its listener enabled. `--relay-url`
selects the HTTPS control-plane base URL, normally `https://api.openai.com`.

**Running** comes from the managed process record. **Connected** comes from the
supported client's health endpoint. **Discovery** reports tools observed for
the current stdio child. **Last call** records a local MCP response, not proof
that ChatGPT received it. Health checks run on demand; opening a client does not
restart the service. HTTP 401/403 control-plane errors are reported separately
from relay connectivity and local MCP failures.

## Verification boundaries

Local tests exercise OS-pipe stdio and loopback authenticated HTTP/SSE, OAuth
consent/token rotation/revocation, role checks, attachment masking and Todo panel
readback with actor/project/link assertions. Tunnel tests exercise the official
client command contract, health interpretation and local Todo workflow. A client
fixture or simulated ChatGPT name is not proof of an external ChatGPT session.

Real ChatGPT tool discovery and mutation, outbound tunnel reconnect against an
OpenAI workspace, and direct public HTTPS discovery require the installed
client, workspace tunnel/runtime credential and a trusted reachable HTTPS
endpoint. Record those external results separately from local test results.

### Local verification — 2026-12-29

- `make lint`: passed in 0.55 seconds; file sizes, layer direction and specification
  invariants passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed, zero warnings.
- `cargo test --locked -p backmux-app -p backmux`: Backmux **428 passed, 0 failed,
  3 ignored**; backmux-app **119 passed, 0 failed**; doc tests passed. This includes
  `todo_mcp_tests`, `todo_mcp_edge_tests`, `tunnel_tests`, OAuth/HTTP/SSE tests,
  Server MCP controls and Todo panel readback parity.
- `CARGO_PROFILE=dev-fast make backmux backmux-test`: passed. The macOS linker
  reports existing dependency objects targeting 26.2 while linking for 26.0.
- Native CLI/FFI stdio smoke passed, including both session flag orderings and
  viewer scope. Native Server MCP checks passed at 80×24, 120×40 and 56×12 using
  Backmux's send/wait/screenshot controls, with persisted service selection,
  masked credential cancellation and reachable scrolled controls.
- The managed tunnel lifecycle passed with a local client/health fixture: a fresh
  CLI retained the same PID and execution, restart changed both, and manager stop
  left the service inactive. Discovery and last call remained unobserved. This
  verifies local supervision, not external OpenAI or ChatGPT connectivity.

`make test-fast` ran the successful Cargo suites above but its aggregate result
is blocked by the existing `fx-test` dependency on missing `tests/fx_test.c`.
Repository-wide `cargo fmt --all -- --check` also reports existing formatting
differences outside this change; no broad formatting or build-rule changes were
made. The C changes only adapt existing command parsing to Rust application ABI
entry points; Todo state, OAuth, tunnel lifecycle and Server controls remain Rust.
