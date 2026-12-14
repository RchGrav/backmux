# Backmux architecture research

**14 December 2026 · Source investigation and design proposals**

Backmux can preserve a program, its history and its presentation independently. This is the foundation for persistent scripting. The central engineering question is which component can answer a request and later prove what happened.

**Start with [C](C-Internal-API.md) and [D](D-API-design.md) for implementation planning.** The investigation classified 107 of 120 typed MCP actions as command-dependent on normal local paths. A second observation matters just as much. A restored script can find the original process ID and still read another run's result. [F](F-Python.md#counterexample-and-refinement) reproduces that case.

## Revisions examined

| Source | Revision | Scope |
| --- | --- | --- |
| [Backmux dev](https://github.com/RchGrav/backmux/tree/a9ad0ecb7763c12929b533cb0896361d9ef762af) | [a9ad0ecb7763c12929b533cb0896361d9ef762af](https://github.com/RchGrav/backmux/commit/a9ad0ecb7763c12929b533cb0896361d9ef762af) | Research base. Dev still pointed here at the closing check. |
| [libth](https://github.com/RchGrav/libth/tree/5a5a774c3414731e7072b08f5d5144b487bdb73c) | [5a5a774c3414731e7072b08f5d5144b487bdb73c](https://github.com/RchGrav/libth/commit/5a5a774c3414731e7072b08f5d5144b487bdb73c) | Gitlink at `crates/libth` and observed main tip. No later branch head was visible. |
| [Monty 1.7.0](https://crates.io/crates/monty/1.7.0) | [46a2daa8a6273216bd3969d23576bfcfa998b460](https://github.com/pydantic/monty/tree/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty) | External feasibility experiments and crate source |

The branch contains research documentation only. Source links use fixed revisions. [Evidence](Evidence.md) records observations, checks, unresolved tests and how to reconcile a new development revision.

## Reading paths

| Document | Purpose and relationship |
| --- | --- |
| [A · System architecture](A-System-architecture.md) | Follow launch, privilege, run evidence, brokers, the Rust loop, layout restoration and remote presentation. Continue with the two technical studies below. |
| [B · Architectural contributions](B-Contributions.md) | Identify mechanisms worth preserving. Includes an exit-tracking experiment that explains a Docker compatibility decision. |
| [C · Internal API inventory](C-Internal-API.md) | Trace command, tool, host, protocol and language boundaries. Use the indexes below for individual call sites. |
| [D · API cohesion and consolidation](D-API-design.md) | Proposed identities, service boundaries, typed inputs, partial outcomes and event semantics derived from C. |
| [E · Agent context and progressive discovery](E-Discovery.md) | Compare observed help and tool responses, follow current workflows and design shared discovery metadata. |
| [F · Python integration readiness](F-Python.md) | Separate tested Monty recovery mechanics from illustrative Python objects and proposed persistent state. |
| [G · Architecture and documentation gaps](G-Gaps.md) | Reconcile implementation, intent and uneven API coverage. Includes C and Rust ownership decisions and a documentation structure. |
| [H · Implementation roadmap](H-Roadmap.md) | Order the work by dependencies, affected owners and verification tasks. Separate foundational work from optional extensions. |

## Technical studies and evidence

- [Agents, inference and execution protection](Agents-inference.md) traces agent discovery, persistent sessions, collaboration, file changes and the full model request and response path.
- [Terminal history](Terminal-history.md) traces production and experimental codecs, pre-compression measurements, exact search, scrolling, remote reconstruction and prospective live transport.
- [Evidence ledger](Evidence.md) relates source, history, tests and revised conclusions. The local shell selections yielded 59 passes and 12 failures. The core Rust run had 80 failures. Read its limitations before relying on platform-dependent claims.
- [Repository map](Repository-map.md) locates the implementation, dependencies, tests and specifications by directory.

## Callable inventory

| Index | How to use it |
| --- | --- |
| [Command routes](Command-routes.md) | 54 C specification entries, compiled argument forms, 40 direct MCP tools, 25 forwardable verbs and additional Rust or private dispatch |
| [Action routes](Action-routes.md) | 120 typed MCP actions with field lists, schema links, first successful discovery level and implementation path |
| [Host methods](Host-methods.md) | 27 Rust host catalog methods plus `bmux.help`, their arguments and outcomes |
| [Native symbols](Symbols-native.tsv) | 897 C definitions outside the console directory |
| [Console symbols](Symbols-console.tsv) | 792 C definitions in the console directory |
| [Rust symbols](Symbols-rust.tsv) | 1,446 application and core definitions with public, restricted or ABI visibility |
| [libth symbols](Symbols-libth.tsv) | 631 library definitions relative to the independent libth repository |

The tab-separated indexes contain source path, line, symbol, visibility, signature and a matching header where identified. Search a symbol from C, then open the matching revision above. These counts describe source definitions. [C](C-Internal-API.md#use-the-inventory) explains exclusions and why visibility alone cannot establish reachability.

## Evidence conventions

**Observed** means a check ran here. **Source trace** means the implementation establishes the path, with runtime limits recorded separately. **Intent** describes a document, comment or test expectation. **Inference** is an architectural interpretation. **Proposal** covers unimplemented design and illustrative interfaces. Earlier research commits preserve intermediate findings. The documents at this branch tip include later corrections.
