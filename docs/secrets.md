# Secrets

[Docs index](index.md) | [Glossary](glossary.md) | [Remote machines](remote.md)

Backmux includes the encrypted user vault,
`backmux vault` CLI, `--secret ENV=NAME` launch injection, and output masking
across `screenshot`, `logs`, and the ACP/MCP brokers.

This page describes how Backmux keeps secrets, such as API keys and sign-in
tokens, and gives them to the programs that use them.

## 1. Purpose

1. A program that Backmux starts can use a secret without the value being
   written into Backmux's files or shown by Backmux.
2. An agent can use a secret without the value reaching its context by
   accident: through a file it reads, a command's output, or anything
   Backmux shows it.
3. The store does not protect a secret from the person, or from a program
   that runs as the person and sets out to read it. Anything the person can
   read, a program running as the person can read too. The goal is to
   prevent accidental exposure, not deliberate access.
4. The store needs no program outside Backmux, such as a keychain service.
   On WSL, Backmux reads one value from Windows through interop (rule 4.2).

## 2. Terms

- **Secret**: a named value, such as an API key, kept in the vault.
- **Vault**: the encrypted file that holds the secrets of one person on one
  machine.
- **Vault key**: the key that encrypts the vault. It is derived when the
  vault is opened and is never written to disk.

## 3. Commands

1. Use a label for `NAME`. Run `backmux vault create openrouter` for OpenRouter
   or `backmux vault create venice` for Venice. Paste the key at the prompt.
   An empty answer at the prompt leaves the vault unchanged. Backmux
   rejects labels that match known API key patterns.
   `backmux vault create NAME` shows one asterisk per character typed or
   pasted at the terminal. Backspace deletes a character. Ctrl-U clears the
   input. Press Enter to save or Ctrl-C to cancel. After a successful save,
   the terminal shows the character count and the masked value. The last
   five characters remain visible for values longer than five characters.
   Piped input produces no preview. The value is never taken
   from the command line, where it would be kept in the shell's history and
   shown in the process list.
2. `backmux vault list` prints each name and a masked value separated by a tab,
   sorted by name. Dashes stay in place and asterisks hide all but the last
   five characters. Short values (five characters or fewer) and unsafe
   suffixes stay masked. If the preview would reveal the whole value,
   Backmux hides the suffix too or prints `[hidden]`. Older labels that
   match known API key patterns remain hidden.
3. `backmux vault delete NAME` deletes a secret.
4. `backmux vault update NAME` replaces a saved value. Create fails when
   the name already exists. Update fails when the name is missing. The CLI
   has no command to print a saved value.
5. `backmux run|call|detach|server|create --secret ENV=NAME` names the
   secrets a launch needs by reference (for example,
   `CLAUDE_CODE_OAUTH_TOKEN=claude-token`). Backmux resolves `NAME` from the
   user vault right before child `exec` and injects `ENV=VALUE` into the child
   environment only. The process record, its layouts, and the Record Manager
   hold the reference, never the value.

Backmux agents can pass credentials by name. The launcher checks the
calling process's ancestry for a running local ACP broker in the same
store, using the same Backmux executable and a live broker socket. Names,
environment variables and MCP session labels cannot establish that relationship.
Restart an older agent after replacing the executable to use this feature.
The check applies to new launches, explicit starts and recalls, custom
broker environments and MCP upstream launches. Creating a record only
saves references. Native provider sign-in uses its own validated adapter
selection. Other launches work without the vault.

This check limits accidental disclosure through Backmux commands. A process
running under your account can still access its own environment. A child of
a managed agent can request a credential. Verify the program and the sender
before using an entry and keep sensitive values out of files and messages.

## 4. The vault key

1. Backmux derives the vault key with HKDF-SHA256 from:
   - the machine ID (rule 2);
   - the person's account: the numeric user ID and the user name;
   - a fixed string compiled into Backmux, which keeps the key distinct
     from any other use of the same inputs;
   - the vault's salt: 16 random bytes in the vault file's header.
2. The machine ID:

   | Where Backmux runs | Machine ID |
   |---|---|
   | WSL | Windows' `MachineGuid`, read with `/mnt/c/Windows/System32/reg.exe query "HKLM\SOFTWARE\Microsoft\Cryptography" /v MachineGuid` |
   | Linux | `/etc/machine-id` |
   | macOS | `IOPlatformUUID`, read through IOKit |

   On WSL, Backmux calls `reg.exe` by its full path and does not depend on
   the Windows `PATH`. If interop fails, Backmux reports that the vault
   needs interop and does not fall back to `/etc/machine-id`; a vault made
   with one ID would not open with the other. On Linux, an empty or missing
   `/etc/machine-id` is an error, and no vault is created.
3. Why `MachineGuid` on WSL: it stays the same whether or not the
   distribution runs systemd, and through a reset or reinstall of the
   distribution. Every distribution on the same Windows installation reads
   the same ID; the account in rule 1 keeps people apart.
4. Why HKDF and not a password hash such as Argon2id: every input can be
   read by anyone who runs as the person, so there is nothing to guess and
   a slow derivation adds no protection. This is the limit stated in
   rule 1.3.
5. The derived key is kept in locked memory (`mlock`) while the vault is
   open, and is zeroed after use.

## 5. The vault file

1. One file in Backmux's data folder, readable and writable by its owner
   only (mode 0600):

   | Field | Size | Contents |
   |---|---|---|
   | Magic and version | 4 bytes | `BMV1` |
   | Salt | 16 bytes | random, chosen when the vault is created |
   | Nonce | 24 bytes | random, chosen on every write |
   | Ciphertext and tag | variable, plus 16 bytes | the names and values, encrypted with XChaCha20-Poly1305 |

2. A write encrypts the whole map with a new nonce, writes a temporary file
   in the same folder, syncs it, and renames it over the vault.
3. The encryption is compiled into Backmux; no other program runs. It is
   in Backmux's own Rust crate, with the ACP client, using RustCrypto's
   `chacha20poly1305` and `hkdf`. libth is not involved.
4. A vault that does not decrypt, because it was copied to another machine
   or the machine ID changed (a reinstalled Windows, a cloned virtual
   machine), is reported as such, with the instruction to set its secrets
   again. A restored backup behaves the same way on a new machine.

## 6. Giving a secret to a program

1. **Environment.** Just before a launch, Backmux decrypts the secrets the
   launch names and puts them into the new program's environment only. Its
   own environment, other panes, and the shell that ran the command do not
   receive them. The launcher and output-capture helper clear their
   child-secret buffers after fork, and the broker unsets injected secret
   variables from its `environ` after spawning the child (the C library may
   retain the freed `setenv` allocation until the broker exits). The broker
   or output-capture masker holds only the launch's `--secret` values until
   the program ends and zeroes its stored pattern and pending buffers on exit
   (the compiled Aho-Corasick automaton and any reallocated temporary buffers
   are freed without explicit zeroing).
2. **Remote machines.** The vault stays on the person's machine. For a
   launch on a remote machine, Backmux sends the values through the
   existing ssh connection as part of that launch. The remote machine keeps
   no vault and its process record stores no secret values, though remote
   process output logs are not masked on write.
3. A program's environment can be read by the person's account while the
   program runs (`/proc/PID/environ`), and the programs it starts inherit
   it. That is accepted under rule 1.3: a dump of the environment is a
   deliberate act, rarely an accident.

## 7. Masking

1. For local processes launched with `--secret`, Backmux masks the launch's
   secret values (8 bytes or longer, including `\r\n` forms of multi-line
   secrets on PTYs) on write with `[secret:NAME]` (or `*` per cell in saved
   screen snapshots, preserving cell attributes, colors, wide characters,
   and combining marks) in:
   - persisted process logs (`<id>.log`, streaming across chunk boundaries
     per pipe),
   - persisted screen snapshots (`<id>.screen`, `<id>.altscreen`),
   - console message history (`<id>.msgs`).
   Backmux also masks active vault secrets on read or in transit in:
   - plain `screenshot` text, with a named mask for matching values,
   - `screenshot --image`, `--json` and `--ruler` output, with an asterisk in each matching screen cell,
   - `logs` output (streaming across consecutive log records),
   - ACP broker agent stdout, stderr, event logs (`logs/<id>.acp.<N>`), and
     `.msgs` history,
   - message bodies in `msg --received`, inbox listings, reply waits and `monitor`,
   - MCP broker tool output, `tools/list`, and upstream error messages.
   The process log writer masks credentials selected at launch.
   The ACP broker loads its mask when it starts.
   It checks streamed messages, reasoning and tool text across updates.
   It decodes terminal output chunks before matching their bytes.
   A later vault change leaves existing log files and process environments unchanged.
   The API checks saved events against the current mask when serving `agent.events` pages.
   Saved `.screen` and `.altscreen` snapshots do not mask secrets split across
   hard line breaks, TUI-wrapped rows (where the program positions the cursor
   rather than soft-wrapping), or values that have scrolled partly off screen.
   What each view shows:
   - Foreground `run` (without `-i` or `-t`), `logs`, `logs -f`,
     `backmux --tail`, and `screenshot` show masked output; held prefix bytes appear
     once the next bytes arrive. A stream ending with the first 4 or more
     bytes of a secret shows its `[secret:NAME]` label (for example,
     output ending in `"https"` against a URL secret becomes the label), while
     1–3 trailing prefix bytes appear as written.
   - A `-t` attach and a workspace pane show the live terminal screen unmasked.
   - A pipe-mode client (`run -i` / `-di` without `-t`) first replays the
     masked `.log` (plus any currently held prefix) for output printed before
     it connected, then receives live raw (unmasked) output.
   Detached `-d --secret` launches keep a background helper process to record
   the exit status and mask saved output on write. With `--restart` and
   `--secret`, or a Docker-style launch without a terminal, the Backmux process
   that restarts the program keeps reading output from background children of
   earlier runs (up to 32 open pipes); once that process ends or the 32-pipe
   limit closes an old pipe, background children still holding those pipes open
   receive `SIGPIPE` on their next write (or `EPIPE` if `SIGPIPE` is ignored).
   If Backmux cannot read an existing vault, it refuses image, JSON, ruler and MCP screen captures.
   For processes launched with `--secret`, Backmux also refuses plain `screenshot` and `logs` output.
   For other processes, a plain text read can print a warning and return unmasked output.
2. Masking limits: matching is exact-byte only. Secrets shorter than 8 bytes
   are not masked (to avoid garbling normal output). A value split across two
   different pipes (stdout and stderr, or two runs) is not masked.
   Apart from the terminal data field in ACP updates, arbitrary encodings can prevent a match.
   Examples include base64, URL encoding and escape sequences inserted into the value.
3. Treat recordings, exports, chat and inbox transcripts, and the interactive log viewer as sensitive.
   A masked API response does not remove the original content from storage.
4. Masking covers what passes through Backmux. It does not cover output
   that an agent reads directly from a command it runs with its own tool.

## 8. Not covered

1. Protection from the person, or from a program that sets out to read a
   secret (rule 1.3). The vault key is derived from machine ID + UID +
   username + salt; it keeps secrets out of output and agent context, and is
   not encryption against someone holding both your vault file and
   `/etc/machine-id`.
2. Sharing a vault between machines. Each machine has its own; a secret is
   set again on each machine that keeps one.
3. A system keychain, such as Windows Credential Manager, macOS Keychain,
   or the Secret Service (rule 1.4).
