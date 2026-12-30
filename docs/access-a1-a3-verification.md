# Server access A1–A3 verification

Scope: `feature/next-access-a1-a3`, tickets #197, #84 and #198. The authoritative
contract is `origin/feature/progressive-search-spec:docs/proposals/backmux-next/ACCESS.md`.
The worktree is `/Users/rich/backmux-wt-access-a1-a3`; the primary checkout and
installed executable are not replaced, and no GitHub push is performed.

## Implemented behavior

- Server Guided and Advanced views share configuration, preserve custom endpoints,
  and separate edited, saved and actual running settings. Host and port edits,
  full endpoint paste, IPv6, cancel/retry, and Apply work at compact sizes.
- Runtime status requires the managed process and exact execution identity. Bound
  sockets supply connection addresses; wildcard URLs use current interfaces.
  Open reports a missing URL instead of inventing loopback. Failed Apply identifies
  the surviving listener or restarts the previous launch settings while preserving
  independently edited saved configuration.
- Diagnostics retain operation, endpoint, underlying error and recovery guidance;
  long details scroll and can be copied with credentials removed.
- LAN certificates contain explicit CA:false, SKI and AKI. Leaf AKI matches the
  persisted root SKI, including custom identifiers. Valid existing roots remain
  byte-for-byte unchanged. Repairing a root that lacks SKI preserves its signing
  key but changes its certificate and fingerprint.
- Pair device creates a single-use seven-word invitation and enables local
  discovery. The desktop Server window accepts masked input and uses trusted
  installed local code for pairing. Remembered associations reconnect without a
  new phrase. The local browser relay is a retained Backmux Service and survives
  its initiating helper's exit; stop/restart uses normal process management.
- The helper confirms the server identity and returned trust metadata through the
  existing SPAKE2+ path, then uses normal certificate verification with association
  scoped trust. No system CA changes or long-lived keys need to be copied.
- Revoke invalidates paired HTTP sessions and credentials, rejects new terminal
  connections and closes idle active paired terminal streams. Temporary viewer
  credentials have independent lifetimes.

## Evidence and reproduction

Run from this worktree:

```sh
make lint
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --nocapture
make -j8 backmux backmux-test CARGO_PROFILE=dev-fast
BACKMUX_TEST_BIN=./backmux-test bash tests/test_web_panel.sh
python3 tests/web_service.py ./backmux-test
BACKMUX_TEST_BIN=./backmux-test python3 tests/test_access_a1_a3.py
```

The final ticket review messages carry the commit and complete command output.
Local logs are retained in `/tmp/backmux-access-verification/` for this session.
Final verification: workspace tests **808 passed, 0 failed, 4 pre-existing ignored**;
Clippy passed with `-D warnings`; lint completed in under one second with all files
within the enforced size limit. Both native binaries built successfully. Native
panel, desktop pairing/export, service lifecycle and access integration checks
all passed.

`lan_ca_tests.rs` invokes Python `ssl.create_default_context(cafile=...)` with
`VERIFY_X509_STRICT` and performs a real TLS ping/pong. It covers a fresh root,
an existing historical root, a custom root SKI and missing-SKI repair. The negative
fixture reproduces **Missing Authority Key Identifier** with the old leaf shape.
This uses the independent Python/OpenSSL validator, not the Rust verifier alone.

`tests/test_web_panel.sh` drives the actual mux at 64×18, 80×24 and 120×40.
It edits the first octet, uses Home/End/Delete, retries an invalid port, pastes
wildcard and bracketed IPv6 endpoints, cancels, reopens and applies while stopped
and running. It also checks a busy port, surviving listener, diagnostics, restart,
authenticated Open and stop. Deterministic unit cases cover two interfaces, DHCP
changes, missing URLs, stale identities and failed restart rollback.

`tests/test_access_a1_a3.py` uses isolated host and desktop stores, ephemeral ports,
strict TLS, the served JavaScript SPAKE2+ client, real terminal frames and Ping/Pong.
It checks discovery, wrong phrase, single use, discovery-disabled direct fallback,
managed relay survival/reuse/restart, remembered host name, fixed-port reuse after
an ephemeral launch, HTTP and WebSocket revocation, and viewer independence.
Phrase values are passed through stdin or memory and excluded from logs and argv.

The desktop panel was also driven through a real isolated mux: masked phrase entry,
explicit Host URL, paired-host persistence in the desktop store, remembered
Reconnect, and public CA export with scrollable fingerprint/trust instructions.
Open browser was Off for this test, so it did not touch the user's browser.

## Separate-machine browser demonstration

Host: this macOS worktree's isolated managed LAN server, bound on an ephemeral
wildcard HTTPS port. Client: `desktop-s529g96` Linux, Chromium 159 in a fresh
temporary profile. The native encrypted Backmux peer transport carries only the
test control input; browser HTTPS and terminal WSS connect directly over the LAN.

The public LAN CA was explicitly installed in the client's isolated NSS database.
There was no certificate bypass or browser verification override. The browser
loaded `/pair`, submitted the one-time phrase, received a `paired-device` session,
created a terminal and sent input over its actual WebSocket. The terminal checked
the input, echoed it and exited successfully. Evidence: 267 binary bytes, frame
tags `[1,5,8]`, `childExitCode: 0`, `terminalStopped: true`; elapsed 1.70 seconds
after the fixture was ready. No graphical elevation prompt occurred because the
trust store was temporary and user-owned. Temporary profiles and host processes
were removed afterward.

This demonstrates the **direct trusted-HTTPS browser** route. The fresh scoped
helper route is separately exercised with empty client stores; these results must
not be described as a browser obtaining trust from an untrusted page.

## Review limits and related defects

- The helper is part of installed Backmux. This change does not create a signed
  installer or establish a new software-distribution trust chain.
- Direct-browser CA trust is an explicit client installation step; the Server
  window exports the public certificate and explains the required trust action.
  No automatic global trust installation is claimed.
- The phrase is hidden by default; reveal and CLI invitation output are blocked
  inside managed recorded panes. External screen-sharing/recording software is
  outside Backmux's control; only reveal in a private top-level client.
- Closing Server leaves an underlying visible Todo window without focus in the
  existing compositor. Native verification clicks Todo before using W again.
  This is reported in #197 Comment1268; no C focus policy was changed here.
- Full parallel testing exposed an existing terminal-history file lock retained
  by concurrently inherited descriptors. A scoped explicit unlock fixes it on
  every exit; the original assertion remains and a duplicate-descriptor
  regression covers both success and rejected input.
- An existing recording-search fixture depended on process-wide current directory,
  which Unix socket helpers temporarily change on macOS. It now sets an explicit
  absolute project/caller path; all page-boundary assertions remain unchanged.
- macOS native linking may report cached objects targeting macOS26.2 while the
  link target is26.0. These are linker deployment-target messages, not Clippy
  warnings. No clean/rebuild of unrelated cached dependencies is performed.
