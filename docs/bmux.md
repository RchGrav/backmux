# Internal bmux API

The Rust module `backmux_core::bmux` provides read-only queries for a local workflow host.
The interface shares its agent search and provider model filters.
The module does not run scripts or expose an external listener.

## Query a snapshot

The host constructs a `Snapshot` from registry entries and provider models.
Deserialize a request as `bmux::Query` and call `Snapshot::query`.
Both operations return JSON arrays. An empty result can mean the host has no data for that provider.

| Method | Required fields | Optional fields |
| --- | --- | --- |
| `bmux.agents.list` | None | `search` matches a name or registry ID |
| `bmux.models.list` | `provider` accepts `venice` or `openrouter` | `search` matches a model ID. Set `tools` to true to require advertised tool support. |

```json
{"method":"bmux.models.list","provider":"venice","tools":true,"search":"coder"}
```

Agent results include the registry version and local availability.
The version of a program on PATH can differ.
The host retains launch arguments, environment variables and vault access.
A query cannot install an adapter, contact a provider or spend credits.

## Check a provider in the interface

1. Enter `/agent list` in `backmux interface`.
2. Press Tab to select Venice or OpenRouter. Each tab loads the public text model catalog on first use.
3. Press / to search by model ID. Press Enter to apply the search.
4. Press t to filter for tool support. Use the arrow keys to inspect model prices and context limits.
5. Press r to refresh the current catalog. A failed refresh retains the previous results until the selector closes.

**A provider test can spend credit.** Store the key with `backmux secret set venice` or `backmux secret set openrouter`.
Press Enter on a model to review the request. Press y to send it once or Esc to cancel.
The provider receives the selected model ID and the fixed prompt `Reply with only OK.` with a 16-token output limit.
Backmux checks the reply after trimming whitespace. A different reply can still incur a charge.

This check bypasses ACP. It does not configure a harness, test tool calling or change any running session.
