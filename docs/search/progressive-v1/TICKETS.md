# Backmux Todo prompts for progressive search

Paste the coordinator prompt into the orchestrated session. The other blocks are reusable ticket bodies. A–F are planning labels. Use the IDs returned by Backmux Todo for actual links. The [implementation contract](https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md) and [browser probe](https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/search-probe.cjs) are pinned to the same source snapshot.

## Coordinator

```text
Use Backmux Todo to coordinate progressive search across Backmux and libth. Read https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md and https://github.com/RchGrav/backmux/blob/feature/progressive-search-spec/docs/search/progressive-v1/TICKETS.md. Create or reuse one epic and assign the six ticket bodies A–F from TICKETS.md. Record the actual IDs, dependencies and owners. Work from the current integration revisions. Use the linked branch for requirements and fixtures only.

Run independent work in parallel. Agree on occurrence identity, coverage and nearest-ready semantics first. A owns libth Rust, B the native clients, C the browser players, D the agent and remote adapters, E integration tests and evidence. F owns the independent review. Coordinate shared interface edits through their owner. Have each ticket report its tests, case IDs, revisions and remaining gaps. Integrate changes in the project workflow and demonstrate the first correct result before discovery completes.
```

## A · libth search and occurrence tracking

```text
Implement sections 2–5 of https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Search outward from the current position using Pinot’s indexes and independent directional work. Preserve exact logical versions, spatial visibility intervals and intra-beat ordering. Keep grouping and FNV exclusions separate from exact matching. Forward compact candidate references, reuse retained prefix differences on backspace and reclaim expendable early stages. Publish a confirmed nearest occurrence and coverage independently of scan completion. Own the shared Rust and C interface changes. Demonstrate T02, T03 and T05–T09 with delayed workers and read-order traces.
```

## B · Native terminal and plain log viewer

```text
Implement sections 1, 2 and 4 of https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Make frame jumping the default in a recorded terminal. Preserve line mode and the existing raw log viewer. Pin the occurrence, physical row, wrap and click mapping as results arrive. Keep explicit follow and manual navigation. Make pending Enter resolve at the first confirmed result. Exercise T01–T04, T08, T09 and T12 in the native clients. Report the displayed row after every batch, including completion.
```

## C · Live web and exported HTML

```text
Implement frame search from sections 2–5 of https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Run the sibling search-probe.cjs against the current libth checkout. Repair live and offline discovery, exact row lifetimes, the first-frame jump, empty early batches and selection drift. Keep spinner grouping while retaining exact prior values. Present confirmed matches in place and shade only searched misses. Preserve loop, copy, highlights and live return. Verify T02, T03 and T05–T09 plus T12 using both actual players. Include ordered seeks and evidence from the rendered UI.
```

## D · Agent access and remote continuity

```text
Implement sections 1 and 6 of https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Preserve plain logs, shimless tracking, pipe input, PTY and remote launch options. Extend the existing interactive recording handles so people and agents resolve the same confirmed occurrence during discovery. Keep existing cursors, exclusions, bookmarks, masking and line clients. Query retained data at its owner and preserve coverage and identity through disconnect, catch-up and overlap. Exercise T01, T09 and T10. Reconstruct a partial-result hit while the human viewer stays put. Document the operation fields and supported deployment paths.
```

## E · Cross-client regression and performance evidence

```text
Build shared, reproducible acceptance fixtures for T01–T12 in https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Reproduce failures on the current product first. Compare each player and the agent API against an exhaustive reference on small fixtures. Record actual intermediate screen positions, seeks, matches, coverage, copied text and source reads under reordered completions. Measure cold and warm first-correct-result latency separately from total completion, CPU and peak memory. Maintain the evidence table and user guide. Coordinate fixture coverage with A–D to avoid duplicate suites.
```

## F · Independent product review

```text
Review the integrated revisions against https://github.com/RchGrav/backmux/blob/e71c43237f11fe844792a79abd5a668e948511b3/docs/search/progressive-v1/README.md

Replay T01–T12 using the shipping entry points. Try to break anchor stability with slow input, rapid edits, backspace through evicted prefixes, late history and remote reconnects. Check exact timer membership, silent intervals and a repeated same-time operation. Compare agent reconstruction with the user’s historical screen. Inspect first-publication traces as well as final pages. Report reproducible defects on the owning tickets and list unverified paths explicitly.
```
