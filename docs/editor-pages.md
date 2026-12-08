# Editor pages

[Docs index](index.md) | [Glossary](glossary.md) | [Record Manager spec](record-manager-spec.md)

Status: proposed, not built. The owner checks it first; the questions at
the end need an answer before the parts they name are built.

An editor page edits one record in the Record Manager: a process record, a
layout, or a remote machine. Each field is checked as it is typed, and a
page with a field that fails its check cannot be saved.

## What exists

Checked against the code on 2026-12-07:

- `e` on a row of the Running, Ended, or Saved tab opens the edit form
  (`src/console/mux_manager_form.c`): a framed box with Name, Program,
  Arguments, Working folder, Environment source, and Multiple instances.
  Up and Down, Tab and Shift-Tab move; Ctrl-U clears; Enter saves; Esc
  cancels.
- Nothing is checked while typing. Enter runs `backmux manager set` or
  `unset` for each changed field, name last; the first refusal stops the
  save, and its message shows on the form's one status line, in the
  command's words (`working: cannot resolve '~/x' to an existing
  directory`), which name the setting, not the field.
- Names of processes, layouts, and remote machines follow one rule
  (`backmux_valid_alias`, `src/core/validate.c`): letters, digits, `_`,
  and `-`, up to 64 characters, not starting with `-`, and not in the form
  of a Backmux ID.
- `set` checks (`src/runtime/settings.c`): a name is valid and free; the
  program is found (`backmux_find_binary_path`); the working folder is an
  existing directory; the environment source is an existing file; multiple
  instances is on or off. Arguments are split at spaces and tabs, so an
  argument that holds a space cannot be entered.
- Layouts have no editor. The Layouts tab loads (Enter), saves over (`s`),
  sets the autoload zone (`a`, then 1-9 or 0), and adds (`n`). `backmux
  layout` has no rename.
- Remote machines have no editor. `n` in the Remotes tab takes the name
  and the command as one typed line. A machine added here is renamed by
  removing it and adding it again.

## The page

One page for every record type, in place of the grid (not a box over it):

```
 Edit process record: sleek_carbon                              Saved
 ──────────────────────────────────────────────────────────────────────
   Name                sleek_carbon
   Program             claude
   Arguments           --model opus "two words"
 > Working folder      ~/src/projx
                       ! not a folder: /home/rich/src/projx
   Environment source
   Multiple instances  [ ] On
 ──────────────────────────────────────────────────────────────────────
 Up/Down Field  Space Toggle  Ctrl-U Clear  Enter Save  Esc Cancel
```

1. The title names the record type and the record. The top-right corner
   shows its state as the grid does.
2. One field per line: label, value, and, under a field that fails its
   check, one line that says why, starting with `!`.
3. Keys are the form's keys, the same on every page: Up and Down (or Tab
   and Shift-Tab) move, typing edits the field, Ctrl-U clears it, Space
   toggles a choice, Enter saves, Esc closes without saving.
4. Enter on a page with a failing field does not save: the cursor goes to
   the first failing field.
5. A save runs the commands the command line runs (`set`, `layout`,
   `remote`), so the page and the command line accept the same values.
   A refusal at save shows under the field it is for.
6. Checks while typing read only this machine: names in use, files,
   folders, and programs on `PATH`. Nothing reaches another machine while
   typing.

## Checks by record type

### Process record (Running, Ended, Saved: `e`)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule above; not taken by another process or inbox | `set NAME name=` |
| Program | found on `PATH`, or an executable file | `set NAME program=` |
| Arguments | quotes balanced (see question 1) | `set NAME args --` |
| Working folder | empty (the active pane's folder) or an existing folder | `set` / `unset NAME working` |
| Environment source | empty or an existing file | `set` / `unset NAME source` |
| Multiple instances | a toggle | `set NAME multi=on\|off` |

A process started with `--host` shows its machine as a field that cannot
be changed.

### Layout (Layouts: `e`)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule; not taken by another layout | new: `layout rename OLD NEW` |
| Autoload zone | none or 1-9; a zone that another layout autoloads says which, and that the mark moves | `layout autoload NAME ZONE` |
| Panes | a list: each pane's name, saved or not (see question 3) | new commands |

A layout of another machine (`name@machine`) opens read-only.

### Remote machine (Remotes: `e`, and `n` for a new one)

| Field | Check while typing | Saved with |
| --- | --- | --- |
| Name | the name rule; not taken by another machine | `remote add`; a rename needs question 4 |
| Command | not empty; its first word is found on `PATH` | `remote add NAME -- COMMAND` |
| Color | a choice of eight | `remote color NAME COLOR` |

Saving a new machine, or a changed command, runs `remote check` after the
save and shows its answer under Command, including whether the machine
signs in without a password; the machine is saved either way, so one that
is off can be added. The check is never run while typing. A machine that
links this one, with no entry here, opens with Name and Color only.

## Order

1. The page and the process record checks: it replaces the edit form.
2. The remote machine page; `n` opens it empty.
3. The layout page, after question 3.

## Questions

1. **Arguments with spaces.** Today they are split at spaces. Should the
   page read and show arguments as a shell does, with quotes
   (`"two words"`)? `set NAME args -- a "b c"` already takes them whole
   from the command line.
2. **Environment overrides.** The page cannot change them: `set` has no
   setting for them. Show them read-only, or add a setting?
3. **Layout panes.** Name and autoload only, or also remove a pane from a
   layout, and edit an unsaved pane's launch recipe that the layout holds?
4. **Renaming a remote machine added here.** It needs part F of
   [Managing SSH machines](ssh-manager.md), which is not chosen. Leave the
   name fixed on the page, or build that rename with it?
