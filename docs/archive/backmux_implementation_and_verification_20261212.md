# Backmux implementation and verification, 2026-12-12

## Result

I installed Backmux 0.5.0-68edd4d in `/home/rich/.local/bin/backmux` using the project Makefile and `PREFIX=$HOME/.local`. This is the executable selected by a fresh Bash login shell and by its command cache. No shell configuration or PATH edits were required. The installed and built files both have SHA-256 `afdfe3b9c6fd33e52c5c1d413ddeea72d15af13043e9e944da6508d911121639`.

The installed application scrolled real Gemini CLI help in a nested terminal. Scrolling beyond the first application row left the Gemini banner on screen. Native playback and the standalone Chromium player reached the same earlier help rows. Purge stopped the tested session jobs after leader exit. All detached workloads created for verification were stopped or allowed to exit. No pre-existing Backmux process was visible in this Linux process namespace at the outset. I did not start a permanent test service.

## Source and installation history

| Item | Starting revision | Verified implementation |
| --- | --- | --- |
| /home/rich/backmux, dev | 3bc6d3be326f26fe6f2d13f2029f786a97c38808 | 68edd4d27c4e2c6df0acb4c140cb45a8314dedab |
| crates/libth, main | c873c8121c17077e761391e40e17cee01006d7f7 | d88a16cbfb031b02e4a3d2796047c2d497fc54d4 |

Both source trees were clean at the start and after the local commits. The Backmux implementation commit pins the libth commit shown above. A later documentation commit adds this report. There was one worktree for each repository. The 465ccc7 and 091c9ae pair included the effects and presentation work and earlier recording experiments. The 3bc6d3b and c873c81 pair already wrote THK6, enabled motion compensation and selected level 12. I checked these paths against the spatial recording, Format 6 experiments and hybrid optimization reports dated 2026-12-12.

The executable originally on PATH was 0.5.0-81fae60. The repository binary initially identified itself as 465ccc7-dirty. The older installed executable wrote a THK5 chunk in the compatibility test. Bash skipped copies in other worktrees and named backups in `~/.local/bin`. I left them in place. I preserved the previous installed binary at /tmp/bmxverify/original for the comparison.

During installation I observed an earlier test broker at /proc/335381/exe pointing to the replaced executable marked deleted. After restarting the isolated workloads I checked the outer broker, interactive shell interface and other Backmux processes. PIDs 357126, 357130, 357131 and 357136 all matched device 2096 and inode 206911 of the installed file. This demonstrates persistence across replacement. There is no evidence establishing which processes were present during the user's earlier test.

The build includes the host Linux shim and statically linked libth. The local install skipped privileged AppArmor setup. No sandbox policy, existing remote deployment, user recording, saved profile or layout was migrated or purged. All destructive operations used disposable homes. The original user store was excluded from the tests.

## Terminal capture and scrollback

I reproduced the earlier failure with recognizable PARENT rows. The primary-screen application entered a path that could display logical line history from the launch shell. The viewport selection compared a screen timestamp with an archive byte offset. The previous screen boundary alone could not distinguish two applications using the primary screen. A second loss occurred when a synchronized update displaced more than a screen of rows before the final snapshot.

The broker now samples the foreground process group of the pseudoterminal (PTY) before feeding output. A change closes the previous screen span. Agent detection can select a screen span on the primary screen. Cursor placement, clears, alternate screen and mouse controls also select screen capture. The shim observes foreground changes without the local agent lookup. The recorder publishes a new screen span for readers that open a live recording directly. This fixed a fresh Vim export that initially selected the previous logical shell span.

The screen hooks report damage, whole-row moves and cursor operations. Held changes stage incoming cells against the committed state. An explicit move flushes staged cells before displacement. The final cursor and screen are published together. Ordinary logical output retains the reflowable line path. The live mux checks representation at the archive time and consumes empty spatial history without opening the shell history. Application markers count inherited rows. The spatial reader reconstructs rows from references, retaining fixed rows outside the region. Separate top margins keep a transient command menu out of the main transcript. Reverse displacement removes previously visited rows in the matching region. Equal text at distinct positions remains distinct.

I launched a detached 100 by 32 Bash terminal, sent `backmux shell`, and used the managed 100 by 30 inner Bash pane. I sent input to the outer terminal with `backmux send ui --mouse scroll-up,15,12` and used wait, peek, JSON inspection and PNG captures. The outer mux reported drag mouse mode and the input coordinates. Gemini CLI 0.73.0 reported primary screen, hidden cursor at row 25 column 3, bracketed paste enabled and no mouse reporting. Its local /help used synchronized updates and ordinary line movement. One captured help update contained 142 newlines. In the final exported sample, 132 full-region upward moves occurred in one beat at 3.5625 seconds. The region was rows 0 through 29. Gemini's input area participated in that scroll.

| Exercise | Observed result |
| --- | --- |
| 100 numbered parent lines, then Gemini with no history | The terminal text was identical before and after the wheel event. Gemini itself left PARENT088 through PARENT100 visible above its initial prompt. The wheel revealed no additional parent content. |
| /help, wheel, Page Up, Home, another wheel up | Keyboard Shortcuts moved down to reveal Windsurf, shell command and MCP. Page Up reached earlier commands. Home stopped at the Gemini banner. The next upward wheel stayed there. End restored all 30 live content rows. |
| Ctrl-Space then comma, End, wheel, Home | The reverse player paused at the end. Wheel-up recovered the same three help rows. Wheel-down restored Keyboard Shortcuts. Home selected the start. Focused tests also exercised forward speed, reverse and dragging. |
| Vim with mouse=a and SGR reporting | The alternate screen requested drag reporting. A live wheel moved VIM001 to VIM004 and back. The browser recovered VIM001 from the recorded VIM004 position. |
| Codex CLI with --no-alt-screen and Claude Code | Their sign-in and theme screens used the primary screen with mouse reporting off. The upward wheel showed their own output. No earlier Gemini or numbered region output was exposed. |
| Controlled DEC synchronized partial region | Rows 1 through 28 scrolled. ITEM082 moved to ITEM079 and then ITEM000, with HEADER and FOOTER fixed. After exiting the interface and reattaching, Page Up reached ITEM053. |
| Reopened Record Manager player | End showed ITEM082. An SGR wheel-up moved to ITEM079 at the same paused timecode. Wheel-down returned to ITEM082. |
| Ordinary output | A shell pipeline retained line history. A separate service pipeline without a PTY logged ORDINARY DATA and returned zero. |

## Format and browser checks

The spatial file still uses the THREC005 envelope and .th5 suffix. New chunks use THK6. The archive selects the logical or spatial representation. The move stream uses 16 beats per second. Sub-beat ordinals preserve operation order separately from playback weights. Repeated writes advance by cell count. Each OP_ONE remains atomic for display. The index can address individual displacements inside it by byte offset. OP_BLANK preserves the foreground pen. Incremental row fingerprints drive motion discovery. A rejected motion encoding retains its displacement reference. Dense changes can use OP_BITMAP_GS when smaller. Large slices close at the next active beat after 256 KiB. The asynchronous compressor compares independent and seeded encodings. HTML export makes seed-dependent chunks independently readable. See [libth SPEC amendment A26](https://github.com/RchGrav/libth/blob/d88a16cbfb031b02e4a3d2796047c2d497fc54d4/SPEC.md).

The finished multi-application file f25f54dd2405.th5 had 363 references, including 352 nested references. An independent forward replay and exact seeks agreed on all 374 displaced rows across six cell layers and glyph text. Recompression of this sample matched both levels 11 and 12. The dense sample e6c6a2cfc4ae.th5 was 157,542 bytes before compression and 108,441 bytes after. Only level 12 of levels 1 through 19 reproduced its bytes. The Rust tests covered seeded codec 2, independent extraction, early chunk closure and live tails. They also covered repeated output, reverse seeks, fixed regions, inferred motion and alternate-screen transitions.

The old executable produced legacy.th5. The new installation exported it and Chromium displayed the EARLY rows. Earlier files without application markers cannot recover missing boundaries or evictions.

The HTML reader previously skipped the index. The new reader reconstructs a separate viewport, applies per-frame agent and mouse flags, and preserves the playhead. Agent and mouse bits were respectively 1 and 0 for Gemini, 0 and 1 for Vim, and 0 and 0 for the partial region. Live input follows the application's mouse mode. Playback works from recorded rows without sending input to a process.

I used Chromium headless with Playwright and software WebGL. In reopened.html I sought to Gemini at 4.4 seconds, Vim at 7.22, the partial region at 12 and back to Gemini at 4.5. Wheel-up and wheel-down showed the expected rows at each location. A 1.6-second autoplay export looped at 2x. The two-segment test exposed a stalled presentation clock during CRT transitions. The player also hid the profile selector because it checked the CRT canvas instead of the control label. After correction, the browser showed both segments, green, VGA, amber and modern profiles, a reverse jog cue, then viewer controls. I selected 2x, moved the jog to -0.75 and observed -10x, and selected classic from 12 profiles.

## Session ownership

The earlier purge removed an exited shell record while sleep PID and PGID 284359 remained in SID 284355, PPID 473, state S. I stopped that test process. The exit stamp had overridden session liveness. Ordinary shell job control creates separate process groups. Backmux now tracks the leader’s exit status separately from session liveness. It checks boot and leader identity before signaling the session and waiting for remaining jobs. The automatic removal watcher also waits for the session.

On the final build, Bash leader 364022 exited 17. A disowned Bash child 364026, PPID 473, and sleep grandchild 364027, PPID 364026, remained in PGID 364026 and SID 364022, both state S. The exit waiter returned 17. Ordinary purge retained the running workload. Bulk purge removed both, leaving unrelated sleep 364036 in SID 364007 alive. I then stopped that control process.

## Regression coverage

The [terminal tests](../tests/test_terminal.sh) exercise live and recorded wheel input. The [browser check](../tests/check_html_scrollback.cjs) exercises an exported recording. The [purge tests](../tests/test_purge.sh) cover disowned jobs after shell exit.

## Checks and limits

* 49 focused Backmux integration tests passed. These included job control, forced termination, saved records, restart policies, automatic removal, recording and linked-machine playback. Layer and size lint, screen tests, CRT frame tests, nine effects tests and viewer tests passed. I inspected the changed keyboard help at 80 and 100 columns.
* libth cargo test passed 108 tests. Two cost benchmarks were ignored. The WebAssembly library built with a dead-code warning. Strict Clippy failed with the same 23 diagnostics on the starting and final revisions. I did not run every Backmux test.
* Gemini was installed temporarily under /tmp/bmxverify. I used a dummy key with a loopback endpoint and local commands. No authenticated model request, Claude conversation or Codex conversation was tested. Vim provided the live mouse-controlled application. The tests did not cover a mouse-enabled authenticated agent.
* Scope detection depends on observable foreground-group or terminal transitions. A same-group exec without a visible transition can leave ownership ambiguous. Redraw-only navigation and independent regions sharing a top margin can also confuse motion detection. The wrap mask holds 64 bits. The terminal callback supplies the final displaced row's wrap indication for a multi-row move. Full logical continuity for arbitrary inferred multi-row redraws remains unverified.
* Verification covered Linux and local linked-machine tests. No independent remote host, macOS session, hardware GPU, or browser other than Chromium was tested. The WebAssembly decoder was built but not run against a seeded file. Session ownership covers jobs remaining in the managed session. A descendant creating a separate session was outside the tested scope. No claim is made about processes in a different PID namespace.
