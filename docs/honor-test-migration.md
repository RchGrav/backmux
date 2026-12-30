# Honor review test migration inventory (#225)

The user explicitly replaced the #133/#160 perk and spending economy, retained
free renaming, and required an inventory of replaced assertions. This document
covers `personas/tests.rs` and the deleted `personas/awards.rs` test. Related
inventories cover [surfaces and hardening](honor-surface-test-migration.md),
[peer synchronization](honor-sync-test-migration.md),
[lifecycle, lottery, and help](honor-lifecycle-test-migration.md), and
[Todo review integration](honor-todo-test-migration.md).

## Project isolation and global accomplishments

The first `personas/tests.rs` test retains the return-identity assertions,
accomplishment count and exact summary, absence of another project's notes,
absence of notes outside a project, and current-project note count/content.

Replaced assertions:

- Manual-award balance `20`, lifetime earned `20`, and immediate Eligible status
  are replaced by a formal score-5 review and successful eligible return.
- Post-return balance `10` and lifetime earnings `20` become total coins `26`
  and verified returns `0`. A launch neither spends coins nor grants experience.
- Help-card balance `10` and lifetime earnings `20` become total coins `26` and
  rating `26.0`, with unchanged project isolation and global accomplishment.

## Shared-thread identity and consolidation

The second test retains shared-thread identity equality, a sibling not counting
as a new return, consolidated source status, default leaderboard exclusion,
`--all` provenance inclusion, and one resulting accomplishment.

Retired transfer assertions, with no corresponding transfer implementation:

- Transferred heat `15`; sender balance `10`, unchanged heat `30`, and gifts sent
  `10`; recipient balance `10`, lifetime earned `0`, gifts received `10`, heat
  `15`, and Eligible status. These are replaced by structured rejection of
  transfer/gift actions in the surface and synchronization suites.

Consolidation assertions:

- Source balance `0` becomes source total coins `0`.
- Destination balance `20` becomes total coins `26` and evaluated tickets `1`
  from canonical review replay.
- Merged heat `max(30,15)=30` is retired; heat no longer affects return selection.
- The accomplishment count and `earned_by_persona_id == source` assertions are
  preserved. Canonical source lookup is additionally asserted. Immutable review
  evidence retains original attribution while consolidation projects roots.

## Guardrails and free identity

The third test retains absent-store no-creation and the chosen display-name
assertion. Replacements are explicit:

- Direct self-award rejection becomes transitive formal-review authority
  rejection. Empty accomplishment rejection becomes a score-5 review with an
  empty justification being rejected.
- A manual 100-coin integrity award and `supervisor_commendations == 1` become a
  verified score-5 review, total coins `26`, and last review score `5`.
- Rename balance `85` and lifetime earnings `100` become immutable persona ID
  and unchanged total coins `0`, proving the retained rename is free.
- Purchased cyan color `51`, balance `75`, and presence of `colors.tsv` are
  retired. The replacement asserts `colors.tsv` is absent.
- Independent-project balance `25`, lifetime earnings `100`, generated
  `MANIFEST.json`, `allow_git_push == false`, and `allow_vault_secrets == false`
  are retired with that entire purchased-project facility. Rejection of the
  retired action is covered by surface/sync tests; no replacement project is
  provisioned.

A new fourth test checks consolidated historical implementer conflicts, valid
independent reviewer assignment, and rejection without a scoped assignment.

## Deleted arbitrary-award test

`awards.rs::tests::award_auto_seeds_valid_worker_alias_and_rejects_invalid_or_self`
was removed with the arbitrary award implementation. Its assertions were:

- Unknown explicit persona ID and raw process ID cannot receive a manual award.
- An unseeded self-awarding alias is rejected and is not created.
- A named recipient is automatically created, retains the requested name,
  receives balance `30` and lifetime earnings `30`, increments completed tickets
  to `1`, and becomes Eligible.

The new contract rejects `persona.award` entirely, including arbitrary legacy
arguments, and requires a resolved builder for formal Todo review. A review
cannot create a builder implicitly. Completion credit requires accepted Done;
review alone no longer increments completed tickets. Exact deprecation,
no-ledger-creation, missing-builder, authority, review, and accepted-completion
checks are recorded in the linked lane inventories and corresponding new tests.

## Terminal help assertions

The reader test's stale `Your Agent ID: Sleek Carbon (sleek_carbon)` expectation
now checks the implemented `Hello, Sleek Carbon (sleek_carbon)` greeting. Parent,
reply, identity, workflow, and length assertions remain. The commands/agents
source check addresses `help personas`; `help agents` remains the task index.
`agents --help` checks the actual command reference, resolving the previous
ambiguous topic collision without dropping source/text comparisons. C adapter
changes only topic mapping and stale usage metadata; behavior stays Rust-owned.

The full help-source comparison also exposed pre-existing overlong MCP and Web
reference lines. They are reflowed in the source; exact source/rendered equality
and the 80-column checks remain intact.

The help fixture now recognizes `{id}` and `{persona_id}` as the renderer
already does, retaining exact static-text comparisons while separately testing
resolved identity output inside a managed persona.

The command index now includes the previously missing `agents` command and
its matching concise purpose. The index-discoverability assertion is unchanged.
