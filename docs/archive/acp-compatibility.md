# ACP compatibility on Linux

For results on Venice and OpenRouter, see the [16 December harness tests](acp-harnesses-20261216.md).
The tables below describe the earlier build and its adapter settings.

## 13 December 2026

Backmux tested 47 locally installed registry entries on 2026-12-13.
All 47 initialized ACP. Of these, 37 advertised listing and 43 advertised loading.
A capability advertisement does not show that a session operation succeeded.

The live runs selected Venice and `deepseek-v4-1-flash-uncensored`.
The table uses the latest targeted retest when available. Each positive text result also had a gateway response.
Twelve harnesses completed text, context, reading and editing tests. All twelve reported the selected upstream model.
Nine returned the Backmux catalog description to the gateway and answered `access.self`.
The test used a local MCP control server inside a disposable network namespace.
Claude Code used Manual mode on the successful retest. Cline requested authentication with the attempted provider settings.

The live runs created 21 sessions. Sixteen list calls and ten load calls succeeded.
A later failure can prevent a load attempt. Authentication errors only describe the isolated run.
The test mounted no native accounts. An unsuccessful attempt leaves other endpoint options unverified.

## Live observations

The version column gives the registry version. A different reported adapter version appears in parentheses.
A dash means no observation. The protocol column shows the harness request and upstream request.
The diagnostic column shows the last observed failure. A missing endpoint configuration leaves routing unverified.

| Registry ID | Version | Session | Protocol | Text | Read | Edit | MCP | Method or diagnostic |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| agoragentic-acp | 1.3.0 (2.0.0) | — | — | — | — | — | — | session/new · adapter error (-32601) |
| amp-acp | 0.13.0 | yes | — | — | — | — | — | session/prompt · adapter error (-32603) |
| antigravity-acp | 1.5.29 (1.5.30) | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| auggie | 0.37.0 (0.37.0 (commit 903418fc)) | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| autohand | 0.9.14 | yes | — | — | — | — | — | session/prompt · timeout |
| bob | 2.1.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| claude-acp | 0.115.1 | yes | Messages → Chat | yes | yes | yes | yes | ANTHROPIC_BASE_URL · Messages |
| cline | 3.0.76 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| codebuddy-code | 2.191.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| codex-acp | 2.13.0 | yes | Responses → Responses | yes | yes | yes | yes | CODEX_HOME · Responses |
| cortex-code | 1.0.73 (1.0.0) | yes | — | no | — | — | — | No inference reached the gateway. |
| corust-agent | 0.6.0 (0.1.0) | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| crow-cli | 0.1.52 | — | — | — | — | — | — | session/new · adapter error (-32603) |
| cursor | 2026.12.10 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| deepagents | 0.1.7 (0.0.1) | yes | — | — | — | — | — | session/prompt · adapter error (-32603) |
| devin | 3000.17.16 | yes | — | — | — | — | — | session/prompt · authentication requested (-32000) |
| dimcode | 0.5.38 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| dirac | 0.6.7 | yes | — | — | — | — | — | session/prompt · timeout |
| factory-droid | 1.33.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| fast-agent | 0.10.66 | yes | Chat → Chat | yes | yes | yes | yes | FAST_AGENT_MODEL · Chat |
| gemini | 0.73.0 | yes | Gemini → Chat | yes | yes | yes | — | Test request limit reached. |
| github-copilot-cli | 1.0.125 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| gitlab-duo | 10.9.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| glm-acp-agent | 1.21.0 | yes | — | — | — | — | — | session/prompt · adapter error (-32603) |
| goose | 1.63.0 | yes | Chat → Chat | yes | yes | yes | yes | GOOSE_PROVIDER · Chat |
| grok-build | 1.0.112 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| harn | 0.10.204 | — | — | — | — | — | — | session/new · adapter error (-32602) |
| junie | 4289.3.0 (26.12.1 (4289.3)) | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| kilo | 7.8.32 | yes | Chat → Chat | yes | yes | yes | yes | OPENCODE_CONFIG_CONTENT · Chat |
| kimchi | 1.59.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| kimi | 1.52.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| kimi-code | 2.10.0 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| kiro | 3.10.2 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| minimax-code | 0.8.8 | — | — | — | — | — | — | session/new · timeout |
| minion-code | 0.1.44 | yes | — | no | — | — | — | No inference reached the gateway. |
| mistral-vibe | 3.2.1 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| muse-code | 1.4.28 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| nova | 1.1.70 (1.0.0) | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| opencode | 2.5.1 (1.19.5) | yes | Chat → Chat | yes | yes | yes | yes | OPENCODE_CONFIG_CONTENT · Chat |
| opencode-v2 | 2.5.1 | yes | Chat → Chat | yes | yes | yes | yes | OPENCODE_CONFIG_CONTENT · Chat |
| pi-acp | 0.0.36 | yes | Chat → Chat | yes | yes | yes | — | Test request limit reached. |
| poolside | 1.0.16 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| qoder | 1.1.111 | — | — | — | — | — | — | session/new · authentication requested (-32000) |
| qwen-code | 0.29.10 | yes | Chat → Chat | yes | yes | yes | yes | Test request limit reached. |
| sigit | 1.7.12 | yes | Chat → Chat | yes | yes | yes | yes | OpenAI environment · experimental |
| stakpak | 0.3.88 | yes | — | — | — | — | — | session/prompt · adapter error (-32603) |
| vtcode | 0.96.14 (0.96.12) | yes | Responses → Responses | yes | yes | yes | no | OpenAI environment · experimental |

## Simulated observations

The offline run created 22 sessions. Twelve agents received simulated text.
Eight completed the simulated read. The fixture recognizes a subset of file tool schemas.
Cancellation means the adapter returned the ACP stop reason `cancelled` after an immediate cancellation request.
Error means the gateway injected an HTTP error. Recovery means a later prompt returned the expected text.
The fixture does not measure live inference quality.

| Registry ID | Session | Text | Read | Cancel | Error | Recovery | List | Load |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| agoragentic-acp | — | — | — | — | — | — | — | — |
| amp-acp | yes | — | — | — | — | — | yes | — |
| antigravity-acp | — | — | — | — | — | — | — | — |
| auggie | — | — | — | — | — | — | — | — |
| autohand | yes | — | — | — | — | — | yes | — |
| bob | — | — | — | — | — | — | — | — |
| claude-acp | yes | yes | yes | yes | yes | yes | yes | yes |
| cline | — | — | — | — | — | — | — | — |
| codebuddy-code | — | — | — | — | — | — | — | — |
| codex-acp | yes | yes | no | yes | yes | yes | yes | yes |
| cortex-code | yes | no | — | — | — | — | yes | — |
| corust-agent | — | — | — | — | — | — | — | — |
| crow-cli | yes | no | — | — | — | — | yes | — |
| cursor | — | — | — | — | — | — | — | — |
| deepagents | yes | — | — | — | — | — | — | — |
| devin | yes | — | — | — | — | — | yes | — |
| dimcode | — | — | — | — | — | — | — | — |
| dirac | yes | — | — | — | — | — | yes | — |
| factory-droid | — | — | — | — | — | — | — | — |
| fast-agent | yes | yes | no | yes | yes | yes | yes | yes |
| gemini | yes | yes | yes | yes | yes | yes | — | yes |
| github-copilot-cli | — | — | — | — | — | — | — | — |
| gitlab-duo | — | — | — | — | — | — | — | — |
| glm-acp-agent | yes | — | — | — | — | — | yes | — |
| goose | yes | yes | no | no | yes | no | yes | yes |
| grok-build | — | — | — | — | — | — | — | — |
| harn | — | — | — | — | — | — | — | — |
| junie | — | — | — | — | — | — | — | — |
| kilo | yes | yes | yes | no | yes | yes | yes | yes |
| kimchi | — | — | — | — | — | — | — | — |
| kimi | — | — | — | — | — | — | — | — |
| kimi-code | — | — | — | — | — | — | — | — |
| kiro | — | — | — | — | — | — | — | — |
| minimax-code | — | — | — | — | — | — | — | — |
| minion-code | yes | no | — | — | — | — | — | — |
| mistral-vibe | — | — | — | — | — | — | — | — |
| muse-code | — | — | — | — | — | — | — | — |
| nova | — | — | — | — | — | — | — | — |
| opencode | yes | yes | yes | no | yes | yes | yes | yes |
| opencode-v2 | yes | yes | yes | yes | yes | yes | yes | yes |
| pi-acp | yes | yes | yes | yes | yes | yes | yes | yes |
| poolside | — | — | — | — | — | — | — | — |
| qoder | — | — | — | — | — | — | — | — |
| qwen-code | yes | yes | yes | yes | yes | yes | yes | yes |
| sigit | yes | yes | yes | no | yes | yes | yes | yes |
| stakpak | yes | — | — | — | — | — | — | — |
| vtcode | yes | yes | no | yes | yes | yes | — | yes |

## Usage and limits

The local usage log recorded 4,127,031 input tokens and 33,834 output tokens across development runs.
Recorded costs totalled approximately $1.263. Three additional DeepSeek replies lacked a cost field.
Applying catalog prices to those token counts brings the estimate to $1.269.
This estimate includes earlier model trials. It excludes any unreported provider charges.
Only the provider account can establish actual expenditure.

Backmux verified the installed interactive MCP path with OpenCode and Claude Code.
The registry tests used disposable projects. They do not establish native sign-in, persistence across broker restarts, or support for other models.
The endpoint settings in the Rust harness module are attempts for the tested versions.
For agents without a dedicated configuration, the probe tried OpenAI environment variables.
A timeout or authentication request does not establish that the vendor requires a subscription.
