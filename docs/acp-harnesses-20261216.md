# Backmux agent tests on Venice and OpenRouter, 16 December 2026

**22 of 47 local agent entries returned a confirmed reply on both providers.**
**12 passed all five checks on both.**
Cline and both OpenCode entries passed all five.
The default picker showed 10 of the 12 as installed.

| Live check | Venice | OpenRouter |
|---|---:|---:|
| Agent Client Protocol (ACP) initialization | 47 | 47 |
| Session opened | 27 | 27 |
| Confirmed reply | 22 | 22 |
| Recalled the code on the next turn | 22 | 20 |
| Read the test file | 21 | 20 |
| Created the requested file | 20 | 19 |
| Used the Backmux catalog through the Model Context Protocol (MCP) | 14 | 13 |
| Passed all five checks in the same run | 14 | 13 |

## Choose an agent

In a shell, run `backmux help api-key` to find the commands for saving a provider key.
Paste the key only at the masked prompt.
Open the Agents panel with Ctrl-Space A.
Choose New and select a harness marked Provider.
Select Connection and press Right to choose Venice or OpenRouter.
Choose a model and save the profile.

In the Backmux interface, `/agent` opens the picker.
Enter uses the agent's own settings.
Press p to select a provider.
Use `.context` to check the active connection and model.
Some agents supply a separate `/context` command.

## What each result means

The five checks cover a reply, recall, a file read, a file edit and a catalog lookup.
The table lists the checks that passed in the latest run for each provider.
A missing check may have failed or never run.

- A reply required `BM_OK` in the response and at least one completed provider response.
  The last model ID recorded by the gateway also had to match the requested model.
- Recall required `fern42` in the next answer.
- A read required the fixture value in both a tool result and the answer.
- An edit required a new regular file named `check.txt` containing `verified`.
- The catalog check required tool evidence and an answer containing `access.self`.

Backmux ran on Linux from a development tree based on `5286c44f`.
The tests used disposable projects with no native account settings.
The default registry listed 46 entries, including 33 marked installed.
A temporary registry selected locally approved versions for 13 more entries and included one local entry absent from the default registry.
No newer version inherits a result for an older version.

The reported version comes from the agent during initialization.
The registry version is the version requested by the test registry.
The picker column shows the default registry status.
“Other version” means the default picker offered a different version for installation.

| Agent ID | Registry | Reported | Venice | OpenRouter | Picker |
|---|---|---|---|---|---|
| `autohand` | 0.9.14 | 0.9.14 | **All five** | **All five** | Other version |
| `cline` | 3.0.76 | 3.0.76 | **All five** | **All five** | Installed |
| `codex-acp` | 2.13.0 | 2.13.0 | **All five** | **All five** | Installed |
| `fast-agent` | 0.10.66 | 0.10.66 | **All five** | **All five** | Installed |
| `github-copilot-cli` | 1.0.125 | 1.0.125 | **All five** | **All five** | Other version |
| `glm-acp-agent` | 1.21.0 | 1.21.0 | **All five** | **All five** | Installed |
| `goose` | 1.63.0 | 1.63.0 | **All five** | **All five** | Installed |
| `kilo` | 7.8.32 | 7.8.32 | **All five** | **All five** | Installed |
| `mistral-vibe` | 3.2.1 | 3.2.1 | **All five** | **All five** | Installed |
| `opencode` | 2.5.1 | 1.19.5 | **All five** | **All five** | Installed |
| `opencode-v2` | 2.5.1 | 2.5.1 | **All five** | **All five** | Installed |
| `sigit` | 1.7.12 | 1.7.12 | **All five** | **All five** | Installed |
| `claude-acp` | 0.115.1 | 0.115.1 | Reply, recall, read, edit | **All five** | Installed |
| `crow-cli` | 0.1.52 | 0.1.52 | Reply, recall, read, edit | Reply, recall | Installed |
| `dimcode` | 0.5.38 | 0.5.38 | Reply, recall, read | Reply, recall, read | Installed |
| `dirac` | 0.6.7 | 0.6.7 | Reply, recall, read, edit | Reply, recall, read, edit | Installed |
| `gemini` | 0.73.0 | 0.73.0 | Reply, recall, read, edit | Reply, recall, read, edit | Installed |
| `kimi-code` | 2.10.0 | 2.10.0 | **All five** | Reply, recall, read, edit | Installed |
| `minion-code` | 0.1.44 | 0.1.44 | Reply, recall | Reply | Installed |
| `pi-acp` | 0.0.36 | 0.0.36 | Reply, recall, read, edit | Reply, recall, read, edit | Installed |
| `qwen-code` | 0.29.10 | 0.29.10 | **All five** | Reply, recall, read, edit | Other version |
| `vtcode` | 0.96.14 | 0.96.12 | Reply, recall, read, edit | Reply, read, edit | Installed |
| `agoragentic-acp` | 1.3.0 | 2.0.0 | Session error | Session error | Local only |
| `amp-acp` | 0.13.0 | 0.13.0 | Prompt error | Prompt error | Installed |
| `cortex-code` | 1.0.73 | 1.0.0 | No model call | No model call | Installed |
| `deepagents` | 0.1.7 | 0.0.1 | Prompt error | Prompt error | Installed |
| `harn` | 0.10.204 | 0.10.204 | Session error | Session error | Installed |
| `minimax-code` | 0.8.8 | 0.8.8 | Session timeout | Session timeout | Installed |
| `stakpak` | 0.3.88 | 0.3.88 | Prompt error | Prompt error | Installed |
| `antigravity-acp` | 1.5.29 | 1.5.32 | Sign-in | Sign-in | Installed |
| `auggie` | 0.37.0 | 0.37.0 (commit 903418fc) | Sign-in | Sign-in | Installed |
| `bob` | 2.1.0 | 2.1.0 | Sign-in | Sign-in | Installed |
| `codebuddy-code` | 2.191.0 | Unknown | Sign-in | Sign-in | Other version |
| `corust-agent` | 0.6.0 | 0.1.0 | Sign-in | Sign-in | Installed |
| `cursor` | 2026.12.10 | Unknown | Sign-in | Sign-in | Other version |
| `devin` | 3000.17.16 | 3000.17.16 | Sign-in | Sign-in | Other version |
| `factory-droid` | 1.33.0 | 1.33.0 | Sign-in | Sign-in | Installed |
| `gitlab-duo` | 10.9.0 | 10.9.0 | Sign-in | Sign-in | Other version |
| `grok-build` | 1.0.112 | Unknown | Sign-in | Sign-in | Other version |
| `junie` | 4289.3.0 | 26.12.1 (4289.3) | Sign-in | Sign-in | Other version |
| `kimchi` | 1.59.0 | 1.59.0 | Sign-in | Sign-in | Other version |
| `kimi` | 1.52.0 | 1.52.0 | Sign-in | Sign-in | Installed |
| `kiro` | 3.10.2 | 3.10.2 | Sign-in | Sign-in | Other version |
| `muse-code` | 1.4.28 | 1.4.28 | Sign-in | Sign-in | Installed |
| `nova` | 1.1.70 | 1.0.0 | Sign-in | Sign-in | Other version |
| `poolside` | 1.0.16 | 1.0.16 | Sign-in | Sign-in | Installed |
| `qoder` | 1.1.111 | 1.1.111 | Sign-in | Sign-in | Other version |

## Fixes verified with live replies

- Cline 3.0.76 loaded a private provider configuration with a timestamp and a local session token.
  Backmux also supplied the broker's MCP settings. Both providers passed the catalog check.
- GLM 1.21.0 rejected OpenRouter's repeated finish signal on the final usage event.
  After the gateway removed the empty repeated choice, all eight requests in the retest completed.
  The [decoder](../crates/backmux/src/bmux/gateway/stream/decode.rs) limits this change to GLM chat streams through OpenRouter.
  It preserves usage, text, tool calls and conflicting finish signals.
- The Claude Code tests selected the requested Claude model explicitly.
  Both providers replied. Only OpenRouter passed the catalog check in these two runs.

## Gaps in the tested versions

18 entries asked for sign-in on both providers.
That result describes the isolated test.
It leaves native authentication and other provider settings unverified.
7 more entries returned no confirmed reply on either provider.

- `agoragentic-acp` reported an unknown `session/new` method.
  `harn` rejected session parameters and treated a separate test prompt as source code.
- `minimax-code` timed out opening a session.
  `cortex-code` completed the first turn without contacting the gateway.
- `amp-acp`, `stakpak` and `deepagents` returned prompt errors.
  In a separate local test, Deep Agents reported that it could not import `@langchain/openai`.
- DimCode 0.5.38 reported that its ACP server does not support MCP over standard input and output.
  Both providers returned answers and file contents. Neither run verified the edit.
  A separate offline test returned `Tool call denied: source: capability_rule` for the write tool.
- Crow CLI reached the test request limit. Minion Code reached a budget or request limit.
  These runs leave some tool operations unverified.
- The Claude Code tests used Claude models.
  See [Anthropic's gateway requirements](https://code.claude.com/docs/en/llm-gateway) before choosing a different model.

## Reproduction and limits

Live tests can spend provider credit. One test can make several requests.
The budget applies to the command. It does not limit later conversations.
The following examples use the local registry available to the caller.

```sh
backmux bmux bmux.agents.list '{}'
backmux acp test --all --offline
backmux acp test cline --live --provider venice --model deepseek-v4-1-flash-1214 --budget 0.15
backmux acp test cline --live --provider openrouter --model openai/gpt-4o-mini --budget 0.15
```

The test registry SHA-256 was `2354de35496b7b30907adf91dcbb4c713922fabc67e8fb43b9fcbe5820378d15`.
The test set used `BACKMUX_ACP_REGISTRY_FILE` to select that temporary registry.
Rechecking the default registry may select other versions.

The final Venice runs used `deepseek-v4-1-flash-1214`, except for `claude-acp`, which used `claude-haiku-5-5`.
The final OpenRouter runs used `openai/gpt-4o-mini`, except for `claude-acp`, which used `anthropic/claude-haiku-4.5`.
The tests used several development builds.
Targeted retests replaced earlier results only for the affected agent and provider.

The gateway recorded 559 requests and 503 completed responses across 125 live evaluations, including retries.
It estimated $0.5247 in usage.
Only the providers can confirm billing.

The separate offline test used simulated responses.
On build `1afe6de9` it recorded 47 initializations, 27 sessions and 22 replies.
It verified 21 file reads, 20 edits and 11 catalog lookups.
It also recorded 20 successful cancellations and 19 recoveries from a simulated provider error.
The [simulator](../crates/backmux/src/bmux/gateway/simulate.rs) now uses the file tool formats advertised by Cline, Dirac and Autohand.
Dirac also requires an explicit completion in this test.
Crow CLI offered only MCP tools in the local interface check.
A failed or skipped simulation leaves that check unresolved.

A separate interface test launched saved profiles with real agent processes and a local test endpoint.
The interface displayed the test reply for all 22 entries that answered on both providers.
The live provider checks used the built-in evaluator, independently of the interface test.

See [the evaluation implementation](../crates/backmux/src/bmux/evaluation.rs),
[the agent adapters](../crates/backmux/src/bmux/gateway/harness.rs) and
[the earlier Linux results](acp-compatibility.md).
