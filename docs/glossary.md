# Backmux terminology

Use these terms consistently in first-party product language. The definitions
describe the implementation; identifiers and required command syntax retain
their exact spelling. Source references identify where to verify each concept.

## Processes and records

| Term | Meaning and usage | Implementation evidence |
| --- | --- | --- |
| **Backmux** | Product name in prose. Use `backmux` for the executable. | `src/cli/main.c`, `Makefile` |
| **program** | Executable and arguments selected for a launch. | `src/term/spawn.c`, `src/runtime/start.c` |
| **managed process** / **process** | Durable identity tracked by Backmux. It can exist before execution starts and after execution ends. Use **process** for an executing program and **process record** for its stored data. | `src/runtime/start.c`, `src/runtime/signal.c`, `include/backmux/types.h` |
| **process group** | Operating-system group identified by a PGID; the target of group signaling. | `src/runtime/signal.c`, `src/term/spawn.c` |
| **session** | Operating-system session identified by a session ID (SID). | `src/platform/process.c`, `src/runtime/state.c` |
| **PID** | Numeric operating-system process identifier. | `include/backmux/types.h`, `src/runtime/state.c` |
| **Backmux ID** / **ID** | Durable identifier of a managed process: 12 hex digits, starting with a letter. Recall and restart preserve it. Use **BACKMUX ID** in tables. | `src/store/lifecycle.c`, `src/runtime/call.c` |
| **name** | Human-readable identifier of a managed process. Renaming preserves the Backmux ID and retention state. | `src/runtime/start.c`, `src/runtime/call.c` |
| **target** / `<target>` | Command argument identifying a managed process: its name, its ID or a unique ID prefix, its pane's label on screen (2C, or 2 for a pane alone in its window), or its polite form ("Sleek Carbon" for sleek_carbon), or an inbox where supported. Written `<target>` in usage lines (it replaced `<name\|id>` when labels became targets). Use `backmux help targets` for exact syntax. | `src/runtime/resolve.c`, `src/store/resolve.c`, `src/runtime/inbox.c` |
| **process record** | Stored metadata for a managed process, including identity, launch recipe, and lifecycle information. Records can outlive the process. | `include/backmux/types.h`, `src/store/record.c`, `src/store/record_read.c` |
| **launch recipe** | Program and arguments, directory, environment overrides, and other retained launch settings. The internal field is `recipe`. | `struct backmux_recipe` in `include/backmux/types.h`, `src/runtime/call.c` |
| **saved process** | Managed process explicitly retained for reuse. Housekeeping (`purge`, and the cleanup in `purge all`) never removes a saved process record. Saving does not stop `purge all` from ending the running process. A layout references a saved process by its ID. | `src/runtime/call.c`, `src/runtime/manager.c` |
| **kept** | A log or recording that purge keeps. A new process's log and recordings start not kept; older ones with no `<id>.history` file stay kept. | `src/store/history.c`, `src/runtime/history_gc.c` |
| **working directory** | Current directory of the named process. Distinguish the launch directory, the hosting shell's directory, and the workload's directory. | `src/runtime/settings.c`, `src/runtime/call.c` |
| **environment override** | Assignment supplied through `-e KEY=VALUE` or `--env-file` and stored for subsequent launches. `info` reports override names; `inspect` includes stored values. | `src/cli/main.c`, `src/runtime/settings.c`, `src/runtime/observe.c` |
| **execution** | One run of a managed process. Its start and end times describe that run. | `src/runtime/start.c`, `src/store/lifecycle.c` |
| **managed root process** | Program directly tracked by Backmux, such as a hosting shell or a direct application. | `include/backmux/types.h` |
| **execution type** | I/O and execution arrangement. Tables display **Terminal**, **Pipe**, or **Service**. | `src/store/record.c` |
| **terminal state** | Last observed managed program, hosting shell, directory, and foreground workload. | `src/store/term_state.c` |
| **restoration configuration** | Retained terminal state and launch settings used to reconstruct a terminal. | `src/runtime/restore.c`, `src/store/layout_members.c` |
| **hosting shell** | Shell that remains available to run a user's commands. Use **SHELL** in tables. | `src/store/term_state.c` |
| **foreground workload** | Program or process group running in the terminal foreground within a hosting shell. | `src/store/term_state.c` |
| **child process** | An immediate child of a process. The shell execution check includes background children. | `src/platform/procinfo.c`, `src/console/shell_exec.c` |
| **environment source** | Shell initialization file sourced during reconstruction. Set its path with `set TARGET source=FILE`. | `src/runtime/settings.c`, `src/runtime/restore.c` |
| **environment file** | File of environment assignments supplied through `--env-file`. | `src/cli/launch_values.c` |

`call` is the launch command. Use its exact spelling in commands and when
discussing an existing identifier; use **process** or **process record** for the
object in explanatory prose. Preserve internal identifiers such as
`backmux_cmd_redial`; describe the public `recall` operation separately from the
bare-target reconnect-or-restart behavior.

## Operations and states

| Term | Meaning and usage | Implementation evidence |
| --- | --- | --- |
| **launch** | Start a program under Backmux and establish its tracking and I/O resources. | `src/runtime/start.c` |
| **recall** | Start a new execution using the retained configuration and existing Backmux ID. A confirmed running process cannot be recalled. | `src/runtime/settings.c`, `src/runtime/call.c` |
| **Shell (launch record)** | Record setting, set with `backmux set NAME shell=on\|SHELL` and turned off with `backmux unset NAME shell`. On: a launch starts that shell (`on`: the login shell) and types the program and its arguments into it, so the pane stays at the shell's prompt when the program ends. Off: the program runs directly, and the pane closes when it ends. Saving a shell that runs a program (bash running claude) turns it on with that shell and makes the program the record's. Not `backmux shell`, which starts a workspace. | `src/runtime/settings.c`, `src/runtime/restore.c`, `take_workload` in `src/runtime/call.c`, `src/platform/shells.c` |
| **multi** | Record setting, set with `backmux set NAME multi=on`. On: each Record Manager launch starts a new process from the launch recipe, with a new Backmux ID and the record's name with the next free number (`NAME-2`, `NAME-3`); the new process starts unsaved. A layout load does the same for a saved process that another zone shows. Off, the default: a launch starts the process again under its own Backmux ID. Recall and `backmux manager relaunch` ignore it. | `backmux_launch_copy` in `src/runtime/launch_copy.c`, `src/runtime/settings.c` |
| **attach** | Connect the current terminal to a process console. A newer attach replaces the previous client. | `src/console/attach.c`, `src/console/broker.c` |
| **detach** | Disconnect the terminal while leaving the process running. In pane controls it removes the active pane. The `detach` launch command starts a detached terminal process. Detach is the act; what the process becomes is a **background process**. |
| **background process** | A process with no terminal attached to it: one detached, or started with `detach` or `server`. A server differs by never having a terminal at all, so describe `server` as "a program with no terminal", not as a background process. | `src/console/mux.c`, `src/console/attach.c`, `src/cli/main.c` |
| **follow** | Read new output as it is appended to a log. | `src/runtime/observe.c`, `src/console/client.c` |
| **end** | Hang up (SIGHUP) a process that has a terminal, or send SIGTERM to one that has none; wait up to five seconds, then send SIGKILL if the validated process group remains running. `stop` is `docker stop`: SIGTERM for every kind of process. | `src/runtime/signal.c`, `src/cli/specs.c` |
| **kill** | Send a signal to the target process group. The default signal is SIGKILL. | `src/runtime/signal.c` |
| **save** | Mark the process record as saved. | `src/runtime/call.c` |
| **delete** | Remove an ended managed process and its artifacts. A running target is refused at the initial check. | `src/runtime/settings.c`, `src/runtime/list.c` |
| **purge** | Remove the records of ended processes that are not saved, and logs and recordings that are not kept. `purge all` first ends every running process without Keep Running. | `src/runtime/list.c`, `src/runtime/purge_all.c` |
| **Keep Running** | Whether `purge all` leaves a running process running. On by default for a process without a console (a service), off for any other. It belongs to the run: a relaunch starts with the default. Saving does not change it. Do not call it purge protection. | `backmux_process_keep_running` in `src/store/history.c` |
| **created** | Launch settings have been retained. Execution has yet to start. | `src/runtime/create.c` |
| **running** | Liveness checks find a matching process/group, or the supported cross-namespace supervision evidence. | `src/runtime/state.c` |
| **exited** | Liveness or recorded completion evidence shows execution ended. An exit code is available only when recorded. | `src/runtime/state.c`, `src/store/lifecycle.c` |
| **lost** | The recorded execution cannot be matched to a process and its exit is unavailable. The internal state identifier is `STATE_STALE`. For a process on a remote machine, this machine lost track of it: the record's state is `lost`, and the process may still run there until `backmux start` reconnects to it. | `src/runtime/state.c`, `apply_exit` in `src/store/lifecycle.c` |
| **failed** | Record identifies a launch failure. Do not use this state to mean every nonzero program exit. | `src/runtime/state.c` |
| **unknown** | Available evidence is insufficient to determine the process state. | `src/runtime/state.c` |

Keep literal state values and machine-readable fields unchanged. Distinguish
**console closed** from **process exited**: a program can close its terminal
output and continue running.

The initial `recall` and `delete` checks reject the **running** state, not every
uncertain state. An **unknown** target can reach the underlying relaunch or
purge operation, where further identity and liveness checks apply. `delete`'s
removal can stop a target found running on that later check.

## Terminals, panes, and controls

| Term | Meaning and usage | Implementation evidence |
| --- | --- | --- |
| **terminal process** | Managed process connected to a pseudoterminal (PTY). It can appear in a pane. | `src/runtime/start.c`, `src/console/mux.c` |
| **PTY** / **pseudoterminal** | Operating-system terminal device pair used for terminal input, output, size, and modes. Explain the abbreviation in introductory material. | `src/term/spawn.c`, `src/term/tty.c` |
| **pipe-input process** | Process launched with `-i` without `-t`; on the non-restart path, a broker relays input/output through pipes. It is not a terminal process. | `src/runtime/start.c`, `src/console/broker.c` |
| **console** | Connection providing a managed process's input and output through its broker. The endpoint may be a Unix-domain socket or FIFO. In new text people read, do not use the word for a kind of process: say "running process without a terminal" (servers, pipe input), and say "input" for the connection, so one word has one meaning. | `src/console/broker.c`, `src/console/socket.c`, `src/console/fifo.c` |
| **broker** | Process that owns the program's terminal or pipes, maintains its screen model and log, and serves attach/control clients. | `src/console/broker.c` |
| **pane** | Display region for a terminal attachment. | `src/console/mux.c` |
| **active pane** | Selected pane receiving forwarded program input. The chat window or a floating window may temporarily own keyboard focus. | `focused`, `key_in`, and `set_focus` in `src/console/mux.c` |
| **window** | Four quads (2 by 2), numbered 1–9 in its zone in reading order and shown with Ctrl-Space 1–9. The panes of a window cover all of it; each window has its own H or V. Use **window**, not **tab**, for this object. | `MUX_MAX_WINDOWS` in `src/console/mux_map.h`, `mux_place_owner` in `src/console/mux_shape.c` |
| **zone** | Nine windows (3 by 3), numbered 1–9 on the map and chosen with Ctrl-Space 0. The screen shows one zone at a time, and no pane reaches into another zone. Two workspaces never show the same zone. Alt-arrows and Ctrl-Alt-arrows cross a zone's edge into the next zone. | `MUX_ZONES` in `src/console/mux_map.h`, `mux_go_zone` in `src/console/mux_layout.c` |
| **quad** | One quarter of a window: A top left, B top right, C bottom left, D bottom right. A pane's home is a quad. Its **row neighbour** is the other quad in its row and its **column neighbour** the other quad in its column. | `mux_quad_label` in `src/console/mux_shape.c` |
| **label** | How the screen and commands name a pane: `w` and its window's number when it is alone in its window (`w2`), else window and quad (`w2C`), in the zone on screen; `z` and a zone's number after it name another zone (`w2Cz3`). Layout files and `chat/mux.<pid>` store a quad as zone, window and quad (`32C`) instead. | `mux_position_label`, `mux_place_address` in `src/console/mux_shape.c`, `backmux_place_to_id` in `src/runtime/mux_cmd.c` |
| **map** | All nine zones: 18 by 18 quads, on which every pane has its home. The workspaces on a machine share one map. | `MUX_MAP` in `src/console/mux_map.h`, `src/console/mux_shape.c` |
| **workspace** | A terminal that shows panes: `backmux shell`, or an attach after a Ctrl-Space key, until it is a plain attach again. A workspace that starts while another runs moves its panes to an empty zone and shows that zone. | `src/console/mux.c`, `src/console/mux_share.c` |
| **primary** | The workspace that has run longest on the machine. It holds the bus, and its map is the machine's map. `backmux swap`, `backmux layout save` and `backmux layout load` run outside every workspace act on the primary when several workspaces run. | `src/console/bus.c`, `src/runtime/mux_cmd.c`, `src/runtime/layout_cmd.c` |
| **ACP** | Agent Client Protocol: how an editor talks with the agent it starts. `backmux acp --host NAME -- COMMAND` is such an agent: it runs the harness COMMAND on remote machine NAME and passes the session's messages, with the editor's files and terminals left out. | `src/runtime/remote_acp.c` |
| **MCP** | Model Context Protocol: how an agent harness calls the tools of a server it starts. `backmux mcp` serves the CLI's commands that need no terminal as tools, under the same names. | `src/cli/mcp.c` |
| **bus** | The primary's Unix-domain socket, `bus/sock` in the store, and its lock file, `bus/lock`, which holds the primary's process ID. The other workspaces connect to the socket and keep the shared map through it. When the primary exits, the workspace that has run longest takes the lock. A workspace's hello names the bus version (`BUS_VERSION`); the primary ignores a workspace of another version, which then keeps a map of its own. A store that uses FIFO consoles has no bus. | `src/console/bus.c`, `src/console/mux_share.c` |
| **home** | The one quad a pane lives at. A free quad of the window goes to its row neighbour or column neighbour, by the window's H or V when both are homes, else to the diagonal pane. | `mux_place_owner` in `src/console/mux_shape.c` |
| **V / H** | A window's setting for a free quad between two panes: V gives it to the column neighbour (full-height columns), H to the row neighbour (full-width rows). Shown as `[\|]` or `[-]` on the name bar of the window's first pane on screen and on the window's top border in the windows panel, only when a click on it would change the screen; a click switches it. V is the default. | `wide` in `src/console/mux.h`, `marks_window` in `src/console/mux_draw.c`, `mux_window_hv_matters` in `src/console/mux_layout.c` |
| **auto layout** | Where a new terminal goes in the zone on screen: quad A of the first empty window, else quad D of the first window whose one pane is at A, else the first free quad. An attach or launch in the workspace takes the active pane's place instead. | `mux_new_place` in `src/console/mux_shape.c`, `mux_take_place` in `src/console/mux_take.c` |
| **split** | A new terminal at the active pane's row neighbour (Ctrl-Space \|), column neighbour (Ctrl-Space -) or diagonal quad (Ctrl-Space /). | `mux_split` in `src/console/mux_nav.c` |
| **temporary zoom** | Zoom given to a new terminal that joins a window with other panes. It ends when another pane is selected or the view moves; the bar's Zoom button is yellow, and green for Ctrl-Space z's zoom. | `zoom_temp` in `src/console/mux.h`, `mux_zoom_end_temporary` in `src/console/mux_layout.c` |
| **windows panel**, **zone panel** | Floating windows opened and closed from the two braille maps on the bar; both can be open at once, beside chat. The windows panel shows the zone's windows and quads as the screen arranges them; a click shows a window, a drag moves panes and windows (with a view on, only to another zone), and a right click on a pane opens its menu (Zoom, Info, Edit, Save, Detach, Kill). The zone panel (also Ctrl-Space 0) shows every zone's quads, a pane's home light gray and the active pane's green; a click shows a window, a double click also opens the windows panel there, and 1–9 goes to a zone. | `src/console/mux_panels.c`, `src/console/mux_map_panel.c`, `src/console/mux_pane_menu.c`, `src/console/mux_zone_panel.c` |
| **magnifier** | The zone panel's view of one window's four quads, out only while it carries a pane or window dragged from the windows panel. It follows the pointer while the button is held and stays when the button is released over it. A left click on a free quad moves the terminal there; a right click moves it and the screen follows. After one move, or when the pointer leaves it, it closes. | `mag` in `src/console/mux_panel.h`, `src/console/mux_zone_panel.c` |
| **floating window** | A box drawn over the panes with a title bar: a drag on the title bar moves it, and a click on its × closes it. The chat window and the map panels are floating windows; the one pressed last is drawn on top and has the keyboard. Use **window** alone only for the map's windows. | `src/console/floatwin.c`, `src/console/chat.c`, `src/console/mux_panels.c` |
| **base layout** | Where panes really are; only attach, swap, move and a pane leaving change it. | `base` in `src/console/mux.h`, `src/console/mux_shape.c` |
| **view** | How the workspace displays the base layout. Each view arranges a zone's panes within that zone. Sort orders panes by name. Spread assigns each pane a window. Quadrants assigns each pane one quarter of a window. View changes preserve the base layout. | `mux_view_compute` in `src/console/mux_shape.c`, `src/console/mux_layout.c` |
| **grid** | The windows of a zone as a 3×3 grid (reading order); the screen moves over the zone in half-window steps. | `src/console/mux_layout.c` |
| **view size** | How many quads the screen shows: N by N, from 2 by 2 (one window's worth) to 6 by 6 (the whole zone), set with the windows panel's slider or its + and - keys. A terminal too small for the size chosen shows the largest that fits. Not to be confused with a **view** (Sort, Spread, Quadrants). | `vn` in `src/console/mux.h`, `src/console/mux_view.c` |
| **weight** | A column's or row's share of the screen: each of a zone's 6 columns and 6 rows of quads has one, and those in view share the screen by them. A drag on a divider moves weight between its two sides; Ctrl-Space = shows even sizes for the moment. A layout saves the zone's weights. | `colw`, `roww` in `src/console/mux.h`, `src/console/mux_adjust.c` |
| **name bar** | Line above a pane (Info): its window's `[\|]` or `[-]` (on the window's first pane on screen), its label and state, its name in a box (click to rename), what it runs with its CPU and memory, and at its right end an × that ends the process (as Ctrl-Space k does). The active pane's name bar also shows a notice for some seconds; one too long for the space left of the box moves the box right, and in a narrow pane the box, the right end and then the label make way for it. | `draw_name_bar` in `src/console/mux_draw.c`; `mux_end_ask` in `src/console/mux_end.c` |
| **bar** | Row along the bottom of the compositor's screen: process counters, the person's chat name, Info, windows, toggles, the machine's load. Ctrl-Space f hides it. | `draw_bar` in `src/console/mux.c` |
| **Record Manager** | Full-screen list of every process record, log, and recording, and in the workspace every named layout (Ctrl-Space r; Records or a counter on the bar; `backmux manager`, which lists no layouts), on the tabs Running, Ended, Saved, Layouts, and Remotes. A saved process shows on Saved and also on Running or Ended. It loads a layout, saves the screen as one, attaches a running terminal as a pane, opens a running process without a terminal in a viewer pane, launches an ended process, plays recorded runs, and exports. Its grid shows what each process runs now (the Command column) and sets, for one row or every tagged row, whether the process is saved, whether purge keeps its log and recording, and Keep Running. Do not call it the launcher: that word names the code that starts a process ([Launcher](launcher.md)). | `src/console/mux_manager.c`, `src/console/mux_manager_tabs.c`, `src/console/mux_manager_grid.c`, `src/console/mux_manager_keys.c`, `src/console/mux_manager_draw.c`, `src/console/mux_manager_layouts.c`, `src/console/mux_manager_remotes.c`, `mux_launch_pick` in `src/console/mux_procs.c` |
| **editor page** | The Record Manager's page for one record, shown in place of the grid: the process record page (`e` on Running, Ended, or Saved), the layout page (`e` on Layouts), and the remote machine page (`e` or `n` on Remotes). Each field is checked as it is typed; a field that fails shows why under it, and the page saves nothing until it is corrected. A save runs the command that the command line runs for that setting. | `src/console/mux_manager_form.c`, `src/console/mux_form_process.c`, `src/console/mux_form_layout.c`, `src/console/mux_form_remote.c` |
| **tab** (Record Manager) | One of the Record Manager's lists: Running, Ended, Saved, Layouts, and Remotes, shown along its top. Tab and Shift-Tab open the next and the previous one. A map window is never a tab. | `src/console/mux_manager_tabs.c` |
| **agent harness** | A program chat talks to: a known harness (claude, codex, ...) or one named with `--agent`. | `src/console/agents.c` |
| **Assist** | Chat's checkbox: the next message asks the agent to inspect the app on screen with `peek` and answer with `msg`. | `with_assist` in `src/console/chat.c` |
| **zoom** | The active pane filling the screen (Ctrl-Space z; Zoom on the bar). Zoom stays on until one of those turns it off; selecting another pane zooms that pane. Use zoom, the bar's word and tmux's, not "full-screen view". Keep **full-screen** for programs, as in “full-screen program.” | `mux_relayout` in `src/console/mux_layout.c`, `mux_command` in `src/console/mux_keys.c` |
| **lock** / **pane lock** | Setting that enables key passthrough for Alt-arrows, Ctrl-Alt-arrows, and Shift-PgUp. The pane's program receives those keys. Prefix commands remain available. | `mux_pane_locked` in `src/console/mux_pane.c`, `key_in` in `src/console/mux_input.c` |
| **prefix** | First key of a control sequence, normally Ctrl-Space. A command key follows it. Repeating the prefix forwards one prefix byte to the program. | `src/term/pump.c`, `src/console/attach.c`, `src/console/mux.c` |
| **select and move with the prefix** | After Ctrl-Space and an arrow, the arrows select the adjacent pane; after Ctrl-Space m, they move the active pane. Either lasts until Enter, Esc, or another key. These are not named modes in text people read: name the operation ("select adjacent pane", "move pane"). The name bar's words NAVIGATE and MOVE are labels for that state. | `mux_mode_key` in `src/console/mux_keys.c` |
| **picker** | List for selecting a pane or a message recipient. | `draw_jump` in `src/console/mux.c`; `draw_picker` in `src/console/chat.c` |
| **layout** | One zone saved under a name: each pane's place, name and process ID, each window's H or V, and the view's position. Saving a layout saves every pane's launch record, so the layout holds its ID; a process unsaved since goes back into the layout with its whole record (a `record` line), which `backmux save` takes out again; `backmux rm` and `backmux delete` take the process's pane and record line out of every layout; a load starts such a process again under its ID, from that line when purge removed the record. A load fills the zone in view, takes each running process from where it is shown, and never starts a second copy of a process, except from a record with `multi=on` that another zone shows. A linked machine's layouts are listed as `name@machine`; a load of one attaches that machine's running terminals and starts nothing. Saved here, a pane of a linked machine's process is this machine's own pane of that name, with a `from` line that names the process there. `backmux layout rename` gives a layout another name, and its autoload mark moves with it. | `src/console/mux_layouts.c`, `src/console/mux_layout_member.c`, `src/console/mux_manager_layouts.c`, `src/runtime/layout_cmd.c`, `src/runtime/linked_layouts.c`, `src/store/layout_records.c` |
| **autoload** | A layout's mark to load into one zone (1–9) when `backmux shell` starts as the machine's first workspace. A zone has one autoload layout, and a layout autoloads into one zone. The config stores it as `autoload-<zone> <name>`. | `backmux_autoload_get`, `backmux_autoload_set` in `src/store/settings.c`; `mux_layout_autoload` in `src/console/mux_layouts.c` |
| **scrollback** | Recorded logical lines displayed at the pane width. | `src/console/mux_scroll.c` |
| **system clipboard** | Clipboard shared with other apps. Backmux updates it through OSC 52 and local clipboard tools (`pbcopy`, `wl-copy`, `xclip`, `xsel`). | `src/console/mux_copy.c` |
| **playback** | Display a terminal recording at a selected time and speed. The **playback bar** is its one row of controls: transport buttons, direction and speed, timecode, and progress bar. | `src/console/mux_play.c`, `src/console/recording_player.c`, `src/console/play_bar.c` |
| **keyframe** | A complete screen state stored in a recording's screens file (`.th5`), one every 15 seconds. Playback rebuilds the screen at a moment from the keyframe before it by replaying the terminal moves that follow. A keyframe is full, or it is the difference from the most recent full keyframe. | `crates/libth/src/rec/frame.rs`, `crates/libth/src/rec/recorder.rs` |
| **terminal moves** | What a recording stores between keyframes: each write, cursor move, and scroll of the screen, in the order the program made them. A clear of the whole screen and the drawing after it are stored as the cells that differ, marked as one change that playback shows at once. A beat is 62.5 ms of moves. | `src/console/record_moves.c`, `crates/libth/src/rec/moves.rs` |
| **idle marker** | An hourly recording boundary during idle output. It carries a keyframe for a spatial span and an updated end time for a logical span. | `src/console/record.c` |
| **beat** | A 62.5 millisecond interval of a recording, counted from the start of the run, for its lines and its screens. While playback plays, it shows a beat's changes one after another across the beat; paused, the whole beat. An idle beat holds the existing state. | `crates/libth/src/beats.rs`, `crates/libth/src/played.rs` |
| **alternate screen** | Terminal screen buffer used by many full-screen programs and by the compositor when it shows panes. It is distinct from the main terminal screen. | `src/console/attach.c`, `src/screen/screen.c` |
| **combining character** | A zero-width character that a cell holds after its base character: a combining mark such as an accent, a variation selector, or a joiner. A cell holds up to 30. In code, a cell's combining characters are its `marks`. | `src/screen/marks.c`, `third_party/libvterm/src/marks.c`, `third_party/libvterm/src/unicode.c` |
| **screen snapshot** | Captured screen state. Text, JSON, and image representations are available through `peek`; it is not the same as the output log. | `src/runtime/screen_cmds.c`, `src/screen/render.c` |
| **idle output** | No new program output for the requested interval, subject to the wait command's sequence conditions. It does not mean the program is ready for input or has completed a task. | `check_wait` in `src/console/broker.c` |

Use **select** for making a pane the active one, never "go to it": that is not a technical term and does not say what happens ("focus" is a programmer's word). In the Record Manager, Enter on a running terminal is **attach**; on a terminal that is already a pane here it is **select its pane**. Use
**move** for relocating a pane, and **swap** for exchanging two panes. Use **show** for bringing a window into view (Ctrl-Space 1–9).

## Messaging and storage

| Term | Meaning and usage | Implementation evidence |
| --- | --- | --- |
| **chat window** | Floating message interface drawn over the program display. **Overlay** describes how it is rendered. | `src/console/chat.c`, `src/console/mux.c` |
| **recipient** | Managed process or named inbox addressed by a message. | `src/runtime/inbox.c`, `src/console/chat.c` |
| **chat name** | Per-user sender identity for the floating chat window and its inbox. `backmux config set chat-name NAME`, or a right-click on it on the bar, renames it at once; a workspace keeps receiving messages sent to the old name until it ends. Linked machines share one: the machine that links takes the other's, and a rename on one is followed on the other. | `backmux_person_chat_name` and `backmux_person_chat_rename` in `src/runtime/inbox.c`, `src/runtime/config_cmd.c`, `follow_rename` in `src/console/mux_chat.c`, `src/runtime/linked_person.c` |
| **inbox** | File-backed destination for messages to a sender outside a managed process. | `src/store/inbox.c`, `src/runtime/inbox.c` |
| **conversation** | Chat-window history associated with a process ID or inbox name. | `struct chat_thread` in `src/console/chat.c` |
| **sender header** | `[msg from NAME; reply: backmux msg NAME "..."]`, put before every message typed into a process. From another machine, NAME is `name@machine`, with that machine's name here. It is an address, not proof of who sent it. | `deliver_msg` in `src/console/broker.c` |
| **delivered** | Message transport accepted the message for program input or its destination inbox. It does not establish that an agent read, understood, or acted on it. | `src/console/broker.c`, `src/console/chat.c`, `src/runtime/inbox.c` |
| **output log** | Captured program output. A broker writes compressed output. Brokerless launches write plain output. Terminal output uses one stream. Docker-style nonterminal launches record standard output and standard error separately. | `src/console/broker.c`, `src/runtime/start.c`, `src/term/output.c` |
| **log viewer** | Interactive output browser opened by `logs --view`. Type to search. Press Space to exclude lines similar to the selected line. | `src/runtime/logs.c`, `src/viewer/archive_tty.c` |
| **user store** | Per-user records and artifacts. | `src/store/layout.c`, `src/access/invocation.c` |
| **system store** | Root-managed records and artifacts, with a separate public index for limited visibility. | `src/store/layout.c`, `src/store/public_index.c` |
| **public index** | Limited metadata for system-managed processes, without private command arguments or logs. | `src/store/public_index.c`, `src/runtime/list.c` |

## Remote machines

| Term | Meaning and usage | Implementation evidence |
| --- | --- | --- |
| **remote machine** | A name and the command that reaches another computer, such as `ssh user@host`, saved with `backmux remote add` or `backmux connect`. `--host NAME` starts a terminal process there. Its process record, output log, and recording stay on this machine. `backmux remote rename` gives it a new name: its command, color, link and the records of its processes move, and the old name still reaches it. | `src/store/remotes.c`, `src/runtime/start_remote.c`, `src/runtime/remote_rename.c` |
| **connect** | `backmux connect [USER@]ADDRESS`: sign in to a machine with ssh, save it as a remote machine under the host name it reports, and open its login shell. It adds this machine's public key to the machine's `~/.ssh/authorized_keys` unless the `autokey` setting is off; `-k` adds it even then. | `src/runtime/connect.c` |
| **machine check** | The first launch on a remote machine asks the machine for its system and processor, and whether backmux is installed there. Backmux keeps the answer in `~/.cache/backmux/remotes/NAME` until the machine's command changes; `remote ls` shows it under SYSTEM. | `src/runtime/remote_probe.c` |
| **shim** | Small static program, `backmux-shim`, that Backmux copies to a Linux or macOS machine on x86_64 or aarch64. It runs the process on a terminal there, records it, and keeps its spool log. Each `backmux` binary embeds the shims it can copy. | `src/shim/`, `src/runtime/remote_builds.c`, `scripts/build_remote_builds.sh` |
| **holder** | The shim's background process for one remote process. It owns the terminal, the screen model, the recorder, and the spool log, and it outlives lost connections. | `src/shim/holder.c` |
| **relay** | The program that the broker of a remote process runs here (`backmux remote relay`). It connects to the shim, writes the process's output to its terminal, applies the recording, and acknowledges the spool log. It exits with the exit status that the shim reports. Its place in the spool log stays in `<ID>.place` beside the recording, so a later relay goes on with the same process. | `src/runtime/shim_relay.c`, `src/runtime/shim_apply.c` |
| **spool log** | The ordered records that the holder keeps on the remote machine until the relay acknowledges them: output, the recorder's archive calls, the screens' chunks, and the exit status. | `include/backmux/link.h`, `src/shim/spool.c` |
| **plain ssh session** | A process on a machine of a system with no shim: a terminal here runs the machine's command, and this machine records it. | `start_plain` in `src/runtime/start_remote.c` |
| **NAME@MACHINE** | A process on a remote machine, as a command's target and as the name bar and the Record Manager show it. `MACHINE` is the name from `backmux remote add`. A command with that target runs on that machine (`backmux peek build@pi`). | `src/runtime/remote_forward.c`, `mux_links_label` in `src/console/mux_links.c` |
| **linked machine** / **link** | A remote machine whose processes the Record Manager here lists as `name@machine`, set with `backmux remote link NAME` and ended with `backmux remote unlink NAME`. It needs a backmux there that answers remote protocol 5. The link is a process of its own, `backmux remote _link NAME`, which keeps the machine's list in `<store>/links/NAME.list`. Enter on a running terminal's row attaches the process here once its stream is up, and its pane on that machine closes; `p` plays a recording there, read through `backmux remote serve --files`, and a copy of the bytes that no longer change is stored in `<store>/links/cache/MACHINE/` while that machine lists the process. The link runs both ways: the machine that was linked lists this one's processes under this machine's host name, and attaches them and runs commands on them over the link (`backmux remote _reverse`, `backmux remote _run`); `backmux remote rename` gives that machine another name there, and the old name still reaches it. Not the shim's link (`src/link/`), which is the connection to a shim. | `src/runtime/linked_machines.c`, `src/runtime/linked_streams.c`, `src/runtime/linked_relay.c`, `src/runtime/linked_held.c`, `src/runtime/linked_commands.c`, `src/runtime/linked_files.c`, `src/runtime/linked_rename.c`, `src/console/mux_links.c`, `src/console/mux_link_wait.c`, `src/console/link_lists.c`, `src/console/link_files.c` |
| **held message** | A message to `name@machine` that waits on the sending machine while that linked machine cannot be reached, in `<store>/links/MACHINE.queue/`. The link sends held messages in order when it is up again; one held more than an hour is dropped. Not a held process (`ID.held`), which a machine keeps for the generation that attached it. | `src/runtime/linked_msgs.c` |
| **grace period** | The time after a linked machine's console stream drops, 60 seconds, during which the process stays held for that machine and the pane there connects again. When it ends, the pane closes and the process returns to the place it left on its own machine, if that place is free. | `src/runtime/linked_held.c`, `src/runtime/linked_relay.c` |
| **generation** | The token that one attach of another machine's process chooses. The process's machine admits a resume of the stream only for the generation that holds the process. | `src/runtime/linked_held.c` |

See [remote.md](remote.md) for the design.

## Writing and notation

- Keep literal commands, flags, setting keys, environment variables, and paths
  in code formatting in Markdown. Explain `working` as “working directory” and
  `args` as “arguments”; do not change their accepted syntax.
- Write key names as `Ctrl-Space`, `Alt-arrows`, `Shift-arrows`, `Enter`, `Esc`,
  and `Tab`. Spaces in `Ctrl-Space [` mean sequential keypresses; `Ctrl-`
  identifies a chord. Preserve parser spelling such as `--detach-keys ctrl-space,]`.
- Use concise operation/object labels: “Focus adjacent pane,” “Open attach
  picker,” “Select recipient.” Put conditions and side effects in the related
  help entry when a label cannot carry them clearly.
- Screen coordinates in JSON/snapshots and `send --mouse ACTION,COL,ROW` are
  zero-based. State the coordinate order where it matters; mouse arguments
  use column, then row.
- Follow each surface's heading convention; use sentence case for descriptions.
  Use punctuation for sentences and omit final periods in compact labels.

See [Help maintenance](help.md) for help organization and validation.
