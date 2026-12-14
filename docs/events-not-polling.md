# Events, not polling: inventory and plan

The inventory records the state on December 10, 2026.
Some rows include subsequent changes.

This document lists the places where Backmux code wakes on a timer to check
again, or sleeps and retries. It proposes the order in which to replace them
with events. The rule itself is in [AGENTS.md](../AGENTS.md), section
"Events, not polling". The owner stated it: "if we have polling in our code
we need an event bus".

## Source of the list

agy's read-only audit of dev `6b687be` produced the list. Line numbers
refer to that commit. Claude checked eight entries against the code and
found each as described:

- `src/console/client.c:105,129`
- `src/runtime/start.c:305-308`
- `src/runtime/wait_record.c:67-68`
- `src/runtime/inbox.c:231-232`
- `src/console/broker.c:1480-1483`
- `src/sandbox/sandbox_linux_net.c:392`
- `crates/backmux-core/src/ui/mod.rs:75`
- `crates/backmux-core/src/oauth/tunnel.rs:22`

The other entries are unverified. Each step below checks its entries in the
code before it changes them.

## Waits that stay

Some waits have no event to replace them, or the time itself is the event.
These waits stay, each with a comment that names the reason. The audit gave
these reasons; Claude has checked only the macOS FIFO reason, which a code
comment states.

| Wait | Reason it stays |
| --- | --- |
| The clock and the CPU and memory figures on the bar, redrawn each second | The time is the event. |
| Recording playback frames (`VIEWER_FRAME_MS`) | The time is the event. |
| A user-set `--timeout`, a deadline for a remote host | A timeout limits a wait; it does not replace the event. |
| End of file on a FIFO on macOS (`client.c` probe, `broker.c` 5 ms probe) | macOS `poll()` never reports it. |
| A lock held by another process (`acp/sock.rs:143-156`, the remote `mkdir` lock in `acp/deploy.rs:243-248,311-316`) | `flock` has no pollable wait, and a POSIX shell has no lock wait. |
| A program that switches its terminal to line mode (`broker.c` `initial_input` check) | The audit found no event for a terminal mode change. |
| Accept after the process runs out of file descriptors (`sandbox/server.rs`) | No event reports a freed descriptor. |
| A GitHub Actions run (`scripts/deploy.sh:197-207`) | The remote API gives no local event. |
| Background processes that outlive the program they were started by (`src/console/client.c`, checked every 100 ms) | The kernel gives no event when the last member of a process group exits. |

## Plan

Each step is one branch. Each branch adds two kinds of test:

- a test that measures how soon the waiter wakes after the event, with a
  limit such as 20 ms;
- on Linux, a test that an idle broker, sandbox and proxy do not wake
  during 10 seconds, counted from `voluntary_ctxt_switches` in
  `/proc/PID/status`. The terminal is excluded because its bar redraws the
  clock each second.

1. Add shared wait helpers. In C, under `src/platform`, one call waits for
   any of these, with an exact deadline: a descriptor becomes readable, a
   process exits, a file or folder changes, or another thread wakes the
   wait. Linux uses pidfd and inotify; macOS uses kqueue (`EVFILT_PROC`,
   `EVFILT_VNODE`). Rust gets the same helpers in `crates/backmux-core`.
   Reason: about forty places need the same few waits. One tested helper
   per language keeps them correct, including the order "set up the watch,
   then check the state".
2. Remove timeouts where an event is already in the poll set, and replace
   fixed time slices with the exact time left. These changes need no
   helper.
3. Wait for process exits with the helper (table 3).
4. Wait for record and file changes with the helper (table 4).
5. Send requests between terminals, and approval answers, as bus messages
   instead of files that the other side checks on a timer (table 5).
6. Remove the idle timers in long-running programs (table 6).
7. Change tests and scripts (table 7). Most test waits call `backmux wait`,
   which wakes on events after step 4, so this step comes last.

Step 1 and the `backmux run` waits are done (branch `fix-run-latency`,
merged 2026-12-10): `src/platform/event_wait.c` is the shared helper, and
`client.c` and `start.c` no longer wait on timers. `backmux run -- true`
went from about 930 ms to about 24 ms.

Step 2 is done (branch `events-step2`): `src/sandbox/sandbox_linux_net.c`
waits with no timeout; the host Rust sandbox proxy (`policy_watch.rs`,
`relay.rs`, `body.rs`, `http.rs`, `server.rs`) wakes active connections on
a per-generation wake pipe when the allow list changes and waits the exact
remaining idle timeout; `src/runtime/shim_relay.c` waits until the next
ping, silence, acknowledgment, kill, or sign-in deadline and wakes on
sign-in completion via the `shim_oauth` wake pipe; `src/shim/holder.c`
uses a `SIGCHLD` self-pipe with no idle base timeout (falling back to
250 ms only if pipe creation fails) and exact drain time; and fixed poll
slices in `src/runtime/linked_held.c`, `src/runtime/shim_relay.c`,
`src/runtime/remote_agent.c`, `src/runtime/remote_signin.c`, `src/term/tty.c`
(mislisted below as `src/viewer/tty.c`), and `src/runtime/remote_connect.c`
now wait for the exact remaining deadline or an event. Dedicated wakeup
and idle tests in `tests/test_events_step2.sh`, `tests/shim_oauth_test.c`,
and `crates/backmux-core` cover the sandbox net bridge, sandbox proxy,
`holder.c`, and `shim_relay.c`; the remaining fixed-slice edits in
`linked_held.c`, `remote_agent.c`, `remote_signin.c`, `remote_connect.c`,
and `src/term/tty.c` are covered by code review and existing functional
suites rather than dedicated timing tests.

Steps 3, 4 and 6 are done in part:

- Earlier branches made `backmux wait --exit`, the `--rm` settle wait,
  `end`, `kill`, `restart` and `inbox --wait` wait on events.
- The first poll audit (merged 2026-12-10) did the same for:
  - the `--rm` watcher (`start.c`);
  - `end` on several processes (`signal_many.c`);
  - the MCP child (`src/cli/mcp.c`);
  - the console's last reap and exit stamp (`broker.c`, `src/store/lifecycle.c`);
  - the link's reconnect wait (`linked_machines.c`).
- The second (branch `events-poll-audit-2`) removes these timers:
  - the console's 1 s wake and its 50 ms checks for a sender's record;
  - the 100 ms checks after an attach's console closes (`commands.c`);
  - the 50 to 100 ms checks in `remote_cmd.c` and `linked_rename.c`.

  The sandbox server now retries an aborted accept at once. Its wait after
  running out of descriptors now ends when the sandbox ends.
  `tests/test_event_waits.sh` tests each change against the old timers.

Still open:

- the terminal's 250 ms wake (`mux.c`, `manager_terminal.c`);
- the link's 1 s look at the record folder, which also has to notice a
  process that ends without a record change;
- the remote port scan;
- the sign-in tunnel;
- the `ui` and ACP waits in tables 3 and 4.

### Table 2: timeouts with an event already present, and fixed slices (done)

| Place | Now | Change |
| --- | --- | --- |
| `src/sandbox/sandbox_linux_net.c:392` | `poll()` wakes every 250 ms; the signal pipe is already `pfds[0]` | Wait with no timeout. |
| `crates/backmux-core/src/sandbox/relay.rs:234` | Wakes every 1 s to reach the 5-minute idle limit | Wait for the exact time left. |
| `crates/backmux-core/src/sandbox/relay.rs:17,104`, `body.rs:22,345` | Each connection wakes every 250 ms to check the allow list | A pipe wakes the connections when the allow list changes. |
| `src/runtime/shim_relay.c:415-422` | Waits at most 1 s even when nothing is due | Wait until the next ping, silence or sign-in deadline. |
| `src/shim/holder.c:390` | 1 s base timeout; 50 ms limit while draining | No timeout when idle; the exact time left while draining. |
| `src/link/linked_held.c:150`, `src/runtime/shim_relay.c:234-242`, `src/runtime/remote_agent.c:207-210`, `src/runtime/remote_signin.c:41-53`, `src/viewer/tty.c:135-140`, `src/runtime/remote_connect.c:96-97` | Fixed time slices | The exact time left. |

### Table 3: process exits

| Place | Now |
| --- | --- |
| `src/runtime/start.c:305-308` | The `--rm` watcher checks every 200 ms for the life of the process. |
| `src/term/output.c:218` | Output capture checks every 50 ms with `WNOHANG`. |
| `src/cli/mcp.c:217,231-233` | The MCP child is checked every 50 ms. |
| `src/console/broker.c:1734-1741,1753-1761` | After end of output, 10 ms and 100 ms retries for the reap and the exit stamp. |
| `src/runtime/state.c:173-182` | Waits 25 ms at a time for a process group to empty. A pidfd covers the leader; the audit found no event for other members. |
| `src/runtime/shell_exec.c:105,127,267` | Walks `/proc` every 500 ms. Proposed: keep the socket open and wait for hang-up. |
| `src/console/mux.c` export and chat helpers, `src/console/chat.c:1498` | `pread` with `WNOHANG`; a 1 s wait. |
| `src/runtime/linked_machines.c:432-435` | Sleeps 200 ms between reconnect attempts. |
| `crates/backmux-core/src/mcp/discovery.rs:336-358` | `try_wait` every 20 ms. |
| `crates/backmux-core/src/acp/broker.rs:353-371`, `server_spawn.rs:37-67` | `try_wait` every 20 ms at shutdown. |
| `crates/backmux-core/src/acp/registry_net.rs:160-182` | `try_wait` every 50 ms during a download, with a cancel flag. |

### Table 4: record and file changes

| Place | Now |
| --- | --- |
| `src/runtime/wait_record.c:67-68` | `backmux wait` reads the record every 100 ms. |
| `src/runtime/inbox.c:231-232` | `backmux inbox --wait` and monitoring read every 200 ms. |
| `src/runtime/commands.c:60,74,109` | 100 ms retries after attach closes. |
| `src/runtime/signal.c:124-141`, `signal_many.c:34-43` | 50 ms checks. |
| `src/runtime/list.c:527-549` | 20 ms waits for `--rm` to settle. |
| `src/console/fifo.c:150-156` | 100 ms checks. |
| `src/console/broker.c:1174` | Reads the sender record every 50 ms. |
| `src/runtime/linked_machines.c:351` | Reads the whole record folder every 1 s. |
| `src/runtime/remote_cmd.c:97-118`, `src/link/linked_rename.c:51-55` | 50 to 100 ms checks. |
| `src/console/bus.c:307-308,408-414`, `src/console/mux_share.c:314` | 100 ms and 50 ms checks of `bus/`. |
| `src/viewer/tty.c:76-78`, `src/viewer/term.c:109` | Follows a recording every 250 ms. |
| `crates/backmux-core/src/acp/connection/watch.rs` | Implemented. Broker connections wait for socket creation, process exit, cancellation or a deadline. |

### Table 5: requests between terminals, and approvals

| Place | Now |
| --- | --- |
| `src/runtime/mux_cmd.c:281-282`, `src/console/mux_layouts.c:371-375` | `backmux swap` and layout commands write a request file. The client checks for the result every 50 ms, and the terminal checks for requests every 250 ms. |
| `src/runtime/remote_agent.c:358`, `src/runtime/remote_auth_approval.c:99-122` | Checks for a sign-in approval answer every 50 to 100 ms. |
| `src/console/mux_pane.c:212-229` | Retries every 50 ms while another terminal hands a pane over. |
| `src/runtime/screen_cmds.c:73-96`, `src/runtime/shell_run.c:63-70`, `src/runtime/chat_send.c:43-63` | The sender retries every 20 to 500 ms while the broker is busy. Proposed: the broker queues the request. |

### Table 6: idle timers in long-running programs

| Place | Now |
| --- | --- |
| `src/console/broker.c:1480-1483` | Every broker wakes each second. |
| `src/console/mux.c:268-284,298-310`, `src/console/manager_terminal.c:33` | The terminal wakes every 250 ms or 1 s. The link wait wakes every 20 ms. The FIFO probe also runs on Linux. |
| `crates/backmux-core/src/ui/mod.rs:75,188` | `backmux interface` wakes every 40 ms to read its message channel. Proposed: a reader thread feeds the channel, and the main loop waits on it. |
| `crates/backmux-core/src/oauth/tunnel.rs:22,300-328` | The sign-in tunnel accepts connections by checking every 20 ms. |
| `src/shim/holder.c:354-372` | Every remote process scans for new listening ports every 250 ms. The audit found no event for a new listening port. Proposed: scan only while a sign-in is in progress. |

### Table 7: tests and scripts

| Place | Now |
| --- | --- |
| `tests/lib_runner.sh:57-68,139-154` | Checks test jobs every 100 ms, because bash 3.2 on macOS has no `wait -n`. |
| `tests/test_backmux.sh:550-595,5647,5815-5947` | Shared wait helpers that check every 50 to 200 ms. |
| `tests/test_bus.sh`, `test_map.sh`, `test_remote.sh`, `test_layouts.sh`, `test_view_size.sh`, `test_presets.sh`, `test_link.sh`, `test_sandbox_proxy.sh` | Each suite has its own wait helpers that check every 50 to 200 ms. |
| `tests/test_record.sh:164` (`sleep 4`), `tests/test_chat_name.sh` (`sleep 1`), and others | Fixed sleeps. |
| `crates/backmux-core/src/acp/mod.rs:84` and the server, agent connection and sandbox unit tests | Checks every 2 ms or more. |
| `scripts/recorder_battery.py:177-181`, `scripts/recorder_workloads.py:48-49,91-92` | A flag file checked every 5 to 10 ms. Proposed: a FIFO or a socket pair. |

The tests that fail only under load (branch `fix-test-load-flakes`) may
come from these fixed waits. That is an inference; that branch reports the
cause of each one.
