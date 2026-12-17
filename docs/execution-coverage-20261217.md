# Execution recording coverage, December 17, 2026

A child that started a new operating system session remained searchable when it inherited the recorded streams.
A child that wrote to a private pipe in the original session did not appear in project history.
These results apply to the synthetic workloads below.

## Observations

I used Backmux `v0.6.7-dirty` on Windows Subsystem for Linux 2, kernel `6.18.58.1-microsoft-standard-WSL2`.
Each trial used an isolated home and store with an empty test registry.
I started Python through the Model Context Protocol broker's `process.launch` action in three modes.
Each parent finished with exit code zero. All markers were synthetic.

| Output path | Job | Pipe | Pseudoterminal (PTY) |
| --- | --- | --- | --- |
| Parent standard output and standard error | Both found | Both found | Both found |
| Child with inherited output | Found | Found | Found |
| Child in a new session with inherited output | Found | Found | Found |
| Child output collected privately by its parent | Absent | Absent | Absent |
| Child output redirected to a file | Absent | Absent | Absent |
| Pipeline from `printf` to `sed` | Final text only | Final text only | Final text only |

The parent checked the private pipe and file contents before exiting. Both contained the expected bytes.
The pipeline changed the text before writing to the recorded stream.

- `logs.read` returned separate output and error strings for the job and pipe. The PTY returned both through standard output with carriage returns before newlines.
- `history.search` returned the parent program and process record for the inherited child output. Neither identified which child wrote that line.
- Searching for the error marker returned the role `terminal` in every mode. The match carried no stream field.
- The job produced a log without a `.thst` file. The pipe and PTY searches returned logical occurrences from indexed recordings.

## Reproduce the test

1. Save the following Python program in a temporary project. Run each trial in a separate test store or use distinct process names.

```python
import subprocess
import sys

def run(code, **options):
    return subprocess.run([sys.executable, "-c", code], check=True, **options)

print("parentout", flush=True)
print("parenterr", file=sys.stderr, flush=True)
run("print('inherited')")
run("print('newsession')", start_new_session=True)
result = run("print('privatepipe')", capture_output=True)
assert result.stdout == b"privatepipe\n"
with open("file", "wb") as output:
    run("print('fileonly')", stdout=output)
with open("file", "rb") as output:
    assert output.read() == b"fileonly\n"
subprocess.run(["sh", "-c", "printf stageone | sed s/stageone/stagetwo/"], check=True)
print("assertionspassed", flush=True)
```

2. From the temporary project, call `process.launch` with the Python executable and script path as separate `argv` elements. Test `job`, `pipe` and `pty`.
3. Pass each returned `data.execution` to `wait` as `target`. Check the exit code.
4. Call `logs.read` with the process ID. Compare the returned streams.
5. Use `history.list` with `source` set to `recording`. Select the session whose `process` matches the launch.
6. Call `history.search` with that session and each marker. Check warnings before interpreting empty results.

The trials did not exercise real agent harnesses, Windows programs, macOS, detached daemons, disk faults or throughput.
They provide no estimate of recording cost or secret detection accuracy.

## Design implications

A process relationship can explain why a command ran. It cannot establish which bytes reached a recorder.
A [new session](https://man7.org/linux/man-pages/man2/setsid.2.html) changes session and process group membership.
A [child subreaper](https://man7.org/linux/man-pages/man2/PR_SET_CHILD_SUBREAPER.2const.html) can adopt orphaned descendants.
Neither mechanism supplies copies of private output.

On Linux, [pidfd_getfd](https://man7.org/linux/man-pages/man2/pidfd_getfd.2.html) duplicates a descriptor referencing the same open file description.
Reading from a duplicate pipe reader competes with the intended reader.
The [ptrace access checks](https://man7.org/linux/man-pages/man2/ptrace.2.html) also restrict access to non-dumpable processes, even under the same user ID.

The [ACP launcher](../crates/backmux/src/acp/server_spawn.rs) connects to the harness through standard streams.
The [ACP masking code](../crates/backmux/src/acp/masking.rs) distinguishes reported terminal and tool channels.
A harness may consume private command output and report only a summary. Preserve the distinction between reported text and recorded output.

See the [execution journal proposal](scripting.md#execution-journal-proposal) for the next experiment.
