# crossterm 0.28.1, patched

This is crossterm 0.28.1 from crates.io (MIT license, [LICENSE](LICENSE)) with one
fix. The workspace uses it through `[patch.crates-io]` in the root `Cargo.toml`.
The examples are not copied. `Cargo.toml` allows warnings: a registry build
hides upstream warnings and a path build would show them. Git stores the files
with LF line endings (upstream has CRLF in some): compare with
`diff -r --strip-trailing-cr`.

## The fix

`src/event/source/unix/mio.rs`, in `UnixInternalEventSource::try_read`:

- A window resize (SIGWINCH) reported by the same poll as terminal input is
  queued instead of returned at once, so the input is read too. Upstream returns
  the resize and skips the rest of the poll's events. The input descriptor is
  registered edge-triggered, so the skipped input is not reported again until
  more input arrives.
- Input is read until no bytes are waiting (`FIONREAD`), not only until the
  first complete event, for the same reason.
- A read error other than an interrupt or "would block" is returned; upstream
  retried it in a loop.

Effect in Backmux before the fix: `backmux interface` waits on its input with
its own `ppoll`, which keeps reporting the unread input; crossterm reported
nothing, so the interface used a full CPU core and the key had no effect until
another key arrived. It showed under load as a lost Escape or Ctrl-D right after
a pane resize (CI on dev 6dcb291; reproduced on a Raspberry Pi class machine in
about one run in five).

Test: `batch_tests` at the end of `mio.rs`. It needs a controlling terminal:
`script -qec 'cargo test --manifest-path third_party/crossterm/Cargo.toml --lib batch_tests' /dev/null`.

Not changed: the `event-stream` feature's wake token still returns early;
Backmux does not enable that feature.

## Removing this copy

Upstream issue: crossterm-rs/crossterm#1126 (open as of 2026-12-10; fixes
proposed in #1128, #1154 and #1181). When a crossterm release that ratatui
accepts has the fix, delete this folder and the `[patch.crates-io]` entry.
