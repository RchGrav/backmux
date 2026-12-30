# Backmux follow-up decisions and ticket package

**29 December 2026 · Proposed response to #187**

Use this as an addendum to the team's local audit and [progressive search work](https://github.com/RchGrav/backmux/blob/81c2d08a5edd50d6fcb64ad28559f74aa698624a/docs/search/progressive-v1/README.md). The 25 labels below identify proposed ticket bodies. Backmux Todo assigns the actual ticket IDs.

## Coordinator prompt

```text
Continue from the integrated #187 builds. Read https://github.com/RchGrav/backmux/blob/feature/progressive-search-spec/docs/proposals/backmux-next/README.md and the linked workstream files. Use Backmux Todo to post the decisions on the originating proposals and create linked follow-ups for the remaining work. Reuse matching open tickets. Preserve completed work and credit prior evidence. Return actual IDs, owners, dependencies, the revisions tested and remaining gaps.

Start T1 with E3 and E5 so timing is shared from the outset. In parallel reproduce the headless LAN demo, report current persona and quota telemetry, and implement the three Resize mode choices in R4–R6. Native keeps existing sizing. Bottom-left pinning supports right-button drag panning. Behavioral resize recovers and wraps indented logical text from spatial frames while keeping the header and chat pinned and right-clipped. Both fixed-grid modes share Auto, Zoomed size and Custom. Support global, profile and on-demand selection. Use the configured providers and match model effort to the work. Keep independent tasks moving. The GitHub branch holds the brief. Implement against the team's current integration revisions.
```

## Answers for the team

| Question | Recommended decision |
|---|---|
| 1. Unify the physics systems and input? | **Yes to all four.** Put text fragments on shared particle lanes with optional tethers. Use real impacts and source UVs for fracture, retire torn topology consistently, and expose PointerField to plans. Include item 9 on retained binding and surface masks. |
| 2. Accelerate the airborne tail? | **Keep the authored fall speed.** Stop new precipitation and let existing matter settle. Optimize work as the active set shrinks. A separate global visibility control can hide effects immediately. |
| 3. Remaining C output and release builds? | **Finish the Rust migration.** Move standalone chat, Record Manager, legacy layout and inline attach to HostOutputSession. Recommend release for production and dev-fast for development. |
| Which [Resize mode](../../glossary.md#resize-mode) choices should ship? | **Native**, **Bottom-left pinning** with right-button drag panning, and **Behavioral resize**. Set the mode for all windows, in a profile or on demand. Native leaves fixed-grid behavior off globally when selected as the default. |
| How do the two fixed-grid modes select dimensions? | Auto learns the most common large size. Zoomed size uses the layout calculation. Custom takes explicit columns and rows. All three keep the visible layout intact. |
| What happens when a spatial-only agent session is narrowed with Behavioral resize? | **Recover the logical body inside the spatial recording.** Pin the header at the top and chat box at the bottom. Clip both at the viewport's right edge. Reflow all body text with its indentation at the available width. Keep the application's grid intact. |
| What owns time? | **One session timeline, separate streams.** Terminal state remains authoritative. Behavioral recording is opt-in. Keep exact event times and committed order. Independent simulation, encoding and display threads follow that timeline. |
| How should remote access feel? | **Guided or Advanced.** The demo must work entirely from the Server window and desktop. Show the real connection endpoint and the actual cause if setup fails. Offer direct HTTPS MCP and a private outbound tunnel. |
| How should agents be assigned? | **Use available capacity intelligently now.** Preserve persona continuity, attribute outcomes to the actual model and effort, and measure consumption separately from context occupancy. |

## Ticket bodies

| Workstream | Scope | Coordination |
|---|---|---|
| [T1–T3 · Behavioral transport](TIMING.md) | Monotonic time, ordered inputs, sparse sidecar, live sync, recovery and replay | T1 defines event time with E3. T2 consumes the mapping. T3 verifies both. [Reference vectors](timing-vectors.json) |
| [E1–E6 · Engine and host](ENGINE.md) | Shared primitives, interaction, retained compositor, Rust output, weather and production performance | E1 and E2 share contact data. E4 owns surface identity with E3 and R4. E5 and E6 measure before and after. |
| [A1–A5 and M1–M2 · Access](ACCESS.md) | Server TUI, listener truth, pairing, Internet, Windows and ChatGPT Todo integration | A1 and A2 share configuration and runtime status. M1 can start independently. M2 can exercise private stdio before public exposure. |
| [P1–P3 · Agent performance](AGENT-PERFORMANCE.md) | Persona and award trace, rolling burn, provider-aware routing | Start the inventory and measurements now. Update routing with evidence as it arrives. |
| [R1–R6 · Pane resizing and scroll regions](REGIONS.md) | Native resizing, fixed-grid panning and indentation-aware logical reflow inside spatial recordings. | R6 selects the mode and sets initial geometry. R1/R2 establish correspondence. R5 supplies R4. R3 uses the source map. [Fixture](spatial-reflow.json) |

## Evidence and priority

The supplied #187 report identifies Backmux `37897ed9`, FluiTTY `623b4d8f` and libth `6ba54b77`. Source links in this package provide historical inspection points. Use the local build and current status document for verification. Verify process versions because older holders can outlive an install.

Address the potential live clock discrepancy and the headless demo early. The reported paced blizzard CPU increase matters even with improved uncapped throughput. Test actual shipping scenes and input while preserving output quality. Use the team's existing ticket workflow and record what was observed, including unverified paths. Keep the [original A–F search tickets](https://github.com/RchGrav/backmux/blob/81c2d08a5edd50d6fcb64ad28559f74aa698624a/docs/search/progressive-v1/TICKETS.md) separate from these additions.
