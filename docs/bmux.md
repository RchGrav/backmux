# Connect an agent to a model

Open `backmux interface` in the project directory. Use `/agent list` to choose an agent.
Enter on the Agents tab uses the agent's own configuration. Press c to
review the saved provider and model. Press / to filter the list, then
Enter to apply the filter. Esc clears the filter or closes the list.

On Linux, an open interface keeps using its running build after an update.
Open another interface with Ctrl-Space / to use the installed build.

## Check the native account

Select an agent and press **p** to open Providers. Backmux asks the installed adapter for its sign-in state if it advertises ACP `auth/status`.
The check uses read-only ACP discovery. It does not install packages, start a session or submit a prompt.
An adapter can contact its service during the check. Press **r** to check again or **Esc** to return to Agents.

Select **Native** and press **Enter** to start with the harness configuration. A saved provider route stays saved for later use.
If the adapter is missing, Enter starts the installation flow.
The harness can use a subscription, an API key or another credential. The adapter supplies the account labels and marks active accounts.
A signed-in state means the adapter reports configured credentials. The provider can still reject a request.
If the adapter omits account details, Backmux cannot identify which credential it uses.

After startup, use `/options` to inspect the settings the harness exposes.
For routed sessions, `/model` shows the Backmux provider and model.

## Sign in with a provider key

When an agent requests authentication, choose a method in the picker. You can also open **Sign-in** with **p**.
The selected row shows the client setting, key variable and available links.
Click a site or documentation link, or use the key beside it.
Choose **Find a provider and add an API key** or press **/** to search by name or variable. Press **Enter** to add a missing key.
Type or paste it into the masked field and press **Enter** to save it in the encrypted vault and check the connection.
To replace a saved key, press **k**, enter the replacement and confirm with **y**.
Replacement affects every client using that entry. **Esc** cancels before saving.

**Saved** means the picker found a matching credential. Press **t** to check it with the selected agent
or **T** to check the listed saved keys. Each check passes one credential to the selected adapter.
**Ready** means it opened an ACP session with the selected configuration. The check sends no model prompt.
Ready entries appear first. Press **Enter** to start. The upstream service can still reject a request.
Press **i** for the key inventory. Longer keys show their final five characters.
Unknown vault names stay hidden. A prefix mismatch prompts replacement.

## Select a proxy provider

1. Select an installed agent in `/agent list`. Press **g** or **Tab** to browse proxy providers.
2. Search with **/**. Providers with saved keys appear first. Press **k** to add or replace a key.
3. Press **Enter** on the provider to see models. Press **t** to filter for tool support or **s** to sort by input price.
4. Select a model and press **Enter**. Review the agent, provider, credential and project directory.
5. Press **i** to prepare missing dependencies for an approved package.
6. Press **t** to run a simulated test or **o** to start a simulated session.

Backmux checks Models.dev when you open Proxy providers and the last successful download is at least 24 hours old.
Press **r** to refresh immediately. The heading shows the catalog age and the number of compatible entries.
If the update fails, Backmux keeps the previous catalog and marks stale data.
Without a cached catalog, only built-in and configured endpoints remain available.
Review the URL and key variable before confirming a live route. A change to either requires new approval.
See [provider sources and verification](provider-sources.md) for compatibility rules and source dates.

A live test can spend account credit. Press b to edit its USD budget. Press l to review the test and y to start.
Backmux sends several prompts. The test asks the agent to read and edit files in a disposable project.
Press Esc during the test to cancel it. Requests already sent to the provider can incur charges.

A live conversation has no test budget. Press Enter on the review screen and y to connect.
If Claude Code reports that its Auto classifier is unavailable, open `/mode` and select Manual.
Review each permission request. The isolated Claude Code evaluation selects Manual when the adapter offers that mode.

To compare another agent, reopen `/agent list`, select it and press c.
Backmux remembers the model and credential reference. Switching can stop a broker if this interface owns its last connection.
Press h for session history. A routed session uses a temporary home. Native history may be unavailable after the broker exits.

Press v for the latest live results. Press t in the matrix to switch between live and simulated results.
A dash means no observation. Enter opens connection review. Press u for recent usage.
Catalog capabilities describe provider claims. Only a test result records what an adapter did.

## Configure another endpoint

Press p in the selector and a in the provider list. Enter an ID, the API base URL and an optional vault name.
Only configure a service you trust with the selected credential and conversation.
The gateway allows HTTPS and loopback HTTP. Generic endpoints use Chat Completions by default.
The CLI also accepts `--responses` and `--messages` for endpoints that support those protocols.

```sh
backmux provider list
backmux provider add local --base-url http://127.0.0.1:11434/v1
backmux models --provider venice --tools --sort price
backmux models --provider openrouter --refresh
backmux acp test --all --offline
```

The following live test can spend credit. The budget covers all adapters in this command.

```sh
backmux acp test claude-acp codex-acp --live --provider venice \
  --model deepseek-v4-1-flash-uncensored --budget 1
```

The gateway reserves estimated input and output cost before sending a budgeted request.
It counts serialized bytes plus 4,096 as input tokens and caps the requested output at 1,024 tokens.
Unused reservations remain unavailable for the rest of the run.
This estimate can stop a run early. Provider billing can differ. Unknown prices prevent budgeted tests.
The evaluation also limits each adapter to 18 inference requests. Each adapter produces a separate JSON line.

## Internal bmux API

Run `backmux bmux` to list local operations.
To inspect a method, run `backmux bmux bmux.help '{"method":"bmux.sessions.changes"}'`.
Check `inputSchema` for accepted fields and `example` for their JSON syntax.
Pass a single JSON object after the operation name. Backmux rejects unknown fields before starting the operation.

Each CLI invocation opens a new client.
In the native interface, `/bmux` keeps one client until you exit.
Attaching through that client can transfer control away from the visible agent session.
Use `/bmux bmux.help '{"method":"bmux.sessions.changes"}'` to see the arguments in the interface.

Use `backmux bmux remote.list` to read saved machines without connecting.
Run `/bmux remote.check '{"machine":"lab"}'` in the interface to execute the saved command.
The interface shows each saved machine with its cached system details, link state and command. It summarizes checks and links. Esc requests cancellation while the operation runs.
After a link is saved, cancelling the wait leaves the link enabled. Use `remote.unlink` to disable it.
The CLI returns the complete [machine result](mcp.md#select-a-machine), including the operation status.
Use `remote.add`, `remote.color`, `remote.rename` and `remote.rm` to edit machine settings.

For session methods, the CLI and interface also accept the `action` name shown by `bmux.help`.
For example, `agent.events` and `bmux.sessions.events` read the same log.
The CLI returns complete events as JSON.
For the next page, pass `next.action` and the JSON object in `next.arguments`.
The interface summarizes each event and shows a cursor.
Use `/bmux next` when a session, history, task or process log page offers that command.
For example, `/bmux logs.search '{"target":"build","limit":10}'` shows retained output with line IDs.
The next page keeps the resolved process ID across renames. To read only the current execution, pass the execution object as `target`.
Use Esc to cancel a running log search.
The native client keeps the page arguments until the next local API request.

In Rust, `api::Application::new(store)` opens a trusted local application.
The existing `bmux::api::Host` name refers to that same type.
Use `call` for the CLI result shape or `dispatch` for a structured reply.
Session and machine operations return the underlying action status and data in both forms.
The command clients enable the remote verb through `Application::with_local_commands`.
An embedding application must select its own verbs when opening the application.
The local command parser limits remote operations to the eight machine methods above.
The typed `Snapshot::query` supports agent and model searches without network access.

| Operations under `bmux.` | Arguments and effect |
| --- | --- |
| `agents.list`, `agents.inspect` | Optional `search` for list. Inspect requires `id` and includes installed provider settings and proxy support. |
| `agents.install`, `agents.prepare` | Install by `id`. Review any confirmation request before setting `confirmed`. Prepare downloads approved package dependencies on Linux. |
| `providers.list`, `providers.inspect`, `providers.configure` | List accepts `refresh` and `details` for source, age and warnings. Inspect by `provider`. Configure takes an `endpoint` with `id`, `name`, `base` and optional `credential`, `responses`, `messages`. |
| `providers.test` | Send a billable direct check to a `provider` and `model` with `confirmed`. For a Models.dev entry, include the inspected `base` URL. |
| `models.list`, `models.refresh`, `models.inspect` | Supply `provider`. Filter with `search`, `tools` and `sort` set to `price`. Inspect requires `model`. |
| `credentials.list` | List vault names and masked previews. |
| `connections.list`, `connections.inspect` | Read saved route records, newest first. Inspect requires the exact `broker` ID. The saved broker ID must match the file name. |
| `connections.create`, `compatibility.test` | Supply agent `id` and `route`. Live requests require `confirmed`. Create accepts `directory`. Live tests require `route.budget`. |
| `compatibility.list`, `usage.list`, `usage.summary` | Read results, usage records or live token totals and known USD estimates. The lists accept `offset` and `limit`. |
| `sessions.list`, `sessions.inspect`, `sessions.attach`, `sessions.load` | List live brokers or supply `broker`. Load also requires `session`. |
| `sessions.history`, `sessions.events`, `sessions.changes` | List recorded sessions by `broker`. Pass a returned `reference` to select an earlier session. For text hunks, pass `diff` to `sessions.changes`. |
| `sessions.discover`, `sessions.options`, `sessions.configure` | List sessions reported by the harness, read options or request a change with `key` and `value`. |
| `sessions.prompt`, `sessions.steer`, `sessions.cancel` | Supply `broker`. Prompt and steer require `text`. Check the broker's capabilities before steering or cancelling one activity. |
| `sessions.clear`, `sessions.close`, `sessions.release` | Start a new conversation, close the session or release this client attachment. |

### Example with simulated inference

Run these commands with the Codex adapter installed. Substitute the returned broker ID for BROKER.
A broker can take time to initialize. Inspect the broker before sending work.

```sh
backmux bmux bmux.agents.inspect '{"id":"codex-acp"}'
backmux bmux bmux.connections.create '{"id":"codex-acp","route":{"provider":"venice","model":"offline-test","offline":true}}'
backmux bmux bmux.sessions.inspect '{"broker":"BROKER"}'
backmux bmux bmux.sessions.prompt '{"broker":"BROKER","text":"Hello"}'
backmux bmux bmux.sessions.events '{"broker":"BROKER","limit":80}'
backmux bmux bmux.sessions.close '{"broker":"BROKER"}'
backmux end BROKER
```

Creation returns `broker`, `execution`, `pid`, `system_store` and `records_exit`.
Use `broker` to identify the process. Use `sessions.attach` to take control and obtain the harness session ID.
Saved connections expose the broker ID as `broker` and retain `session` as a compatibility alias.
Use the session ID from attachment for session operations.
A completed prompt returns `status` equal to `ok` and a stop reason in `data.result.stopReason`.
An event page includes `cursor` and `data.events`. Each event carries a direction and an ACP message.
Use `session/update` events for text and tool activity. A prompt call waits for completion.
Use separate workers for concurrent calls. The interactive interface runs tests on a worker and signals cancellation through a pipe.
The API currently has no general job scheduler. See [MCP operations](mcp.md) for asynchronous agent actions.

## Gateway lifecycle

The Rust ACP broker owns a Unix listener for each routed session.
A local relay exposes a loopback address and a random session credential.
The broker reads the upstream key from the vault. Route records store vault names.

The gateway replaces the model ID and forwards Chat Completions.
It forwards Responses and Messages when configured. Otherwise it converts requests to Chat Completions.
Gemini requests use that conversion. Translated streams deliver text incrementally and assemble tool arguments before emitting completed calls.
Hosted tools, hidden reasoning and continuation IDs do not translate across all protocols.
The gateway rejects translated Responses requests that reference a previous response ID.

Provider definitions, model catalogs, preferences, route records, usage and compatibility results live under the state directory in `inference/`.
Catalog requests reuse entries for 24 hours. A failed refresh retains the preceding catalog for the same base URL.
Closing a broker drops its listener. A saved route record does not restart an agent.
Registry evaluation requires Linux, Bubblewrap (`bwrap`) and the adapter runtimes. See [compatibility results](acp-compatibility.md).
