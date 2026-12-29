# Server access and Todo integration

[Back to the decisions and dispatch prompt](README.md)

**The demo is the test.** Someone has Backmux on a headless box and a separate desktop on the same LAN. Starting in the Server window, they should be able to open the web interface on that desktop without a shell detour, editing configuration files, reading logs or copying long-lived keys. Demonstrate this on a fresh desktop as well as a previously paired one. Record the steps, elapsed time and any external prompts.

The earlier demo took about two hours. Editing the host disturbed the port, the displayed address disagreed with the settings, and errors sent the operator to logs. Some fixes have landed. Reproduce against the running version, then retain working behavior and address the remaining gaps.

## A1 · Guided and Advanced in the same Server window

**Guided** offers This computer, Local network and Internet. Show the next action, the actual connection address, and a clear way to stop sharing. Localhost should open directly for the local user without a pasted token. Use the existing local session path and distinguish a direct local connection from a relayed remote browser.

**Advanced** exposes independent listeners, addresses, ports, authentication, TLS, proxy and advertisement settings. Both views edit the same underlying configuration. Preserve custom values on mode switches. Accept supported combinations directly, including `0.0.0.0:8787`. Explain what a wildcard covers. Respect the operator's choice of interface and port.

Support separate host and port editing plus paste of a complete endpoint. Keep the port visible. Support Left, Right, Home, End, Delete, Backspace, paste, cancel and retry in place. Start, stop, apply, restart, pairing, trust setup and diagnostics stay reachable from the TUI. Use one Apply action for a running service and indicate if it will restart.

**Prove it.** Drive actual keystrokes through the mux at compact and ordinary sizes. Edit only the first octet, paste a wildcard endpoint, switch to a bracketed IPv6 address, cancel an edit, reopen and apply. Verify port preservation, focus and cursor behavior. Repeat with the server already running.

## A2 · Show the listener that actually started

Distinguish the edited value, saved configuration, active listener and addresses a client can use. Associate status with the current process and launch instance. Read actual socket addresses after bind. Indicate pending changes, stopped, starting, active or failed as appropriate.

For example, a successful wildcard bind could show **Listening on 0.0.0.0:8787** and **Connect from another device at https://192.168.1.23:8787** when that is the host's actual interface and protocol. List additional applicable interfaces accessibly. Distinguish public or forwarded URLs from bind addresses. If no URL is available, say why. Remove the hardcoded loopback fallback in the Open path. Check that a headless browser-launch failure still leaves a usable address.

Show the failing operation, endpoint, actual OS or protocol error, and relevant next step inline. Keep long details scrollable and copyable, with secrets removed. Distinguish bind, routing, certificate, pairing, authentication and service restart failures. A local bind alone cannot prove a second machine can connect.

**Prove it.** Occupied port, unavailable interface, failed restart, missing URL, stale status file, two NICs, changed DHCP address and an actual second-device connection. When an old listener survives an unsuccessful change, identify exactly what is still running.

## A3 · Discover and pair a desktop on the LAN

Offer **Local network → Pair device**. Advertise a friendly name and endpoint via local service discovery while enabled. Show a direct address for networks where discovery is unavailable. Offer a QR link or copyable address. Keep discovery and proof of identity separate.

Use the existing SPAKE2+ path for a generated one-time phrase. Seven random words is the proposed default. Show it privately on the host. The desktop user selects the host or opens its address, enters the phrase and receives a named association. Show paired devices, reconnect and revoke in the panel. Keep the phrase out of URLs, logs, shared screens and recordings. Preserve the separate lifetime of temporary viewer invitations.

**First contact matters.** A browser needs a trustworthy origin for the code asking for the phrase. A password exchange alone cannot authenticate JavaScript downloaded from an untrusted host. Support the browser directly when HTTPS is already trusted. On a fresh LAN with no trusted name or installed CA, provide a guided trust path. One proposed implementation uses a signed desktop helper to discover the server, perform pairing with trusted local code, bind the server identity to the confirmed exchange and launch an authenticated loopback view with a private connection to that server. Keep the helper's trust scoped to that association. Retain guided LAN certificate installation for direct browser access. Report which route was actually used.

**Prove it.** First use without pre-distributed keys, remembered reconnect, incorrect phrase, invitation reuse, revocation and discovery blocked. Demonstrate a real browser page and working terminal WebSocket on the second machine. Document any client installation separately from browser-only results.

## A4 · Internet access by FQDN or public IP

Guide the operator through the target name or eligible public IP, externally reachable ports, ACME validation, issuance, renewal and sign-in. Reuse the existing ACME and OIDC facilities. Keep manual certificates and proxy termination available in Advanced. Distinguish test certificates from browser-trusted service. Make the sign-in flow available from the destination desktop when the server has no graphical session.

For the current HTTP-01 path, show public port 80 separately from the service port. Explain failed validation at the point of failure. Show the actual certificate identity, expiration, renewal state and last error. Account for short-lived IP certificates. Keep LAN setup independent of public validation.

**Prove it.** Exercise an FQDN, a public IP, blocked validation, external port mapping, renewal and a successful browser sign-in. Identify staging-only results explicitly.

## A5 · Windows and WSL connectivity helper

Provide one TUI action to configure the requested Windows network access. Detect the effective path. For mirrored WSL, check Windows and Hyper-V firewall handling. For NAT, offer a Windows-side forward or relay to the current WSL listener when needed. Show the affected network profile, interfaces and port. Use the normal Windows elevation UI for operations that require it.

Keep the relay's connection identity distinct from a local operator. Show the desktop-facing URL. Manage the helper's own rules and forwarding state across restart, guest address changes, port edits and disablement. Leave unrelated user rules intact.

**Prove it.** Test from a second device in each networking mode, including elevation declined, port collision, WSL restart and removing sharing. Verify browser and WebSocket connectivity.

## M1 · Todo tools over stdio and the exposed web port

Add a Todo MCP entry point, proposed as `backmux mcp --todo`. Reuse the same Todo actions and project context for local stdio and a selectable Todo service over the existing Streamable HTTP listener. Make the endpoint and project visible in the Server window. Keep the full broker's existing purpose separate from the Todo entry point.

Support finding work, reading proposals, comments, attachments and run evidence, answering on the originating ticket, creating and linking follow-ups, updating work and reading supervisor usage. Return real project, ticket and event IDs. Reuse existing roles, dynamic restrictions and supervisor semantics. Mark reads and writes accurately for clients. For direct remote MCP, implement interoperable OAuth discovery and authorization. Validate this separately from browser OIDC login.

**Prove it.** From a separate client, find a test proposal, read its attachment, post a decision, open a linked ticket and read it back in the TUI. Verify the displayed actor, project and links. Repeat against stdio and HTTP. Check revocation and reconnect.

## M2 · Connect ChatGPT without opening an inbound port

Expose the private option alongside the direct HTTPS endpoint. Guide setup of the OpenAI Secure MCP Tunnel client against M1's local stdio command or HTTP endpoint. Show running, connected, discovery and last-call state separately. Link directly to [tunnel settings](https://platform.openai.com/settings/organization/tunnels) and [ChatGPT Plugins](https://chatgpt.com/plugins). In ChatGPT, use Add custom MCP server → Tunnel and select the associated workspace tunnel. Keep runtime credentials in the local credential store.

**Prove it.** In a real ChatGPT session, discover the tools and complete the M1 proposal-to-follow-up test through the outbound tunnel with inbound sharing disabled. Stop and reconnect the client. Report precisely which operations the session could perform. Repeat discovery against direct HTTPS. Distinguish an external account or workspace permission issue from an unreachable Backmux service.

## Starting points

- [Address editor](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web_panel/edit.rs#L6-L50), [wildcard persistence test](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web_panel/setup.rs#L326-L344), [bind errors and LAN URLs](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web/listeners.rs#L84-L138). These exist in the inspected GitHub revision.
- [Open fallback](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web_panel/mod.rs#L432-L443) and [truncated diagnostics](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web_panel/render.rs#L225-L244) are specific leads. The earlier incident has no confirmed single cause.
- [Existing web capabilities](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/cli/help/commands/web.txt#L22-L76), [temporary sharing](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/web-interface-spec.md#L91-L110), [MCP broker](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/mcp.md#L10-L20), [HTTP handler](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/web/mcp_http.rs#L1-L10) and [Todo API](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/todo.md#L117-L130).
- [SPAKE2+](https://www.rfc-editor.org/rfc/rfc9383.html), [browser secure contexts](https://developer.mozilla.org/en-US/docs/Web/Security/Defenses/Secure_Contexts), [TLS service identity](https://www.rfc-editor.org/rfc/rfc9525.html), [WSL networking](https://learn.microsoft.com/en-us/windows/wsl/networking), [ACME challenges](https://letsencrypt.org/docs/challenge-types/) and [IP certificates](https://letsencrypt.org/2026/01/15/6day-and-ip-general-availability).
- [MCP authorization](https://modelcontextprotocol.io/specification/latest/basic/authorization), [OpenAI Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) and [custom MCP connections](https://developers.openai.com/api/docs/guides/custom-mcp-server).
