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
