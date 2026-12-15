# Rust host methods

The application dispatches these calls through bmux::api::Host::call. It takes a method string and an object. The result is a JSON value or a string error. The CLI constructs one host per invocation. A retained host can keep its MCP server and session connections. Question marks mark optional fields.

| Method | Fields | Effect or result |
| --- | --- | --- |
| [bmux.help](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L82) | — | Method and description pairs |
| [bmux.agents.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L83) | search? | Registry entries with availability and route metadata |
| [bmux.agents.inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L84) | id | Agent, harness method and description |
| [bmux.agents.install](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L88) | id, confirmed? | Installed or confirmation required. The installer owns this outcome. |
| [bmux.agents.prepare](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L105) | id | Package preparation and cache state |
| [bmux.providers.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L109) | — | Endpoint definitions |
| [bmux.providers.inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L110) | provider | One endpoint |
| [bmux.providers.configure](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L111) | endpoint | Persisted definition with a credential reference |
| [bmux.providers.test](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L117) | provider, model, confirmed | Direct paid check on a built-in provider |
| [bmux.models.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L118) | provider, tools?, search?, sort? | Models and warning. A cache miss can contact the provider. |
| [bmux.models.refresh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L120) | provider, tools?, search?, sort? | Forced fetch with cached fallback and warning |
| [bmux.models.inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L119) | provider, model | Selected catalog row |
| [bmux.credentials.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L153) | — | Vault names and previews |
| [bmux.connections.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L155) | — | Stored route records, including stopped brokers |
| [bmux.connections.inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L155) | broker | Connection whose session field matches the broker |
| [bmux.connections.create](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L172) | id, route, directory?, confirmed if live | UI launcher starts an ACP broker and returns its ID |
| [bmux.compatibility.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L154) | — | Stored evaluation rows |
| [bmux.compatibility.test](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L172) | id, route, confirmed if live | Adapter test with a temporary project. A live test needs a budget. |
| [bmux.usage.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L204) | — | Stored usage rows |
| [bmux.usage.summary](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L205) | — | Live input, output, known USD and unpriced count |
| [bmux.sessions.list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | machine? | Synchronous MCP local_call → agent.list |
| [bmux.sessions.inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker | Synchronous MCP local_call → agent.status |
| [bmux.sessions.attach](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker | Synchronous MCP local_call → agent.attach |
| [bmux.sessions.load](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker, session | Synchronous MCP local_call → agent.resume |
| [bmux.sessions.prompt](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker, text | Synchronous MCP local_call → agent.prompt |
| [bmux.sessions.events](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker, cursor?, limit? | Synchronous MCP local_call → agent.events |
| [bmux.sessions.cancel](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker | Synchronous MCP local_call → agent.cancel |
| [bmux.sessions.close](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs#L224) | broker | Synchronous MCP local_call → agent.close |

See [Route](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/gateway/mod.rs#L24) for provider, model, credential, offline and budget. See [Endpoint](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/providers.rs#L75) for id, name, base, credential, responses and messages. The host checks individual arguments in each branch. Its catalog provides descriptions. [MCP action schemas](Action-routes.md) define the session argument constraints.
