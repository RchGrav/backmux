# The Record Manager: records, launching and cleanup

**Status: built on 2026-12-03; tabs added on 2026-12-07.** The grid is in
`src/console/mux_manager_grid.c`, `mux_manager_keys.c`, and
`mux_manager_draw.c`; the edit form in `mux_manager_form.c`; the tabs in
`mux_manager_tabs.c`. Section 11 lists where the build differs from this
spec.
The owner's decisions of 2026-12-03 are stated as rules. Lines marked
**(filled in)** are details the owner did not state; check those first.

## 1. Purpose

1. The Record Manager is the one place to see every record, launch from a
   record, edit a record, and choose what housekeeping keeps.
2. It opens as it does now: Ctrl-Space r in the workspace, or
   `backmux manager` in a terminal.
3. While it is open it has the whole keyboard. No key it uses is taken from
   the workspace.

## 2. The grid

```
╭ Record Manager ─────────────────────────────────────────────────────────────────────────────────╮
│  Running 3   Ended 2   Saved 3   Layouts 1                                                      │
│     Name           Command           State      Launch Recipe  Logs  Recordings  Keep Running   │
│   ■ tawny_sapper   bash              Pane w1A        [X]        [ ]     [ ]          [ ]        │
│ ▸ ■ codex          codex             Running         [X]        [ ]    ‹[X]›         [ ]        │
│   □ web            node server.js    Running         [ ]        [ ]     [ ]          [X]        │
│                                                                                                 │
│ 2 tagged · next purge frees 116K                                                                │
├─────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter Open  ←→ Column  Space Toggle  Shift-↑↓ Tag  Ctrl-A All  e Edit  Tab Next tab  Esc        │
╰─────────────────────────────────────────────────────────────────────────────────────────────────╯
```

1. There is one row for each process record, one for each log or recording
   that has no process record, and one for each named layout. The rows are
   on five tabs, and a row shows on each tab it belongs to:
   - **Running:** running terminals and running processes without a
     terminal.
   - **Ended:** ended processes, and logs and recordings that have no
     process record.
   - **Saved:** saved processes, running or ended. A saved process also
     shows on Running or Ended.
   - **Layouts:** named layouts. `backmux manager` has no Layouts tab,
     because it lists no layouts.
   - **Remotes:** the remote machines, then the machines that link this
     one (docs/linked-workspaces.md, section 11, rules 5 and 6).
     `backmux manager` has no Remotes tab.

   The tab row at the top shows each tab with the number of its rows that
   the filter shows, and highlights the open tab. Where the tabs do not
   fit with their numbers, the numbers are left out.
2. **Command** is what the row's process runs now, read again about once a
   second:
   - a running terminal: the foreground workload when a hosting shell runs
     one, else the terminal's program (an idle shell shows as itself, for
     example `bash`);
   - a running process without a terminal: its own arguments;
   - an ended process: its launch command, dimmed, which is also shown when
     the running process cannot be read;
   - a log or recording with no process record, or a layout: blank.

   The program's folder is left out and a long command is cut with `…`.
   The selected row's full launch command stays on the line under the grid.
   Command is display only: Left and Right do not stop on it.
   **(filled in)**
3. **State** is one of: `Pane w1A` (shown in this workspace, by its label;
   `Pane w1Az3` for a pane in zone 3), `Running`,
   `Ended`, `Lost`, `No record` (only a log or recording is left), or
   `Layout`.
   Each tab says what it holds when it has no rows, for example "No ended
   processes, and no logs or recordings without a process record."

4. A cell shows `[X]` (kept), `[ ]` (not kept), or `—` (the item does not
   exist).
5. Rows are sorted running first, then by last run, newest first.
   **(filled in)**
6. Typing letters filters the rows by name. Backspace edits the filter. Esc
   clears the filter, and a second Esc closes the Record Manager.
   **(filled in)**
7. Each cell column shows its item's size on the selected row in the status
   line, and the status line shows what the next `purge` would free.
   **(filled in)**

## 3. Selecting and toggling

1. Up and Down move between rows. Left and Right move between the name and
   the cell columns.
2. Tab and Shift-Tab open the next and the previous tab, and wrap around. A
   click on a tab opens it. The selected row stays selected when the new
   tab holds it; otherwise the first row is selected.
3. Ctrl-Space r opens the tab that holds the active pane's row, normally
   Running. With no active pane and no rows on Running, it opens the first
   tab with rows. **(filled in)** A counter on the bar opens the tab of its
   kind: Running for the green and blue counters, Ended for the red one.
   Ctrl-Space S and `n` open Layouts.
4. On the name, Space tags or untags the row. Shift-Up and Shift-Down tag a
   range from the last row tagged. Ctrl-A tags every row the open tab and
   the filter show; a second Ctrl-A untags them. **(filled in: the second
   Ctrl-A)** Enter with rows tagged acts on the tagged rows the open tab
   shows. **(filled in)**
5. On a cell, Space toggles it. When the row is tagged, the toggle applies
   to that cell on every tagged row the open tab shows where the item
   exists. Every one is set
   to the opposite of the current row's cell, so a mixed selection gets one
   result. **(filled in)**
6. A click selects a row. Ctrl-click tags it. Shift-click is not used: most
   terminals keep Shift-click for their own text selection while a program
   reads the mouse. **(unverified in Windows Terminal)**

## 4. What the boxes mean

1. **Launch Recipe** `[X]` means the process is saved. Housekeeping never
   removes a saved process record. Clearing the box unsaves the process.
2. **Logs** and **Recordings** `[X]` mean kept. A clear box means the next
   `purge` removes the item once its process has ended. A toggle never
   deletes anything.
3. **Keep Running** `[X]` means `purge all` does not end the running
   process. It exists only on running rows. See section 5.
   **(filled in: shown as a column)**
4. New items start clear: a new process is unsaved, and its log and
   recordings are not kept.
5. The columns are independent. Saving a process does not keep its logs or
   recordings. **(filled in)**
6. Existing logs and recordings keep their current protection as their box
   state, so nothing kept today becomes removable until the person clears
   it. **(filled in)**

## 5. Purge rules

1. `purge` removes ended process records that are not saved, and the logs
   and recordings of ended processes whose boxes are clear. It never ends a
   process.
2. `purge all` ends every running process without Keep Running, then does
   what `purge` does.
3. Keep Running starts on for a process without a console (`backmux
   server`, `-d`, `-dw`) and off for every other process. It belongs to the
   run: a relaunch starts with the default for its kind. Saving does not
   change it.
4. Why: a service was started to keep running, and a terminal a person works
   in was not. Saving a launch recipe must not make cleanup harder.
5. Today one flag, `backmux_process_protected` (`src/store/history.c`),
   decides both what `purge all` ends and which records `purge` keeps, and
   saving sets it. Rules 1 to 3 separate the two.

## 6. Launching

1. Enter on a row:
   - `Pane w1A`, on the active pane: selects it and closes the
     Record Manager. On another pane: moves that pane to the active pane's
     place (the hint reads "Move here"). What happens to the pane that
     was there is in [map-spec.md](map-spec.md), section 8. With no pane
     on screen, that pane moves into the window on screen instead
     (section 8, item 4).
   - `Running`: attaches the process in the active pane's place, or in the
     window on screen when no pane is on screen.
   - `Ended` or `Lost` with a launch recipe: launches it, as a pane in the
     active pane's place (or the window on screen) when it has a
     terminal.
   - `No record`: plays the latest recorded run.
   - `Layout`: loads the layout.
2. Enter with rows tagged opens or launches every tagged row, as rule 1
   does for one. **(filled in)** Only the first pane takes the active
   pane's place; the rest go where a new terminal goes, so none detaches
   another.
3. **Working folder.** A launch starts in the active pane's current folder,
   read at the moment of launch from the pane process's `/proc/<pid>/cwd`.
   The workflow: `cd` in a shell, open the Record Manager, launch.
   - Not the record's stored observation (`term.cwd` in
     `src/store/term_state.c`), which is refreshed only when a terminal is
     listed, inspected or saved.
   - Not `effective_home` (`src/runtime/manager.c`): that is the `HOME`
     the pane was started with, and it does not follow `cd`.
   - A record starts in a fixed folder only when its Working folder setting
     names one: `backmux set NAME working=DIR`. **(filled in)**
   - Implemented: `mux_active_cwd` in `src/console/mux_procs.c` reads the
     folder, and `backmux manager launch` starts the process there.
     `backmux manager relaunch`, which layout restore uses, keeps the
     directory that recall uses.
   - With no active pane (`backmux manager` in a terminal), the launch uses
     the folder `backmux manager` was run from. **(filled in)**
4. **Multiple instances**, a setting of each record:
   - Off (the default): a launch reuses the record, with the same name and
     Backmux ID. If it is running, Enter attaches it instead.
   - On: a launch builds a new process from the launch recipe, with a new
     Backmux ID and a new name. The new process starts unsaved, and its
     name is generated as other names are. **(filled in: unsaved, generated
     name)**
   - Implemented: `backmux set NAME multi=on|off` sets the record's
     `allow_multi` field, and `backmux_launch_copy`
     (`src/runtime/launch_copy.c`) starts the new process.

## 7. Editing a record

1. `e` opens a form for the selected record. Up and Down move between
   fields, Enter saves, and Esc closes the form without changes.
   **(filled in: the key)**
2. Fields: Name, Program, Arguments, Working folder (Active pane, or a
   path), Environment source, Multiple instances (Off or On).
3. The fields map to the `backmux set` settings `name`, `program`, `args`,
   `working`, `source`, and `multi`. Working folder "Active pane" is
   `backmux unset NAME working`; a path is `backmux set NAME working=DIR`.

## 8. Other keys

1. `p` plays the latest run. `[` and `]` choose another run. **(filled in)**
2. `x` exports, as the current export flow does.
3. `n` saves the current workspace as a named layout, as now, and opens
   the Layouts tab.

## 9. Screen rules

1. The footer is one line and always shows the keys for the cell under the
   cursor. A status line appears only when there is a message; otherwise
   the list uses that row.
2. Labels use the glossary. "Processes and layouts" replaces "Sessions and
   layouts"; "Save" replaces "Save session"; "session" means only an
   operating-system session.
3. As the width narrows, the grid changes in this order: the cell headings
   shorten (`Recipe`, `Log`, `Rec`, `Keep`), the Command column is dropped,
   the State text shortens to one letter, and the Keep Running column is
   dropped. Name is as wide as the longest name while Command keeps 12
   columns; Command takes the rest. **(filled in)**

## 10. Not in this spec

- Ctrl-Space x returning to the same workspace on the next `backmux`.
- `purge all` run inside a pane ending its own shell before it finishes.
- Command-line verbs to match the boxes (today `backmux manager
  protect|unprotect <target> session|log|recording`). **(open)**

## 11. Where the build differs

1. `/` starts the filter, and typed text goes into it until Enter or Esc.
   Letters cannot both filter and act as keys (`e`, `p`, `x`, `n`, `r`,
   `q`).
2. There is no `Lost` state: a process from an earlier boot shows as
   `Ended`.
3. `r` still launches the selected record. On a running record with
   multi=on, `r` starts another process.
4. `,` still plays the latest run, as `p` does.
5. Under the grid are two lines: the selected row's command and working
   directory, then a message or what the cell under the cursor holds. The
   name column's line gives the run count, the tag count, and what the next
   purge frees.
6. In the form, Tab and Shift-Tab move between fields, not tabs; Ctrl-U clears
   a field, and Space switches Multiple instances. Arguments show joined
   by spaces and are split at spaces when saved, as `backmux set NAME
   args=` splits them: an argument that holds a space does not survive an
   edit of that field. An unchanged field is not saved.
7. The window is as tall as the fullest tab needs, so it keeps its size
   when the tab changes.
