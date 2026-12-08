# Managing SSH machines

[Docs index](index.md) | [Glossary](glossary.md) | [Remote machines](remote.md)

Status: part B is built (2026-12-07); the owner chose it. The other parts
are proposed, not built.

This page proposes how Backmux adds, reaches, and keeps track of the
machines it uses over ssh. Each part below can be built alone.

## What exists

Checked against the code on 2026-12-07:

- `backmux remote add NAME -- COMMAND` saves a machine and the command that
  reaches it, and `add` again replaces the command. Up to 16 machines are
  kept in `~/.config/backmux/config` (`BACKMUX_REMOTE_MAX`).
- `remote ls`, `rm`, `check`, `link`, `unlink`, `color`, and `rename` act on
  them. `rename` renames only a machine that links this one. A machine added
  here is renamed by removing it and adding it again, which ends its link
  and removes the copies of its recordings here.
- The Record Manager's Remotes tab does the same with `n`, `l`, `c`, `o`,
  `d`, `r`, and Enter. `n` asks for the name and the command as typed text.
- Backmux does not read `~/.ssh/config`, set up keys, or pass ssh options of
  its own. Each launch, link, attach, and file read starts its own ssh
  connection.
- The system check (`remote_identify`, which `remote check` runs) starts
  ssh in the caller's session, so ssh can ask for a password there.
  Copying the shim, the relay, the link, attached streams, and file reads
  start ssh in a session of their own (`transport_start(..., true)`), with
  no terminal to ask on, so a machine that needs a password fails there.
  Before part B, nothing said that a password was the reason.

## Problems a person has today

1. Each machine is typed in again, though `~/.ssh/config` already names it.
2. A machine that needs a password works from `remote check` and a plain
   launch, then fails as a link, without saying that a password is the
   reason.
3. Nothing sets up a key for a machine.
4. Every operation signs in again, and each one waits for a new connection.
5. Whether a machine can be reached is shown only for linked machines.
6. Renaming a machine added here, or changing its command in the Remotes
   tab, means removing it first.

## Proposal

### A. Machines from `~/.ssh/config` (problem 1)

- `backmux remote add NAME` without a command saves `ssh NAME` when `ssh -G
  NAME` names a host other than NAME itself, or when NAME is a `Host` entry.
- In the Remotes tab, `n` first lists the `Host` entries of `~/.ssh/config`
  (and the files it includes) that are not added yet, without patterns such
  as `*`. Enter adds the selected one; typing a name and a command works as
  it does now.
- The command saved is `ssh NAME`, so ssh keeps applying its own
  configuration; Backmux copies none of it.

### B. Sign-in check (problem 2), built

[Remote machines](remote.md#signing-in) describes it as built.

- `backmux remote check NAME` reports whether the machine is reached
  without a prompt: for a command that starts with `ssh`, it runs once
  with `-o BatchMode=yes`. Output: `pi: Linux aarch64, installed; signs in
  without a password`, or the error `pi needs sign-in: it did not accept a
  key from here, and without a terminal no password can be typed (ssh
  said: ...)`. The message names no `remote key`, since part C is not
  built.
- Background connections use `-o BatchMode=yes` too, so a link that cannot
  sign in fails at once and `remote ls` says `needs sign-in` instead of
  `unreachable`; the Remotes tab's State column says Sign-in.
  `remote link` refuses such a machine.

### C. Key setup (problem 3)

Built differently, for a new machine (2026-12-08): `backmux connect ADDRESS
-k`, or the `autokey` setting, adds this machine's key while it signs in
and saves the machine (`backmux help connect`). The proposal below, a key
for a machine already saved, is not built.

- `backmux remote key NAME` makes a key with `ssh-keygen` when
  `~/.ssh/id_ed25519` does not exist, then runs `ssh-copy-id` over the
  machine's command, in the caller's terminal, where ssh asks for the
  password once. It then runs the check from part B.
- The Remotes tab's `k` runs it in a new pane.
- Only for commands that start with `ssh`. Other commands, such as `boat
  ssh ID --`, are refused with the reason.

### D. One connection per machine (problem 4)

- For a command that starts with `ssh`, Backmux adds `-o ControlMaster=auto
  -o ControlPath=<short dir>/%C -o ControlPersist=10m`. The first operation
  signs in; the next ones reuse its connection for 10 minutes after the
  last one ends.
- The control socket's path must stay under 108 bytes, so the folder is
  short (for example `$XDG_RUNTIME_DIR/bm`), with `%C` (a hash) as the name.
- A setting turns it off for a machine whose ssh configuration has its own
  `ControlMaster`.

### E. Reachable or not (problem 5)

- The Remotes tab and `remote ls` show, for every machine, the result and
  time of the last contact: from a launch, a check, or the link. No new
  connections are made to find out.

### F. Edit in place (problem 6)

- `backmux remote rename NAME NEW` renames a machine added here too,
  keeping its link, its processes' records, and its recording copies.
- The Remotes tab's `e` edits the selected machine's command in the same
  input line `n` uses, and `r` renames it.

## Recommended order

B, then A, then D: they remove the failures and the typing. C and F are
small after them. E depends on B, which records the result.

## Open questions

1. Is part D's shared connection wanted by default, or only per machine?
2. Should part C's key be one key for all machines, as above, or one key
   per machine?
3. Does the Remotes tab need more than the keys above, such as a column for
   the user and the port?
