# Docker-style process commands

[Docs index](index.md) | [Backmux identity](backmux-identity.md) | [Glossary](glossary.md)

Backmux applies Docker-style commands to managed host processes. Pass a host
program where Docker expects an image. Use a Backmux ID or name to address
an existing managed process. Run `backmux help aliases` for the command index.

## Launch and lifecycle

| Command | Effect | Successful output |
| --- | --- | --- |
| `run [OPTIONS] PROGRAM [ARG...]` | Launch the program. | Foreground output and the program's exit status. With `-d`, the full Backmux ID. |
| `create [OPTIONS] PROGRAM [ARG...]` | Retain launch settings in the Created state until `start` runs the program. | Full Backmux ID. |
| `start [OPTIONS] TARGET...` | Start an existing managed process using its retained settings. | Supplied targets. With attachment options, process output. |
| `restart [OPTIONS] TARGET...` | Stop and relaunch each target under its existing Backmux ID. | Supplied targets. |
| `stop [OPTIONS] TARGET...` | Request termination and wait. | Supplied targets, including already ended targets. |
| `kill [OPTIONS] TARGET...` | Send a signal to each running target. | Supplied targets that received the signal. |
| `rm [-f] TARGET...` | Remove specified processes and their output artifacts. | Removed targets. |
| `rename TARGET NEW_NAME` | Change the name while preserving the Backmux ID and retention state. | Silent. |
| `wait TARGET...` | Wait for exit and retrieve each recorded status. | One exit status per successful target, in argument order. |

On `run` and `create`, the first program operand ends Backmux option parsing.
`backmux run list` launches a program named `list`. Short launch switches can
be combined, such as `-dit` and `-dw /tmp`.
Backmux passes argument values as supplied. Under sudo, the default working
directory is `/`. Use `--workdir` to select another directory explicitly.

| Launch option | Effect |
| --- | --- |
| `-d`, `--detach` | Detach a `run` launch. Its supervisor records the exit status. |
| `-i`, `--interactive` | Relay standard input. Without a terminal, Backmux uses pipes. |
| `-t`, `--tty` | Allocate a pseudoterminal with combined output. |
| `-w`, `--workdir DIR` | Select the working directory. |
| `-e`, `--env KEY=VALUE` | Set an environment override. `-e KEY` copies a variable from the invoking environment when present. |
| `--env-file FILE` | Read environment assignments. |
| `--name NAME` | Assign the process name. |
| `--rm` | Remove the process and its output artifacts at exit. |
| `--restart POLICY` | Use `no`, `always`, `unless-stopped`, or `on-failure[:N]` on a nonterminal process. |
| `--detach-keys KEYS` | Set the attachment's detach sequence. |
| `--sandbox` | Run the program in a sandbox that hides the store, config, and vault, mounts a private `/tmp`, and drops `BACKMUX_*` environment variables. |
| `-v`, `--volume HOST:PATH[:ro]` | With `--sandbox`, bind-mount `HOST` at `PATH`, read-only with `:ro`. |
| `--read-only` | With `--sandbox`, keep the filesystem and private `HOME` read-only except the working directory, `/tmp`, writable `-v` targets, `--tmpfs` paths, and harness state. |
| `--tmpfs PATH` | With `--sandbox`, mount a private writable `tmpfs` at `PATH`. |
| `--network MODE` | With `--sandbox`, select network policy: `default` (built-in allow list), `none`, `host`, or a named network. HTTPS `CONNECT` enforces port 443 and TLS `ClientHello` SNI matching without TLS interception (domain fronting inside TLS remains possible). |
| `-p`, `--publish [HOSTIP:]HOSTPORT:PORT` | With `--sandbox`, forward `HOSTIP:HOSTPORT` (default `127.0.0.1`) to `PORT` inside the sandbox. |

Missing programs return 127. Programs that cannot execute due to access or
format errors return 126. The `run` and `create` parsers report Docker-style
option errors with status 125. Without `--sandbox`, isolation options (`-v`,
`--read-only`, `--tmpfs`, `--network`, `-p`) are refused with a hint to pass
`--sandbox`. `-P`/`--publish-all`, `--privileged`, and capability flags
(`--cap-add`, `--cap-drop`) remain refused.

`start -a` follows the execution's output. `start -i` also connects input
where the process supports it. `stop` and `restart` send SIGTERM by default.
`-s` selects the initial signal and `-t` sets the wait in seconds before
SIGKILL. The default wait is 10 seconds. `-t -1` waits indefinitely.
`kill` sends SIGKILL by default and accepts `-s SIGNAL`.

`rm -f` stops running targets with SIGKILL before removal. Missing targets
are skipped in force mode. Bare `rm` requires a target and fails.
`wait` returns zero when it retrieves a status, including a nonzero program
exit code. If Backmux lacks a recorded status, `wait` returns an error.
Backmux-native `wait` conditions also check terminal output.

## Inspect processes

`ps` shows the Docker-style columns below. `COMMAND` comes from the
launch command. `PORTS` reports observed host endpoints.

~~~text
BACKMUX ID  TYPE  COMMAND  CREATED  STATUS  PORTS  NAMES
~~~

Use `-a` to include inactive processes and `-q` for IDs only. The flags
combine as `-aq`. Use `--no-trunc` for expanded commands; IDs are always shown whole.
`--filter` accepts `id`, `name`, `status`, and `type` filters.
`--format` accepts documented fields and `json`.

`inspect TARGET...` prints a JSON array. The objects include `Id`,
`Name`, `State`, and `Config`. The Backmux fields include launch arguments,
retention, and available terminal observations. Use `--format` to select
fields such as `{{.State.Status}}`. Unknown exit status is JSON `null`.
See `backmux help inspect` for templates and examples.

`top TARGET` uses the host's process table to display the process group
and observable descendants. `stats [TARGET...]` samples CPU, resident memory,
and process counts. Unavailable values appear as `--` in tables and `null`
in JSON. Use `--no-stream` for one sample.

The native `list` view also includes the user, hosting shell, current command,
PID, and retention. `list --json` supports scripts that need inventory data.
`info --json TARGET` prints one object's detailed Backmux fields.

## Read output and send input

`logs TARGET` emits retained output. `--follow` continues reading while the
process runs. `--tail N` starts at the latest N lines. When Backmux recorded
timestamps, `--timestamps` adds them and `--since` or `--until` filters
by capture time. Newly recorded Docker-style pipe and service output keeps
standard output and standard error separate. Output from a pseudoterminal
uses one stream. Use `--view` at a terminal to browse the output.

`attach TARGET` connects to a running terminal or pipe-input console.
Use `--no-stdin` to connect without forwarding input. The default detach
sequence is Ctrl-Space followed by `]`. Detaching leaves the process running.
If a process launched by `run` or `create` ends during attachment, `attach`
returns its recorded exit status when available.

`exec TARGET PROGRAM [ARG...]` executes a program using a managed
shell's current directory and environment: Backmux types one `backmux _run`
command into the shell, so any shell it hosts works. The shell must be at
its prompt with an empty command line and no child processes. The command returns
captured output and the program's status. `--detach` returns once the shell
begins execution and directs output to its terminal. See `backmux help exec`
for input limits and environment or directory overrides.
