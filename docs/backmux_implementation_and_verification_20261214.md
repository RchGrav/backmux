# Backmux integration and verification report

Backmux now shares an application programming interface (API) for local actions, background operations and recording investigation.
The tests below cover a development tree based on `a9ad0ec`, including changes recovered after a Windows Subsystem for Linux (WSL) restart.
Backmux uses [libth 9251f4c](https://github.com/RchGrav/libth/commit/9251f4c89f70da65d8c419857edc5bd433c6c836) for recording and search.
The installed executable remained unchanged.
The [consolidation record](internal-api.md) maps the current implementation to roadmap stages 0 through 6.

## Work log

The times below are in Coordinated Universal Time (UTC) on December 14, 2026.
Each entry describes the build tested at that stage.
Later checks cover changes made after that build.

| Time | Work and observed result |
| --- | --- |
| 14:36–14:55 | Preserved the interrupted work. Compared the installed and staged interfaces at 39×16 and 80×24. Fixed selection visibility, mouse targets and the displayed sandbox decision. |
| 14:55–15:16 | Separated prompt acceptance from completion. Checked broker recovery, control transfer, foreground state and cancellation with simulated Agent Client Protocol (ACP) traffic. |
| 15:16–15:41 | Restored adaptive search retention. Compared archive reads, allocated memory and reversal cost. Exercised progressive search in the native player and Chromium. |
| 15:41–16:12 | Moved local actions out of the Model Context Protocol (MCP) server. Added recording searches, occurrence references, bookmarks and exact reconstruction. Tested two clients against a local recording. |
| 16:12–16:39 | Added broker history and file changes to the shared API. Checked stale references, asynchronous prompts, declined permissions and targeted cancellation. |
| 16:39–16:54 | Exercised a simulated ACP version 2 session in the native interface. Verified message revisions, tools, plans, child activity, Boolean options, observer attachment and control transfer. |
| 16:54–17:09 | Exercised the cached registry with isolated adapter processes. Distinguished a session listed by the harness from a successful empty list. Tested new temporary homes separately. |
| 17:09–17:16 | Reproduced mixed build profiles. Verified a clean compact executable against a build that switched profiles. Repeating the same profile recompiled no C objects. |
| 17:16–17:28 | Fixed long gateway socket paths and misleading sign-in advice. Routed Codex and Claude Code to a local provider. Verified streamed text and usage counts. |
| 17:28–17:33 | Tested OpenCode in a Git project. Traced a failed first prompt and a successful retry. Measured a separate first turn with the sandbox network set to `none`. |
| 17:33–17:38 | Reproduced earlier scrollback in a frame from a later run of the same process record. Restricted occurrence reconstruction to the selected run. All five recording API tests passed. |
| 17:38–17:58 | Applied the run boundary to native playback, HTML export and direct frame reads. Replayed ten rapid launches of one program. Each run showed its own screen. |
| 17:58–18:03 | Read a retained recording by name after purge removed the process record. Fixed blank video exports for programs that exit before the second frame. Inspected both video styles. |
| 18:03–18:11 | Replaced idle checks in standalone playback with event notifications. Fixed mouse reporting, filter hints, empty tabs and small terminal sizes. Sixteen related shell tests passed. |
| 18:11–18:17 | Reproduced operation and search ID reuse across two MCP clients. Verified stale ID rejection and corrected UTF-8 decoding across partial reads. |
| 18:17–18:21 | Routed two GLM turns through a local test provider. Confirmed that Backmux displayed zero percent for a nonempty context. Changed the indicator to `<1%`. |
| 18:21–18:30 | Checked provider commands and model filtering. Reduced peak memory for a 100,000-row usage summary from 130,776 to 4,844 KiB. Token counts matched. |
| 18:30–18:37 | Connected /provider, /models and /bmux to shared command parsing and a persistent local client. Preserved draft input during a delayed response. Cancelled a simulated turn and sent another. |
| 18:37–18:45 | Started the installed GLM adapter using its cached package. Changed the native model with the mouse. Confirmed the new selection through the broker. |
| 18:45–18:51 | Inspected route confirmation at 48×16. Fixed provider credential selection and missing budget information. Navigated 100,000 synthetic usage records in the interface. |
| 18:51–18:59 | Tested multiline provider events split into one-byte HTTP chunks. Codex, GLM and Claude Code returned the expected text through a local provider. Checked incomplete usage separately. |
| 18:59–19:00 | Reproduced a duplicate error in the native interface. The prompt API returned an escaped error object in its message. |
| 19:00–19:05 | Kept partial prompt output on error. Separated the protocol code from the diagnostic. Verified one error before the next prompt in the native interface. |
| 19:05–19:08 | Exposed cumulative gateway counts and the last error in broker status and `/context`. One GLM prompt triggered three provider requests. The test provider rejected all three with HTTP 429. |
| 19:08–19:11 | Reproduced an export from a blank 24×7 dialog. Blocked hidden actions. Verified a resize instruction, draft recovery and the selected field in a 40×7 editor. |
| 19:11–19:14 | Reproduced two Esc keys acting as one input and a check mark changing to a replacement character. Verified both fixes with real terminal input. |
| 19:14–19:20 | Reproduced an empty change list and two blank diff entries with a simulated version 2 agent. The agent reported four files. |
| 19:20–19:21 | Completed a clean Clang 18 build and test run on the 19:07 snapshot. The main shell suite passed 436 tests and skipped 17. |
| 19:20–19:26 | Verified matching changes in the live interface, a stopped broker log and `bmux.sessions.changes`. Metadata-only changes have no line counts. |
| 19:26–19:29 | Checked complete keyboard hints at nine widths. Verified that shortening a rename in the panel preserves the original path in the API. |
| 19:29–19:32 | Verified that the latest session starts empty after `/clear`. Found that the previous prompt still appeared in the title. Reproduced a stale draft in `/resume`. |
| 19:32–19:36 | Shared prompt and reply handling with project history. Moved preview loading off the input thread. Tested replacement messages and sparse log numbers. |
| 19:36–19:39 | Verified the final reply at 33×13. Switched to a second session during a large preview at 55×16. The second preview remained selected. |
| 19:39–19:41 | Shared broker discovery, process identity and launch code. Verified that a renamed Backmux executable no longer lists its own interface as a project conversation. |
| 19:41–19:44 | Reproduced a closed worker descriptor after removing the resize handler. Gave the handler its own writer. Moved the broker connection into the ACP module. |
| 19:44–19:49 | Verified two cancellation races and the resize handler. Eight native interface suites passed. |
| 19:49–19:54 | Connected recording searches and background operations to the caller's event loop. Verified independent readers, cancellation, closing and search edits. |
| 19:54–19:57 | Tested 12 concurrent MCP reads. The server used five threads instead of 16. Cancelling 11 requests left the operation running. |
| 19:57–20:01 | Shared the console probe with `access.self`. Verified refused broker launches with FIFO selected and with Unix sockets denied. Reproduced an intermittent attach failure. |
| 20:01–20:04 | Reproduced an 80-column first frame on a 40-column terminal. Combined the initial size and client mode. Verified 40 attachments with Unix sockets denied. |
| 20:04–20:09 | Reproduced an ignored field in `bmux.usage.list`. Added method descriptions, input validation and explicit command selection for trusted local applications. |
| 20:09–20:14 | Reproduced a mismatched broker lookup. Checked all 19 saved routes from local adapter runs after fixing lookup. Verified method help at 72×18 and errors at 45×15. |
| 20:14–20:17 | Verified the first FIFO run. Measured 45 subprocess launches while describing 45 commands. Captured the original help output for comparison. |
| 20:17–20:21 | Shared command help with the application and MCP. The FIFO suite passed 416 tests. Denying Unix sockets passed 408. |
| 20:21–20:23 | Compared 261 redirected help results across reader modes. All matched. Inspected terminal help at 48, 53 and 64 columns. |
| 20:23–20:26 | Reused an open log segment for identification and paging. Tested log replacement, a damaged tail and late pages. |
| 20:26–20:30 | Isolated a sanitizer test failure. Both builds recorded three voluntary context switches during a two-second MCP wait. |
| 20:30–20:33 | Reproduced stale credential masks after creating and updating a vault. Verified current masks on an open connection and an attached agent. |
| 20:33–20:35 | Reproduced a synthetic credential split across two agent messages. Verified cancellation after a vault change and restricted access to credential previews. |
| 20:35–20:42 | Tested active vault changes and split credentials in agent text, terminal updates and the event log. |
| 20:42–20:48 | Replayed interleaved single-character messages and base64 terminal output after adding a credential. Checked pages of 1, 5 and 500 events. |
| 20:48–20:51 | Reproduced unmasked synthetic values in tool text, ruler output, JSON and PNG. Compared the revised CLI and MCP images. |
| 20:51–20:55 | Reproduced premature interruption notices and an empty activity label at 24×12. Verified completion during cancellation and an acknowledged stop. Ten interface suites passed. |
| 20:55–21:02 | Reproduced three invalid message requests. Consolidated the schemas and handlers. Retried all three in an empty store. No process started. |
| 21:02–21:05 | Verified delivery after a pane request failed. Reproduced unmasked delivered messages. Checked the CLI list and single-message output for a terminal and a broker. |
| 21:05–21:10 | Rotated a synthetic credential during an MCP monitor operation. Verified cancellation and the diagnostic for an empty inbox. |
| 21:10–21:14 | Reproduced a rejected history continuation and a truncated native event page. Checked 48 events, a second page and the command help. |
| 21:14–21:18 | Reproduced 13 simultaneous links claiming the same name. Checked distinct names, suffixes above nine and names at the 64-character limit. |
| 21:18–21:22 | Sent messages to an offline link through the CLI and MCP. Verified the destination name after reconnecting and after another host requested it. |
| 21:22–21:26 | Replaced a one-second refresh with change notifications. Measured linked terminal starts and exits. All 39 selected shell tests passed before adding new tests. |
| 21:26–21:29 | Reproduced the first live message arriving as history. Verified two chat renames, two inbox writes, layout changes and a history transfer over 256 KiB. |
| 21:27–21:29 | Reproduced a sanitizer link failure after the main suite passed. Linked the history test with the Rust application. The isolated test passed under GCC and with sanitizers. |
| 21:30–21:33 | Reproduced duplicate chat messages after a rename and reconnection. Verified a new message after preserving the original sender identity. |
| 21:33–21:41 | Reproduced two blocked linked machines and an incomplete process list. Tested 500, 1,024 and 4,380 process records per side. |
| 21:41–21:48 | Replaced timed test loops with change notifications. Checked the CLI and MCP diagnostics for invalid remote commands. All 38 selected tests passed. |
| 21:49–21:51 | Read the architecture investigation. Reproduced two silent executions with the same process record ID, run_id and log offset. |
| 21:50–21:56 | Reproduced a search failure on a 9,699,804-byte log. Verified a two-line page, the last line and a page ending exactly at the limit. |
| 21:57–22:01 | Paused a CLI waiter across two silent executions. The previous build returned 42 for the first execution. The revised build returned 19. |
| 22:01–22:05 | Checked the execution change with 167 selected shell tests. All passed. Verified the libth tests, Clippy and the WebAssembly build. |
| 22:06–22:10 | Fixed five libth Clippy diagnostics on Rust 1.100. The [hosted checks](https://github.com/RchGrav/libth/actions/runs/49405381566) passed at `9251f4c`. |
| 22:12–22:24 | Separated the build profiles. Checked five selections and compared each executable with its local shim. Verified the four prebuilt shims separately. |
| 22:24–22:31 | Fixed the standalone profile test's compiler path for Cargo dependencies. The clean five-build check passed in 345 seconds. Removed the empty archive that the macOS linker rejected. |
| 22:25 | Paused the broker during exit. A screen wait missed the final output. After recall, the same wait could match the preceding execution's screen. |
| 22:26–22:31 | Fixed test file ownership and MCP driver identity. All eight root-runner cases passed under Podman and as a local user. The local container used a temporary machine ID. |
| 22:31–22:37 | Ordered final screen publication and exit stamps. A stopped broker reproduced a missed match. After recall, the previous screen no longer satisfied a wait. |
| 22:37–22:44 | Read process observations from the local store. Bound background waits before acceptance. Restored a saved execution in a new MCP host. |
| 22:44–22:51 | Reproduced a skipped Rust edit during compilation. Checked the build start time and verified five profile selections again. All three cached switches reused the original binaries. |
| 22:48–22:52 | Restricted automatic removal to the selected execution. All 62 selected Linux tests passed, including Docker, MCP, removal and wait checks. |
| 22:50–22:52 | Ran the seven previously skipped Vim and HTML tests in an isolated container. Rebuilt the Linux test image with Node.js and verified its tool paths. |
| 22:54–23:00 | Held the parent after fork. A short program could finish before the parent learned its PID. The child now reports its PID before exec. |
| 23:00–23:08 | Scoped signal handling to the client thread. Made concurrent PNG checksum initialization safe. Added a direct local terminal service and kept the command fallback. |
| 23:08–23:13 | Checked delivery before timeout, cancellation, disabled mouse reporting, alternate screens and saved exit status. Eight concurrent PNGs matched the CLI after a vault change. |
| 23:09 | Reproduced a workspace failure. Two terminals reported the same zone immediately after a swap. |
| 23:13 | Held a client after connection and recalled the process. The client reported `run_changed` and `undelivered`. The replacement received no input. |
| 23:16–23:18 | Joined soft wraps for live and saved searches. Verified a split word and a space at the right edge. The PNG remained byte-identical. |
| 23:18 | Disabled the Linux descriptor path in a test client with a long store path. The client created and removed 28 temporary links. |
| 23:19–23:20 | Checked a malformed regular expression before delivery. Local socket and FIFO tests verified that the terminal received no input for the invalid request. |

## Terminal transactions

An isolated Linux client ran seven local requests against a shell in a 64×15 terminal.
It inspected the process, sent two steps, waited for a match, sent input, resized the terminal and read the screen.
One step timed out after sending input.
Tracing counted ten Backmux command launches through the previous adapter and zero through the new service.
The counts exclude the test driver and the MCP server itself.
Both versions produced byte-identical PNGs during execution and after the program exited with status 33.

A separate timing test used an 80×24 shell with echo disabled.
Each step sent a unique input line and waited for its reply.
Each run had five warmup calls and 30 measured calls.
The two command runs had medians of 7.054 and 7.386 milliseconds.
The two direct runs had medians of 2.753 and 2.839 milliseconds.
These local measurements preceded the final validation changes.
They exclude authentication, remote hosts and inference.
| 23:21–23:24 | Paused the receiving terminal in each direction. All eight replies showed a duplicate zone even though both terminals eventually displayed the correct panes. |
| 23:24–23:26 | Applied pending assignments before reading the view. The same eight swaps passed. The Codex ACP interface ran local commands against two test terminals. |
| 23:27–23:33 | Reused the compositor request handler directly. Cancelling a pending move withdrew its request before the paused terminal resumed. Both terminals kept their zones. |
| 23:33–23:37 | The faster path exposed an early reply after layout changes. Waited for confirmed ownership and applied queued bus messages before reading the map. |
| 23:37 | Verified 100 rapid swaps and three runs of the layout sequence. All 25 related shell tests passed. The workspace trace used zero internal commands, down from seven. |
| 23:38–23:44 | Compared terminal, pipe, job and service launches. A service with exit tracking supplied a fifth case. All five required a second lookup for the execution ID. |
| 23:44–23:50 | Returned the execution reference at publication. The Codex ACP interface ran all five cases with a Unicode argument, a working directory containing spaces and a literal environment override. |
| 23:50–23:55 | A system job returned 83 by ID and `store_changed` by reference. Verified restored waits in both stores after the fix. All 23 selected container checks passed. |
| 23:56 | Traced three jobs per build. The new path used three isolated workers and zero internal launch commands. The worker arguments omitted the environment override. |
| 23:56 | Median launch time for 25 jobs per build was 7.67 ms before and 7.43 ms after. The sample does not establish a speed improvement. |
| 23:57–23:59 | Cancelled after launch admission. The receipt still identified exit 27. Failed record and public index writes returned no receipt. Both container regressions passed. |
| 23:59 | All 46 focused Rust tests passed. Nine MCP and help checks passed locally. The root-only check ran in the container. Inspected updated help at 48×16 and 80×24. |

## Build profile selection

The default and compact builds now keep separate objects, generated sources, linked programs and local shims.
Make compares the selected program with the public executable before replacing it by rename.
The local shim comes from the same profile as the executable.

I built a Linux x86-64 source snapshot with GCC and two parallel jobs.
The test requested the static, dynamic and test programs and the local shim together.
Each program contained one copy of its compressed shim.
The decompressed bytes matched the stripped shim.
The table gives SHA-256 prefixes for the static program and the compressed shim.

| Selection | Static bytes | Program | Embedded shim | Elapsed |
| --- | ---: | --- | --- | ---: |
| Default | 30,249,664 | `d7b4932c5b44` | `8cd100f6ce58` | 206.662 s |
| Compact | 15,228,768 | `25ab64ce5674` | `100d5036f464` | 179.258 s |
| Default | 30,249,664 | `d7b4932c5b44` | `8cd100f6ce58` | 0.319 s |
| Compact | 15,228,768 | `25ab64ce5674` | `100d5036f464` | 0.317 s |
| Default | 30,249,664 | `d7b4932c5b44` | `8cd100f6ce58` | 0.316 s |

All four program hashes matched their first builds on each return.
The last three selections ran no compilation, link or Cargo build commands.
The small regression test also passed with GNU Make 3.81 using whole-second timestamps.
A separate check simulated a Rust edit made after Cargo read the source.
Make now compares input times with the start of the last successful build.
A second clean profile test took 390 seconds and verified all five selections again.
Run `python3 tests/check_build_profiles.py` for the full Linux check in a temporary directory.

I separately supplied four prebuilt shims for Linux and macOS on x86-64 and Arm64.
With `BUILD_SHIM=0`, both profiles embedded all four files.
With `BUILD_SHIM=1`, each used its own Linux x86-64 shim and the other three files.
I compared the embedded bytes without running the remote programs.

## Execution identity

The [architecture investigation](https://github.com/RchGrav/backmux/blob/b1ff9f28455e0fa1ef17390e485dbd9f914db722/docs/architecture/D-API-design.md) described two silent executions sharing one process record.
I reproduced the issue with `server -w`, `wait --exit` and `recall`.
Both executions had the same `id`, `run_id` and zero log offset.
The first exited with 19. The second exited with 42.

Backmux now assigns a separate 128-bit ID to each launch.
A supervisor keeps its ID across the child restarts it manages.
The process record retains the previous 32 execution results when a launch replaces the current execution.
Only a known exit code can satisfy a wait.
Removing the process record removes this history.

On Linux I stopped a waiter after it registered its directory watch.
I let both executions finish before continuing the waiter.
The old waiter then returned 19. A new wait returned 42.
I also saved the execution reference, closed the MCP host and started a second host.
I renamed the process and reused its original name for a program that exited 71.
The first execution exited 19. Recall produced exit 42.
A new broker connection returned 19 for the saved reference and 42 for the current process.
A changed store, unknown execution and deleted record each returned an error.

The [exit wait guide](mcp.md#resume-an-exit-wait) describes the reference format.
The test also recovered separate exits of 51 and 72 after automatic removal.
These receipts last up to one minute.
Cancelling the background wait left the program running.
This checks application recovery without a Python interpreter.

## Session investigation

Backmux reads file metadata and Git patches from [ACP version 2 tool updates](https://agentclientprotocol.com/protocol/v2/tool-calls).
The simulated agent replaced a draft change list, then sent a patch, a rename, a binary deletion and a copy.
The patch changed one line into two at line 11.
Backmux displayed the file operations without inventing line counts for the three metadata-only entries.
The test checked these results through MCP, `bmux.sessions.changes`, Ctrl-G and `/changes`.
This fixture does not establish support in any particular adapter.

A test log contained one prompt, a revised reply and 100,000 additional terminal events.
Its size was 37,594,877 bytes.
Five runs of `send --seq` and `wait --since` measured the time until the list or preview appeared.

| Median wall time on WSL | Earlier GCC build | Revised build |
| --- | ---: | ---: |
| Open the session list | 174 ms | 9 ms |
| Load the selected preview | 91 ms | 92 ms |

The two builds differed in other changes.
The revised list took 261 ms on the first run in a new test home.
The preview still reads the log to apply message revisions in order.

## Evidence from terminal sessions

The tests used isolated home directories, a staged installation and Backmux terminals.
The driving commands included `send --seq`, `wait --since` and `peek --image` with the coordinate rulers.
MCP `step` sent input, waited for a condition and returned a screen capture.
The native tests included 48×16, 68×18, 80×24, 92×27 and 96×26 terminals.

A rapid Enter after a search previously lost the selected occurrence.
The native player now remembers the request during discovery.
A click outside a scrollable region now leaves an explanation and a way back.
The browser tests checked selection, exclusions, undo, clearing, backspace and seeking.
The tests used Chromium on Linux.

The selected recording was correct when the replay showed the wrong text.
The reader had filled empty rows with lines from an earlier run of the same process record.
Two runs with distinct output reproduced the error in the native player and an exported page.
The regression checks also read both runs after purge removed the process record.

A separate test launched ten runs with successive start times 15–48 milliseconds apart.
The earlier writer rounded each clean end to a 62.5 millisecond frame boundary.
Some writes in the next run then appeared to arrive before the prior run ended.
The writer now keeps the recorded end time for a clean exit.
The video exporter samples the end of the last interval so a short program can display its final screen.

## Record Manager activity

A two-second system call trace showed eight waits in the paused standalone player, including seven timeouts.
After the change, one blocking wait lasted until the quit key arrived.
The standalone list with no running rows also waited until input.
The list still checks live commands once per second where the operating system lacks a change notification.
The compositor and standalone manager watch export progress and process exit.
The worker can finish while the export dialog is hidden.

The native list received new process records and exits without keyboard input.
MCP `step` clicked the Ended tab at column 18, row 6 in an 84×20 terminal.
The 24×10 grid showed the selected tab and hid cells outside the window.
At 22×9, the manager showed the minimum size.
The check covered the standalone list on Linux.

## Search measurements

A local release benchmark searched 50,000 generated logical lines.
The query `error ma` left 400 matches.
The memory figures use glibc `mallinfo2` and include allocations outside the search worker.
The benchmark did not measure peak resident memory.

| Measurement | Before | After |
| --- | ---: | ---: |
| Median first scan, three runs | 1.304 s | 0.281 s |
| Allocated bytes at 400 matches | 9,091,280 | 2,099,344 |
| `pread64` calls in the traced workload | 430,316 | 9,414 |
| Backspace from `err` to `er` | 3.9 ms | 274 ms |

Reversing past a discarded prefix reads the recording again.
Reversing within retained candidates uses memory.
These results include changes to index traversal and page reuse.
They do not isolate the effects of each change.

## Agent history measurements

One local broker held a 37,594,877-byte synthetic event log.
Starting after sequence 90,000, I requested 25 pages of 100 events through MCP.
The response hashes matched.
The read counts come from Linux process counters, which include cached reads and other reads by the server.

| Measurement | Sequential scan | Seek by sequence |
| --- | ---: | ---: |
| Total elapsed time | 1,890.59 ms | 18.69 ms |
| Median elapsed time after the first page | 71.76 ms | 0.67 ms |
| Bytes read by the server | 858,185,230 | 3,825,166 |
| Read calls | 104,783 | 491 |

## Local link measurements

A local client ran `backmux remote serve --link` in a separate home directory.
The timer started before the CLI command and stopped after the client read the updated process list.
These times include starting the CLI. They exclude network transit.

| Local operation | Previous loop, one run | Reused Linux watches, eight runs |
| --- | ---: | ---: |
| Start a terminal | 900 ms | 7.6–11.5 ms |
| End a terminal | 1,001 ms | 6.2–6.7 ms |

During 3.1 seconds without input, the previous loop made 12 reads and three voluntary context switches.
The revised link made zero reads, writes or voluntary context switches during the same interval after the last exit.
Linux reported these counts in `/proc`.
The measurement does not cover lease renewal, reconnection, macOS or filesystems without change notifications.

## Local verification checkpoints

The [failed CI run](https://github.com/RchGrav/backmux/actions/runs/49275763064) included compiler warnings, linker failures, static analysis findings and shell regressions.
An unavailable package repository interrupted the sanitizer job.
A local pass does not establish the status of a new hosted run.

| Linux check | Observed result |
| --- | --- |
| Strict Clang 18 build and tests | 15 application tests passed. 588 core tests passed and one was ignored. The main shell suite passed 441 and skipped 17. |
| Strict GCC build and tests | 15 application tests passed. 591 core tests passed and one was ignored. The main shell suite passed 442 and skipped 17. |
| GCC with AddressSanitizer and UndefinedBehaviorSanitizer | 15 application tests and 591 core tests passed. One core test was ignored. The main shell suite passed 442 tests and skipped 17. |
| Standalone libth | 125 tests passed and two were ignored. [Clippy and the WebAssembly build passed](https://github.com/RchGrav/libth/actions/runs/49405381566). |
| Static analysis | The local cppcheck run completed with exit status zero. |
| Search integration | Native and Chromium playback checks passed against the same generated recording. |

The full local compiler runs preceded the direct terminal changes.
They used isolated source copies and skipped tests that needed sudo.
They included other suites after the main shell test summary.
A separate root-runner test in an isolated Linux container passed all 459 cases with networking disabled.
All ten [hosted jobs for `433ce92`](https://github.com/RchGrav/backmux/actions/runs/49413678420) passed, including both macOS architectures.

## Remaining checks

- Verify a saved execution across a machine restart and a peer reconnection. The new host test used the same local store.
- Check a zone move during primary handover and with a terminal from an older build.
- Check the direct terminal service against older brokers and during remote reconnection.
- Test remote reconnection between physical machines. The linked machine measurements used separate local stores.
- Confirm provider sign-in, billing and harness continuity with authorized accounts. Local inference fixtures cannot establish those results.
- Repeat long recording searches, cancellation and collaborative editing under concurrent load.
- Check presentation effects and weather during live terminal resizing, playback and recording.
