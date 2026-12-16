# Web interface and remote agents

This proposal follows the [native Agents panel](agents-panel-spec.md) in priority.
It describes future work. Backmux v0.6.4 does not provide this interface.

## Connect a remote agent

The first implementation connects one remote process. Machine enrollment can follow later.
The operator enables an HTTPS listener and forwards its port to the machine running Backmux.
The remote machine needs outbound access to that address.

1. Start the agent over Secure Shell (SSH). Start a remote broker that can survive the SSH connection closing.
2. Give the remote broker the listener address, the process identifier and a new connection key over SSH.
3. If the listener is enabled, have the remote broker connect to it over a secure WebSocket.
4. Authenticate both ends. Match the key to the expected process and execution.
5. Verify a round trip over the independent connection before reporting that SSH can close.
6. If any check fails, keep SSH open. Explain which step failed and allow the operator to continue over SSH.

The current [agent launcher](../crates/backmux-core/src/acp/server_spawn.rs) uses pipes for the agent connection.
The remote broker must own those pipes and the terminal independently of the SSH client.
An SSH tunnel that closes with the client cannot provide the independent connection.

### Identity and lifetime

Generate a unique random 256-bit identifier for each process and a separate one for each enrolled machine.
Keep existing short process identifiers for local commands. Identifiers are public and confer no access.
Generate an independent key for each remote process. Limit each key to one execution.
Reject credentials from a previous execution, even when a name or process record survives a restart.

Closing the local program leaves the remote agent running. Keep the association across local restarts until revoked.
On connection loss, show the agent as disconnected. Retry on network availability and after failed remote connections with bounded exponential backoff and jitter.
Use a five-minute maximum delay initially. An established idle connection waits for events.

Keep messages and recording data until the receiver acknowledges them, subject to an explicit storage limit.
Resume from the last acknowledged position. Deduplicate repeated messages and chunks.
Report any gap when storage fills. Reattaching the terminal must preserve the running program.

The authorized operator can send an explicit end request over HTTPS.
Report the confirmed exit status and revoke the key when the execution ends.
If the reply is lost, show the result as unknown until reconciled.
Closing a viewer, losing the connection or cancelling a task leaves the agent running.

## Separate the protocols

| Operation | Proposed transport and behavior |
| --- | --- |
| Send chat messages and follow tasks | Expose the Agent2Agent (A2A) HTTP binding to authorized clients. |
| Communicate with a local harness | Keep the Agent Client Protocol (ACP) between the broker and the harness. |
| Connect the remote broker | Use a versioned Backmux WebSocket protocol for the outbound connection. |
| Attach a terminal | Carry binary libth packets in a dedicated stream. Authorize viewing, input and resizing separately. |
| Return recordings | Transfer numbered chunks with acknowledgments, integrity checks and resumable offsets. |
| Administer Backmux | Require separate administrator access for process control, enrollment and revocation. |

Use independent queues and limits for control, messages, terminal updates and recordings.
A recording transfer must leave capacity for chat and control. Resynchronize a slow terminal viewer from a fresh snapshot.

### A2A interoperability

Follow the [A2A 1.0.1 specification](https://a2a-protocol.org/v1.0.1/specification/).
Advertise the HTTP and JSON binding in the Agent Card at `/.well-known/agent-card.json`.
Send `A2A-Version: 1.0`. Resolve the paths below against the advertised service address.

| Operation | Request |
| --- | --- |
| Send a message | `POST /message:send` |
| Stream a response | `POST /message:stream` |
| Read task state | `GET /tasks/{id}` |
| Subscribe to an active task | `POST /tasks/{id}:subscribe` |
| Cancel a task | `POST /tasks/{id}:cancel` |

Use server-sent events for HTTP streaming. Read current task state after reconnecting.
Subscribe again when the task remains active. Advertise push notifications only if webhook delivery is implemented.
Backmux must handle replay and deduplication for its own connection.
Document any WebSocket mapping as a [custom binding](https://a2a-protocol.org/latest/topics/custom-protocol-bindings/).

### Terminal and playback

Use the [libth stream format](../crates/libth/src/rec/stream/wire.rs) with the `THSTRM06` signature.
Send a snapshot, required glyph definitions and subsequent changes as binary packets.
Give one authorized controller ownership of terminal input and size changes.
Scale a viewer's display locally so opening a browser cannot resize the operator's terminal.

Provide an authenticated recording library with session search, matching timestamps and playback in the existing HTML player.
Selecting a match should seek to that point. Check recording access before returning search results or content.

## Share one terminal during a call

Sharing is a separate, temporary grant for a person. The proposed shortcut is `Ctrl-Space H`.
The operator should check the visible terminal for sensitive information before sharing.

1. Invoke the shortcut in the intended pane. Show the process name and a local password prompt.
2. Set a fresh password or generate a phrase that the operator can read over the phone.
3. Display the address and phrase locally. Exclude the prompt and phrase from recordings, logs, URLs and shared frames.
4. Accept only the first viewer who authenticates successfully. Bind the grant atomically to that connection and its source IP address.
5. Erase the password and show a persistent local sharing indicator. Reject additional viewers, including viewers at the same address.
6. Revoke the grant on disconnect, local cancellation, process exit or replacement. Require a new activation and password to reconnect.

Generate two adjective–noun pairs from the existing lists of [256 adjectives](../include/backmux/names/adjectives.h)
and [256 nouns](../include/backmux/names/nouns.h). Draw each word independently with a cryptographic random generator.
Four draws give 32 bits of choice. Never derive the phrase from a process name, identifier or machine key.

Proposed limits are five minutes to join and a 15-minute address block after five failed attempts.
Limit total attempts per invitation as well. Failed attempts cannot reserve the invitation.
Use the connection address unless an explicitly trusted proxy supplies the verified address.
Validate the browser origin and permissions for every operation.

A viewer receives the current screen and subsequent visible changes only.
The [libth bootstrap](../crates/libth/src/rec/stream/host.rs) can contain an earlier keyframe.
Start a fresh view from the visible frame and include only the glyphs that view requires.
Exclude earlier chunks, scrollback, hidden input, recording search, clipboard operations, terminal control, chat and administration.

## Package and verify

Keep the listener opt-in and ship the browser assets in the executable.
Use the existing Axum and Tokio dependencies with WebSocket support and rustls for Transport Layer Security (TLS).
Measure the stripped size on each target before considering a lower-level Hyper implementation.

Support operator-supplied certificates. For automatic issuance, use the Automatic Certificate Management Environment (ACME).
Evaluate [rustls-acme](https://docs.rs/rustls-acme/0.15.4/src/rustls_acme/acme.rs.html#87-90) for domain names.
For bare IP addresses, verify support for IP identifiers and the required
[short-lived certificate profile](https://letsencrypt.org/2026/01/15/6day-and-ip-general-availability).
Use [instant-acme](https://docs.rs/instant-acme/latest/instant_acme/struct.NewOrder.html) if explicit order settings are needed.
Test renewal, protected key storage, challenge reachability and failure reporting before enabling automatic issuance.

Acceptance tests must cover the following cases.

- Close SSH after handoff and verify chat, terminal attachment, recording transfer and explicit shutdown.
- Interrupt the handoff and verify SSH remains usable. Reject a valid key paired with another execution.
- Restart the local program during a transfer. Verify the same remote execution resumes without duplicate messages or missing bytes.
- Connect two viewers concurrently. Verify only one succeeds and an invalid attempt cannot claim the grant.
- Verify address blocking, invitation expiry, immediate revocation and rejection of a previously accepted password.
- Inspect the received packets for content that preceded the share. Reject input, resize, playback and administration from the viewer.
- Test A2A discovery, streaming, reconnection and cancellation with an independent client.
- Compare native and browser search results and playback positions against the same recording.
