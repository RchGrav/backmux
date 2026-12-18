# Provider sources and checks

Checked 18 December 2026. [Using the picker](bmux.md) covers sign-in, credentials and routes.

## Direct sign-in

The [ACP registry](https://github.com/agentclientprotocol/registry) supplies agent entries and installation instructions.
Backmux checks the selected adapter's initialization reply. The
[configurable providers draft](https://agentclientprotocol.com/rfds/custom-llm-endpoint)
defines provider slots with supported protocols. Backmux calls `providers/list` only when advertised.
It matches the protocol to known endpoint and header configurations and repeats discovery before
`providers/set` on the launch connection. An unusable advertised list yields no direct key choices.
The draft does not give every harness a universal provider catalog.

Without that capability, agent inspection, the picker and the broker read the same installed declarations.
The picker shows **Installed settings**. Reopening it or refreshing sign-in rereads the installation.
The launcher checks the selected mapping again. Unrecognized bundle formats produce no inferred bindings.
The fallback reader recognizes the following layouts.

* [Cline ACP](https://github.com/cline/cline/blob/9989d14323e87ca176c90916100e9437751b9129/apps/cli/src/acp/acpAgent.ts)
  reads `CLINE_PROVIDER` and `CLINE_API_KEY`. Cline 3.0.77 embeds provider definitions in the executable
  (including npm's `bin/.cline`). Backmux reads the provider ID, model source, default model and
  `apiKeyEnv`. Ollama required local discovery. A Cline check verifies both the provider and model options.
* [OpenCode](https://opencode.ai/docs/providers/) 1.19.5 embeds its own provider metadata.
  Backmux reads the ID, environment, SDK and models. It uses the declared key variable and selects
  a matching model through ACP when necessary. Lilac and Perplexity had declarations but no matching
  ACP model in this build. The Google integration accepts `GEMINI_API_KEY`.
* [pi-acp](https://github.com/svkozak/pi-acp) 0.0.36 delegates to Pi.
  Backmux checks [pi-ai's environment mappings](https://github.com/earendil-works/pi/blob/main/packages/ai/src/env-api-keys.ts)
  and local chat model files (tested with 1.10.0). Cloudflare, Azure and Vertex require more than a single key.
* Other direct fallbacks use the explicit secret mappings in `acp/harnesses.rs`.
  The installed adapter can also offer authentication methods independently of API keys.

The `openrouter` and `OPENROUTER_API_KEY` vault names refer to separate entries if both exist.
Cline receives the selected value as `CLINE_API_KEY` with `CLINE_PROVIDER=openrouter`.
OpenCode and Pi receive `OPENROUTER_API_KEY`. The broker requires an exact binding before releasing a credential.
A recognizable prefix can flag a mismatch. **Ready** records an ACP check for this vault version.
An adapter may defer API authentication until inference.

## Proxy and browser metadata

The gateway in `crates/backmux/src/bmux/gateway` has separate client adapters.
See [adapter checks](acp-harnesses-20261216.md) and `harness.rs` for the supported client protocols.
The local relay supplies a session token. Backmux holds the upstream key and translates requests
to Chat Completions for generic endpoints.

[Models.dev](https://github.com/anomalyco/models.dev/blob/dev/README.md) publishes a
[provider object keyed by ID](https://models.dev/api.json). Backmux checks `id`, `name`, `env`, `npm`,
`api` and the per-model IDs and text modalities. For the
[OpenAI-compatible SDK](https://github.com/vercel/ai/blob/main/packages/openai-compatible/src/openai-compatible-provider.ts)
the gateway uses HTTPS, bearer authorization and Chat Completions.
Native SDK entries require a separate known Chat Completions endpoint.
Backmux excludes incomplete, multi-credential and unsafe configurations.
When a variable does not match the provider identity, a separate provider-scoped vault reference
prevents automatic reuse. A conflicting known key is rejected.
Existing custom endpoints take precedence. Venice and OpenRouter retain their native model catalogs.

The picker and provider listing refresh the full public feed on demand after 24 hours, or on explicit refresh.
Backmux uses curl without user configuration, authentication or redirects and limits download size and duration.
A successful refresh atomically replaces the cached selection, including removals.
An invalid or empty result leaves the last usable cache in place. The feed has an ETag.
The [experimental shard index](https://models.dev/experimental/v2.0/index.json) has a schema version
and per-provider hashes for a different dataset. Backmux uses the full feed and local fetch time.
The project publishes an [MIT license](https://github.com/anomalyco/models.dev/blob/dev/LICENSE).
Backmux downloads metadata at runtime.

The checked feed had documentation links and no provider descriptions or homepage fields.
The optional [All AI Provider List](https://github.com/foisalislambd/all-ai-provider-list#license)
directory publishes [websites and notes](https://github.com/foisalislambd/all-ai-provider-list/blob/main/data/providers.json)
under MIT as stated in its README. Backmux fetches it separately on opening sign-in or proxy providers,
caches it for a day and matches both slug and variable. It cannot configure the gateway.
The UI labels those notes, honors supplied provider descriptions and shows separate website and documentation links.
For simple service hosts such as `platform.deepseek.com`, Backmux can derive a site at
[deepseek.com](https://www.deepseek.com/en/) when the parent name matches the provider ID.
The [developer portal](https://platform.deepseek.com/) stays separate.
Browser actions use the local URL opener. OAuth flows come from the adapter.

## Repeat the checks

Run from the repository root. Supply absolute paths for the installed programs.
The optional adapter check requires Linux, Bubblewrap and Node for Pi.
It uses isolated homes, disabled networking and synthetic credentials.
It checks each Cline selection separately. For Pi and OpenCode it checks advertised model choices
with the declared variables populated together. It does not send model prompts.

```sh
python3 tests/check_installed_providers.py --backmux ./backmux \
  --cline "$CLINE_BIN" --opencode "$OPENCODE_BIN" --pi-acp "$PI_ACP_BIN" --pi "$PI_BIN"
cargo test -p backmux --lib current_catalog_roundtrips -- --ignored --nocapture
BACKMUX_TEST_BIN=./backmux-test python3 tests/test_agent_providers.py
BACKMUX_TEST_BIN=./backmux-test python3 tests/test_proxy_providers.py
BACKMUX_TEST_BIN=./backmux-test python3 tests/test_terminal_browser.py
```

The catalog check downloads the current feed and creates an isolated encrypted vault.
The proxy test uses a fixture cache, then a local HTTP service that checks the model ID and bearer credential.
The adapter checks and live catalog counts can change as upstream releases change.
