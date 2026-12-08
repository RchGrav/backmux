# Secrets

[Docs index](index.md) | [Glossary](glossary.md) | [Remote machines](remote.md)

Status: design, not built (2026-12-08). The owner chose this design. It is
built with the ACP agents, which are the first to need it.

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

1. `backmux secret set NAME` reads the value from a hidden prompt, or from
   standard input when that is not a terminal. The value is never taken
   from the command line, where it would be kept in the shell's history and
   shown in the process list.
2. `backmux secret ls` lists the names. It never shows a value.
3. `backmux secret rm NAME` deletes a secret.
4. `backmux secret get NAME` writes the value, and nothing else, to
   standard output. It is for tools that ask a helper program for a key
   when they need one, such as Claude Code's `apiKeyHelper`, so that the
   key is never in an environment. A program that runs this command itself
   receives the value; that is a deliberate act, not an accident.
5. A launch names the secrets it needs by reference: for example, the
   environment variable `CLAUDE_CODE_OAUTH_TOKEN` takes the value of the
   secret `claude-token`. The process record, its layouts, and the Record
   Manager hold the reference, never the value.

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
3. The encryption is compiled into Backmux's C code; no other program
   runs. HKDF uses Backmux's SHA-256 (`src/core/sha256.c`), and the cipher
   is Monocypher's `crypto_aead_lock`, vendored in `third_party/`.
4. A vault that does not decrypt, because it was copied to another machine
   or the machine ID changed (a reinstalled Windows, a cloned virtual
   machine), is reported as such, with the instruction to set its secrets
   again. A restored backup behaves the same way on a new machine.

## 6. Giving a secret to a program

1. **Environment.** Just before a launch, Backmux decrypts the secrets the
   launch names and puts them into the new program's environment only. Its
   own environment, other panes, and the shell that ran the command do not
   receive them. The buffers are zeroed once the program has started.
2. **Standard output.** `backmux secret get NAME` (rule 3.4).
3. **Remote machines.** The vault stays on the person's machine. For a
   launch on a remote machine, Backmux sends the values through the
   existing ssh connection as part of that launch. The remote machine keeps
   no vault and writes no value to disk.
4. A program's environment can be read by the person's account while the
   program runs (`/proc/PID/environ`), and the programs it starts inherit
   it. That is accepted under rule 1.3: a dump of the environment is a
   deliberate act, rarely an accident.

## 7. Masking

1. Backmux replaces every secret value with `[secret:NAME]` in everything
   it shows or hands on: `peek`, `logs`, MCP tools, the Record Manager,
   recordings, exports, chat, and error messages.
2. Masking covers what passes through Backmux. It does not cover output
   that an agent reads directly from a command it runs with its own tool.

## 8. Not covered

1. Protection from the person, or from a program that sets out to read a
   secret (rule 1.3).
2. Sharing a vault between machines. Each machine has its own; a secret is
   set again on each machine that keeps one.
3. A system keychain, such as Windows Credential Manager, macOS Keychain,
   or the Secret Service (rule 1.4).
