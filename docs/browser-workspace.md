# Browser workspace

## Open your first terminal

1. [Install Backmux](install.md) with the web feature. Run `backmux web open`
   in the project on the server. It starts the managed service if needed.
   A fresh user configuration uses HTTP on `127.0.0.1:8787`. Check **Server**
   for the project and active listeners when reusing a running service.
2. If the browser does not open, use the one-time link printed by the
   command. Keep it private. On another machine, use a trusted HTTPS
   address and a configured sign-in method. A localhost URL stays local
   to the machine that opens it.
3. Open a running terminal from the sidebar or choose **New shell**.
   For the full native interface choose **Launch options** beside New shell,
   then **Native console**. The console starts its own managed shell.
   Both can appear in the terminal list. Open the console to see its menus.
4. Use **Split** to add another terminal, up to four panes. Select a
   pane title to switch its terminal. At four panes, New shell reuses the
   selected view. The previous program keeps running.
5. Use **Find** for terminal history. **Playback** opens the timeline,
   display settings and speed controls. Choose **Go live** before sending
   input. Use **Export** to see the formats available for your role and terminal.

Closing a pane, tab or browser does not stop its programs. Type `exit` in
a shell to end it. A disconnected pane offers **Reconnect** for the same
process ID. If the process ended, choose another terminal. **Refresh**
updates the list and retries disconnected panes. No input or launch
request is replayed. After an interrupted launch check Process records
before trying again.

The URL records open terminal IDs and the selected pane. Reload preserves
an explicitly empty workspace. Opening a fresh root URL chooses a live,
attachable terminal if one exists. The sidebar, spacing and split direction
are preferences in this browser. Other browsers and the native layout are
independent. Tabs sharing a server origin can share sign-in cookies.
Sign out closes this page's views. On a trusted local listener a new
browser navigation can sign in automatically.

## Server access and recovery

- Use the same unprivileged account and store as the running processes.
  The first browser page needs no SSH command, system service setup or
  direct filesystem access. A managed shell runs under the server account.
  Grant operator access only to people trusted with that account.
- Use `backmux web status` to distinguish the listening address from a
  browser URL. In the native **Server** window edit Local IP and Local
  port separately. Enable LAN access for HTTPS and set a password.
  `0.0.0.0` listens on all IPv4 interfaces. Use a reachable network IP
  or hostname in the browser. Check the network route and firewall
  policy if the listener exists but another device cannot reach it.
- With the local CA, verify its SHA-256 fingerprint against the host's
  `backmux web status` over a trusted channel before trusting the certificate.
  Never disable certificate validation. Keep plain HTTP on loopback.
  A proxy must use the server's configured trust and origin rules.
- An address-in-use error means another listener may own the port.
  Check `backmux web status` and `backmux logs backmux-web`. Choose an
  unused high port if a bind fails for lack of permission. For public
  certificates, check the separate HTTP challenge and HTTPS listeners.
  This UI needs no root access or new capabilities. It never changes the
  host firewall or grants the executable privileged ports.
- If sign-in fails, request a fresh link with `backmux web link`. The page
  also shows the configured password, passkey and SSO methods and an
  access token fallback. Viewers cannot start terminals, send terminal
  input or take resize ownership. They can download output logs and plain
  text when available. Raw logs and recordings require operator access.
- Use `backmux web restart` to apply saved listener changes and
  `backmux web stop` to stop the service. Stopping the service interrupts
  streams. The process manager retains the shells.

## Native and browser feature map

The reference is the running console, particularly
`src/console/mux_bar_menus.c`, `mux_keys.c`, `mux_manager_keys.c` and
`crates/backmux/src/web_panel`. The proposed interfaces in
[Web interface and remote agents](web-interface-spec.md) are not a list
of implemented APIs.

| Native function | Browser workflow and boundary |
| --- | --- |
| Shell, pane focus, splits, zoom, detach | Open, split, maximize and close independent browser views. For the original pane tree, floating windows, saved layouts, Homes and key bindings open a native console. Browser splits do not mutate those layouts. |
| Record Manager, background services, retained processes | Process records lists names, IDs, types and state, including ended records. Select a live terminal to open it. Use Record Manager or CLI for lifecycle changes, logs and recall. Non-terminal services have no attachable screen. |
| Terminal mouse, keyboard, resize, rewind, search, recording and export | Each pane embeds the existing libth player. Backmux grants resize ownership per stream. Additional operators can send input. Viewer size changes stay local. Browser and OS shortcuts may intercept native keys. Use the native menu where possible. |
| Machine links and remote sessions | Machines reads cached metadata. Online remote cords can have live streams. A linked-machine list entry alone has no browser stream. Use the native console for linked-only terminals or legacy brokers. Manage links on the host. |
| Todo, chat, agents, activity and review | With AI enabled the sidebar opens existing Board views in new tabs. Use the Board navigation for Today, Review and Operations. Agent launch, approvals and step-up requirements continue to follow native controls and server policy. |
| Server, settings, help | Server shows the actual listener values and project. Workspace settings are local to the browser. Use native Server for configuration, password and certificate administration. Restarting the server from its console can interrupt the browser connection. |
| Weather, effects, prefix, action buttons, Vault and sharing | Native console or CLI only. Player display effects are local. No new secret handling, machine pairing, sharing grants or compositor behavior. Use a trusted local terminal for sensitive setup. |

The browser shows a snapshot on load, refresh, return to the tab and
after creation. It does not replicate terminal state into another store.
It cannot infer operator intent after process replacement. Missing IDs do
not redirect input to a different process. Reconnect after network
restoration or use the visible recovery controls.

## Frontend and packaging

The [Vite project](../web) uses plain JavaScript and CSS. Node is only
needed to edit, rebuild or test the frontend. From the repository root run

```sh
cd web
npm ci
npm run format
npm run lint
npm test
npm run build
npm run check
cd ..
make backmux backmux-test
make lint
```

Commit the Vite sources, lockfile, `web/embedded/desktop.js` and generated
`crates/backmux/src/web/desktop_asset.rs` together. The Rust include carries
a content digest so the existing Make dependency scan sees changes.
`npm run check` independently rebuilds in memory and rejects stale output.
The Axum service ships the module at `/desktop.js`. It uses the existing
`/spake2.js` and the server-rendered player template at `/`. The board
remains at `/board` when enabled. There is no development server, CDN or
Node process in the installed product.

Run `cd web && npm run browser` with the corresponding Playwright Chromium
installed, or set `BACKMUX_CHROMIUM` to a compatible executable. By default
the test uses `../backmux-test`. Set `BACKMUX_TEST_BIN` to an absolute
path to verify a staged release binary. It creates a temporary Git project
and private Backmux store, runs a loopback service and launches real shells.
Check `tests/test_wave10_destination.py` for wire, role and playback tests.

## Future desktop host

A Tauri webview could navigate to the validated Backmux server origin
after the existing manager reports readiness. Keep cookies, login and
CSRF on that origin. Use the same browser paths through
`web/src/connection.js`. It owns JSON requests, WebSocket URL construction,
downloads and Board navigation. The existing authentication client and
player own their protocols. `player.js` only mounts an isolated player
document and maps focus, session status and recovery. It does not decode
terminal bytes. Each stream negotiates with the existing server and
requests its own catch-up. No native command bridge is required.

A future wrapper must separately review certificate trust, secure login
handoff, passkeys, external windows and downloads. A bundled file origin
cannot assume permission to use the HTTP origin. No CORS exception,
privileged webview API, Tauri dependency or installer is included.
