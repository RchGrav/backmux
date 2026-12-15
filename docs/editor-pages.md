# Editor pages

[Docs index](index.md) | [Glossary](glossary.md) | [Record Manager spec](record-manager-spec.md)

Status: built on 2026-12-08. The page is in
`src/console/mux_manager_form.c` and `src/console/mux_page.h`; the record
types are in `mux_form_process.c`, `mux_form_layout.c`, and
`mux_form_remote.c`. Tests: `tests/test_editor_pages.sh` and the Remotes
tab test in `tests/test_link_manager.sh`.

An editor page edits one record in the Record Manager: a process record, a
layout, or a remote machine. Each field is checked as it is typed, and a
page with a field that fails its check cannot be saved.

## The page

One page for every record type, in place of the grid (not a box over it):

```
 ╭─ Edit process record: worker ─────────────────────────── Running ─╮
 │                                                                   │
 │ Name                worker                                        │
 │ Shell               Off                                           │
 │ Program             /usr/bin/sh                                   │
 │ Arguments           --port 8080 "two words"                       │
 │ Working folder      ~/nowhere                           [ Browse… ] │
 │                     ! not a folder: /home/user/nowhere            │
 │ Environment source  None                                          │
 │ Multiple instances  Off                                           │
 │ Environment         None                                          │
 │ Not saved: correct the fields marked !.                           │
 │ Up/Down Field  Space Change  Ctrl-O Browse  Ctrl-U Clear  Enter   │
 ╰───────────────────────────────────────────────────────────────────╯
```

1. The title names the record type and the record. The top-right corner
   shows its state as the grid does.
2. One field per line: label and value. Under a field that fails its
   check, one line says why, starting with `!`. A field that no setting
   changes is drawn dim, and the cursor skips it.
3. Keys on every page: Up and Down (or Tab and Shift-Tab) move, typing edits
   the field, Ctrl-U clears it, Space changes a choice, Enter saves, and Esc
   closes without saving. On the process record page's Working folder field,
   Ctrl-O or clicking `[ Browse… ]` opens the Folder Browser (`Select Folder`).
4. Enter on a page with a failing field does not save: the cursor goes to
   the first failing field.
5. The layout page calls the same editor as the CLI. Errors appear under the affected field.
   If a rename succeeds and the startup update fails, press Enter to retry the startup change.
   The new name remains in effect even if you close the page.
   If the new name no longer matches the active filter, the filter follows the new name.
6. Checks while typing read only this machine: names in use, files,
   folders, and programs on `PATH`. Nothing reaches another machine while
   typing.

## Fields by record type

### Process record (Running, Ended, Saved: `e`)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule; not taken by another process or a live inbox | `manager set ID name=`, last |
| Shell | a choice: Off, then each shell `/etc/shells` lists, then `pwsh` on `PATH` | `set` / `unset ID shell` |
| Program | found on `PATH`, or an executable file | `manager set ID program=` |
| Arguments | quotes closed; at most 60 words | `manager set ID args -- WORD...` |
| Working folder | empty (the active pane's folder) or an existing folder; `~/` is the home folder | `set` / `unset ID working` |
| Environment source | empty or an existing file | `set` / `unset ID source` |
| Multiple instances | a choice: Off or On | `manager set ID multi=on\|off` |
| Environment | shown: the overrides' names, not their values | no setting |
| Machine | shown, for a process started with `--host` | no setting |

The name rule (`backmux_valid_alias`, `src/core/validate.c`) is the same
for processes, layouts, and remote machines: letters, digits, `_`, and
`-`, up to 64 characters, not starting with `-`, and not in the form of a
Backmux ID. The pane menu's Edit opens this page on the pane's record. A
process on a remote machine shows Shell as a field that cannot change.

### Layout (Layouts: `e`)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule; not taken by another layout | `layout rename OLD NEW` |
| Startup default | Off or Zone 1–9. The page names any default the new choice would replace. | `layout default NAME ZONE` or `layout default NAME off` |
| Panes | shown: each pane's place and name | no setting |

Press `a` on a local layout to propose the current zone or clear an existing default.
Press Space to change the choice and Enter to save it.
Linked layouts are read-only. Renaming a local layout preserves its default zone.

### Remote machine (Remotes: `e`, and `n` for a new one)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule; not taken by another machine | `remote add`; `remote rename`, last |
| Command | not empty; quotes closed; its first word found on `PATH` | `remote add NAME -- COMMAND...` |
| Color | a choice of eight | `remote color NAME COLOR` |

The page uses the local registry directly for the command and color.
Saving a new machine, or a changed command, runs `remote check` apart from
the terminal after the save. The page closes; the Remotes tab's details
line shows the check's answer. The machine is saved either way, so a
machine that is off can be added. A machine that links this one, with no
entry here, shows its Command as the words `Links this machine`, which no
field changes; its page changes Name and Color.

## Decisions

The 2026-12-08 design covers process records, remote machines and layouts.
It specifies a read-only list of environment variable names.

The following details were added during implementation.

1. **Arguments with spaces.** The page shows and reads arguments as a
   shell does, with quotes (`backmux_format_argv_human` and
   `backmux_split_words`), without expansion.
2. **Layout panes.** The page renames the layout and sets its autoload
   zone; the panes are listed and not changed.
3. **Renaming a remote machine.** The page renames it with `backmux remote
   rename`, built on 2026-12-07.
4. **The check after a save.** It shows on the Remotes tab, not under
   Command: the page closes on save.
5. The Remotes tab keeps `r` (rename on the details line) and `o` (next
   color) beside the page.
