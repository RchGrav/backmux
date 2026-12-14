# Backmux architecture research

This investigation follows work from a caller to the component that can observe completion. The central question is which operations an embedded interpreter could use directly.

## Source baseline

| Repository | Revision examined | Selection |
| --- | --- | --- |
| Backmux | [a9ad0ecb7763c12929b533cb0896361d9ef762af](https://github.com/RchGrav/backmux/commit/a9ad0ecb7763c12929b533cb0896361d9ef762af) | dev at the start of the investigation |
| libth | [5a5a774c3414731e7072b08f5d5144b487bdb73c](https://github.com/RchGrav/libth/commit/5a5a774c3414731e7072b08f5d5144b487bdb73c) | Git entry at crates/libth and the observed main tip |

The [evidence ledger](Evidence.md) records investigation passes, source locations and unresolved questions. The [repository map](Repository-map.md) separates build inputs from architecture and test material. This branch carries research only. Implementation statements refer to the pinned sources. Recommendations describe prospective work.

## Operation inventory

[C · Internal API inventory](C-Internal-API.md) connects the [command table](Command-routes.md), [MCP actions](Action-routes.md), [host methods](Host-methods.md) and four symbol indexes. It distinguishes command reuse from direct service calls.
