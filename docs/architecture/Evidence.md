# Evidence ledger

**Reading rule.** Source establishes a path. A test file establishes a case the authors specified. Only an executed check establishes a result here. Project reports describe the authors’ measurements. Proposed designs have no runtime status.

## Pass 1 — Source and build inventory

The recursive Backmux tree returned 1,123 entries including directories and the gitlink. The gitlink matched libth main. No later libth commit appeared on that branch. The [repository map](Repository-map.md) records the scope by directory.

| Observation | Evidence | Question for the next pass |
| --- | --- | --- |
| Make links the application archive, C objects, generated inputs and vendored terminal parser. A second target assembles a remote shim. | [Makefile:37](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/Makefile#L37-L137), [Cargo.toml](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/Cargo.toml) | Which execution paths have no local console? |
| Rust exports the C entry point. It handles askpass, standard descriptors and selected first words. The remaining arguments pass to C. | [lib.rs:18](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/lib.rs#L18-L79), [cli/main.c:20](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/main.c#L20-L92) | Can one caller context cover both paths? |
| Rust owns the compositor wait and close obligation. C owns pane memory. A workspace request takes a snapshot on the compositor thread. | [compositor.rs:1](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/compositor.rs#L1-L107), [workspace.rs:31](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/workspace.rs#L31-L80), [app.h](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/include/backmux/app.h) | Which operations need a live terminal? |
| The command table, the Model Context Protocol (MCP) action schemas and the Rust host catalog describe different sets. | [cli/specs.c:52](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L52), [mcp/actions.json](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/actions.json), [bmux/api.rs:19](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L19-L59) | Which actions leave the process, and which retain state between calls? |
| The process record carries identity and run evidence separately. The terminal state carries foreground information. | [types.h:63](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/include/backmux/types.h#L63-L185) | What can survive recall or a lost remote connection? |
| Two lines of terminal history code coexist. | [src/lib.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/lib.rs), [src/rec/mod.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/rec/mod.rs), [console/record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/record.c) | Trace actual recording calls before attributing a codec or a measurement. |

### Development history

The changes below identify when to compare implementations. The source at the pinned revision decides current behavior.

- [a9ad0ecb](https://github.com/RchGrav/backmux/commit/a9ad0ecb7763c12929b533cb0896361d9ef762af) interface, changes: handle startup broker attach race and tool-metadata edit diffs
- [4bcdda26](https://github.com/RchGrav/backmux/commit/4bcdda26224d143ce488786dbcdd845a51f2a08a) console, app, core: add bottom-bar ACP changes inbox, live-disk diff, filter, and editor pane
- [1cf82ff0](https://github.com/RchGrav/backmux/commit/1cf82ff00e9e5f881c5d84e9cc157477bed8b5c8) console, history: surface ACP agents on attach and index project terminal recordings
- [8720fdcb](https://github.com/RchGrav/backmux/commit/8720fdcba9b5d976d7d240e40f6acf390691c329) sandbox, policy, mcp: expose cargo/venice paths, persist default-policy, and scope operator bridge
- [0ced8302](https://github.com/RchGrav/backmux/commit/0ced8302533726cc140e2fe418d9d7e9c594ff50) Complete ACP protocol handlers, print-mode policy fixes, and help clarity
- [3fddac23](https://github.com/RchGrav/backmux/commit/3fddac236b4caf65511e2780135403cef8422801) Read the broker route after ACP joins so the status line shows the selected model
- [1199278e](https://github.com/RchGrav/backmux/commit/1199278e8fad6870e167802e097b3e2b6e84c060) Rebuild the Rust application after changes to nested gateway and interface modules
- [f4e23181](https://github.com/RchGrav/backmux/commit/f4e23181633940b1136638144ca74ba93f5f62b1) Prepare routed adapters, verify MCP tool results and expose connection operations through bmux
- [98e2f32d](https://github.com/RchGrav/backmux/commit/98e2f32dd26f9e31a18a2b85cdfd48cc8183c308) Integrate Rust application lifecycle, MCP actions, project history and ACP inference routes
- [04e02f41](https://github.com/RchGrav/backmux/commit/04e02f41f5bd2ed7a1be7f83ed8054c8d511611f) Filter live and recorded terminal history and seek to selected occurrences
- [8ac30b37](https://github.com/RchGrav/backmux/commit/8ac30b37b548c00ac603a40a6ffa64bbe9006688) Reflow primary screen lines and restore Bash output across pane resizes
- [1cc9af6b](https://github.com/RchGrav/backmux/commit/1cc9af6b3c4a3fcd27753e0cab94c7646e4328d0) Route playback wheels by recorded mouse mode and pointer position without pausing
- [68edd4d2](https://github.com/RchGrav/backmux/commit/68edd4d27c4e2c6df0acb4c140cb45a8314dedab) Scope terminal history to foreground applications and retain ownership of live session jobs
- [3bc6d3be](https://github.com/RchGrav/backmux/commit/3bc6d3be326f26fe6f2d13f2029f786a97c38808) recording, scrollback: switch to Format 6 at zstd level 12 and application-scoped spatial scrollback
- [81fae60a](https://github.com/RchGrav/backmux/commit/81fae60a4ffed520c79cf2ce3489f5464b74f6ce) ui, sandbox: preserve chosen launch policy across failed starts, auto-install ACP adapters for installed CLIs, and update codex sandbox paths
- [90534cd8](https://github.com/RchGrav/backmux/commit/90534cd88c15bfd077009a9436e9fa9064c505ce) recording: fix blank-cell L_ATTR thrashing, revert record-pushline double-recording, skip ended-pane play refresh, bump libth
- [130c429f](https://github.com/RchGrav/backmux/commit/130c429f5e36ee1108fe181164ee2ca11920b143) docs: events plan records the two poll audits and what is still open
- [4e65e286](https://github.com/RchGrav/backmux/commit/4e65e28642239cec107602724820d1ba69a56b2e) remote: link, unlink and rename wait on events

## Pass 2 — Routes and execution

The [internal API inventory](C-Internal-API.md) traces the three catalogs. The first pass missed the argument-free C MCP server. It advertises 40 command tools in this build. The Rust broker advertises five discovery tools by default. We requested every action description from each of three independent brokers. Basic, control and control with system policy described 19, 106 and 120 actions respectively. These are successful descriptions, not completed operations.

The Linux build linked the application, shim and test binary. Backmux application tests passed 11 cases. The core crate passed 366, failed 80 and ignored one. A Python Unix-domain socket creation attempt independently returned EPERM. Of the 80 failures, 76 printed “Operation not permitted”. Four other failures need separate interpretation. The first selected shell run lacked the thst_text example. Building that prerequisite and repeating the selection gave 39 passes and zero failures.

## Pass 3 — Recover the owners and test the boundaries

| Workflow | Implementation and regression evidence | Established here | Remaining question |
| --- | --- | --- | --- |
| Ordinary job and detached service | [cli/docker_run.c:225](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/docker_run.c#L225), [runtime/start.c:476](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c#L476), [tests/test_docker.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_docker.sh) | Four-mode experiment in [B](B-Contributions.md) separated exit retention from output formatting. | Resident cost for real workloads |
| Elevated script | [access/invocation.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/access/invocation.c), [runtime/start_store.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start_store.c), [store/public_index.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/public_index.c), [docs/CI-PARITY.md](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/docs/CI-PARITY.md) | Source trace from invoking home through early log ownership and public selection | Sudo and direct-root behavior on target systems |
| Native supervision and exit | [runtime/restart_supervisor.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/restart_supervisor.c), [runtime/state.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/state.c), [runtime/wait_record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/wait_record.c) | Selected final exit, fast exit, event wait and group lifetime cases passed. | Namespace and platform combinations |
| Shell and live terminal | [runtime/restore.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/restore.c), [console/shell_exec.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/shell_exec.c), [tests/test_terminal.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_terminal.sh) | Directory, workload and pipeline observation passed. Child inspection and shell execution cases failed. | Recheck process observation with normal platform facilities. |
| Layout restore | [tests/test_layouts.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_layouts.sh), [console/mux_layout_member.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_layout_member.c), [store/layout_records.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/layout_records.c) | Zone save, embedded unsaved records, identity, numbered copies, orientation and autoload passed. | Cross-machine return during partial layout failure |
| Remote execution | [tests/test_remote.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_remote.sh), [runtime/start_remote.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start_remote.c), [shim/holder.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/shim/holder.c), [runtime/shim_apply.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/shim_apply.c) | Plain fallback worked with simulated transport. The shim path failed during testing. | Validate disconnect, replay offsets and remote exit on a real pair. |
| Linked collaboration | [tests/test_link.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_link.sh), [runtime/linked_held.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/linked_held.c), [runtime/linked_msgs.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/linked_msgs.c) | Qualified command and manager case passed. Two-way messaging and grace-period cases failed. | No real SSH run or machine migration was attempted. |
| Agent collaboration | [acp/server_msg.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_msg.rs), [acp/server_handshake.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_handshake.rs), [acp/event_log.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/event_log.rs) | Local terminal delivery, message ID and selected event-log masking and recovery cases passed. | Full broker replacement and queue reconciliation need working Unix sockets. |
| Inference | [bmux/gateway/tests.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/gateway/tests.rs), [bmux/models.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/models.rs), [bmux/evaluation.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/evaluation.rs) | Tool-result ID and model normalization cases passed. Independent routes and fragmented streams failed. | Verify the end-to-end gateway with working sockets and actual adapter combinations. |
| History and restore | [tests/check_search.py](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/check_search.py), [tests/check_search.cjs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/check_search.cjs), [src/ffi_search.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/ffi_search.rs) | Reproduced transfer 2783 in the native and exported playback cases. | Cross-version browser and production recording coverage |
| Programming surface | [mcp/screen.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/screen.rs), [bmux/api.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs), [store/record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/record.c) | Delivery before timeout, new interpreter after a wait and replacement after recall were reproduced. | Direct Rust embedding and cross-version snapshot restoration |

### Test record

Linux, ordinary user, temporary test homes. Commands below identify the entry points. Standard Rust dependencies were resolved from the pinned manifests. The shell cases used `BACKMUX_TEST_BIN=./backmux-test`. These selections do not represent the full CI matrix.

| Check | Result |
| --- | --- |
| Build and C tests | Built the native application and shim. Make targets `backmux-test screen-test lines-test crt-frame-test folder-browser-test history-test marks-test viewer-test home-test fx-test` completed. The effect test reported 14 effects. |
| `cargo test -p backmux-core -p backmux-app --locked --lib` | Application 11 passed. Core 366 passed, 80 failed, one public-catalog test ignored. |
| Shell selection 1, three jobs | 39 passed after building the missing `thst_text` example. Included launch, restart, Docker behavior, layout, terminal state, help and PNG rendering. |
| Shell selection 2, three jobs | 8 passed and 12 failed. Three shell exec cases, one live child-observation case, five shim scenarios and three link scenarios failed. |
| Shell selection 3, two jobs | 12 passed. Manager home, folder, multi-instance, retention and export, resize, recording cursor, wait, cleanup, groups, inbox and pipe readiness. |
| Independent libth `cargo test --locked` | 113 passed and two measurement tests ignored. Running the two measurements separately passed both. |
| Web behavior | Node checks for jog, CRT profiles and orchestrator passed. The default Chromium launcher was unavailable. The search check passed with an explicit local Chromium executable. |
| Native and browser search | `python3 tests/check_search.py ./backmux OUTPUT` then `node tests/check_search.cjs OUTPUT` with `CHROMIUM` set. Both checks completed. The oracle contained 4,107 lines. |

**Failure follow-up.** A standalone Unix-domain socket creation returned EPERM. The original core run printed permission errors in 76 failure sections. We reran the four other cases serially. All four failed again. [sandbox/body_tests.rs:102](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/sandbox/body_tests.rs#L102) then printed a proxy socket bind denial before its assertion. [sandbox/server_tests.rs:480](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/sandbox/server_tests.rs#L480) failed the readiness assertion. [acp/server_fix_tests.rs:310](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_fix_tests.rs#L310) encountered a missing path. [acp/probe_tests.rs:450](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/probe_tests.rs#L450) reported a surviving detached grandchild after timeout. Those symptoms deserve separate reproduction. The environment alone does not establish the cause of every failure.

In the shell run, [tests/test_docker.sh:121](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_docker.sh#L121) reported that shell children could not be observed. [tests/test_inherit.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_inherit.sh) failed on prompt and input scenarios. The shim printed an operation-permission error in multiple cases. The difficult paths are explicitly unverified. Review the platform lanes in [.github/workflows/ci.yml](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/.github/workflows/ci.yml) before attributing these results to product behavior.

### Recording chronology and measurements

| Revision | Change relevant to this investigation |
| --- | --- |
| [091c9ae](https://github.com/RchGrav/libth/commit/091c9ae94727353d2adb0bc56913c3321ee3c979) | Presentation, benchmarks and motion or scroll-index prototypes |
| [c873c81](https://github.com/RchGrav/libth/commit/c873c8121c17077e761391e40e17cee01006d7f7) | THK6 integration, blank opcode, default motion and spatial scrollback |
| [d88a16c](https://github.com/RchGrav/libth/commit/d88a16cbfb031b02e4a3d2796047c2d497fc54d4) | Ordered scrollback reconstruction in native and HTML playback |
| [d9f8331](https://github.com/RchGrav/libth/commit/d9f83312a087a2e50a5011831cc69b1d2b73a59b), [3e9b553](https://github.com/RchGrav/libth/commit/3e9b553cfbe48d418de1286ae96c3d67719dcc80) | Anchoring a selected operation, then retaining the whole viewport during redraw |
| [5a5a774](https://github.com/RchGrav/libth/commit/5a5a774c3414731e7072b08f5d5144b487bdb73c) | Logical and screen occurrence search at the playhead |

A final remote branch listing showed only main at the gitlink revision. There was no later published branch head to compare. [Terminal history](Terminal-history.md) reports two independent synthetic experiments against the move recorder.

[tests/measure.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/tests/measure.rs) exercises a different writer. For its 60-second spinner, sparse and full redraw both produced 95,970 bytes. Elapsed recording times were 4.59 and 45.74 seconds in this run. The growing-text case produced 108,335 bytes. A 120 × 40 capture took 27,250 bytes before compression, 1,118 alone and 35 against its predecessor. Equal archive size can conceal significant ingestion work. These timings describe this build and fixture only.

The [project's earlier search report](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/docs/search/verification.md) describes a prior Backmux revision. Our new native live and region PNGs matched the tracked blobs byte for byte. Native seek and four web captures differed at the byte level. The behavior checks passed, including the checksum mismatch. We did not establish pixel equality or the cause of the byte differences.

## Pass 4 — Reconcile discoveries

| Earlier interpretation | Later evidence | Architectural effect |
| --- | --- | --- |
| Detached might imply no exit tracking. | Docker grammar inserts tracking. Native service defaults differ. | Make tracking explicit in the launch plan. |
| A persisted field named `run_id` could bind a restored wait. | It repeated on recall. See [F](F-Python.md#counterexample-and-refinement). | Preserve native start evidence and the original observed outcome. |
| A timeout might mean no effect. | A real MCP call returned sent, timeout and a changed frame together. | Expose partial success at each phase. |
| Session might consistently identify a conversation. | Connection JSON uses a broker ID. A broker can replace its session. | Keep broker, route and segment references separate. |
| All state roots might move with XDG. | A fixture provider moved out of view. The native record remained visible. | Pass roots with context. Avoid silent path changes. |
| A dense change threshold might count changed cells alone. | The bitmap implementation checks encoded ID bytes. A second experiment exercised the eight-style crossover. | Preserve the encoder's actual cost metric. |

The Monty experiments used the 1.7.0 binding and matching crate source. [F](F-Python.md) records the exact upstream revision, method, limits and counterexample. No implementation was installed in either repository.

## Scope and reconciliation procedure

Of 1,038 tracked Backmux blobs, 1,016 local copies matched their Git object IDs. This included first-party source and headers, manifests, workflows, scripts and test sources. The remaining 22 were documentation images or a demo export, a compiled test cache file, and third-party notices or readmes. The separate libth checkout matched the gitlink. Neither exact source retrieval nor a signature scan means every line received equal manual attention.

For a future revision, compare the pinned commits with the new dev tree and its gitlink. Inspect changed dispatch tables, build prerequisites and protocol versions first. Repeat affected workflow fixtures. Reclassify actions by actual call path, remeasure discovery, and update the source pins and unresolved questions together. Keep measured observations attached to their original revision.
