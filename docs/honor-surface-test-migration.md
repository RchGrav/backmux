# Honor surface assertion migration (#225)

The user replaced the #133/#160 spending economy with reviewed, non-spendable
coins and explicitly retained free renaming. These changes replace assertions
that intentionally described the former behavior. Security, lease lifetime,
project isolation, read-only behavior, and terminal width assertions remain.

## Agents and Todo panels

- `agents_panel/tests.rs`: the `PERSONA / TEAM` column and
  `regal_fleet [⚡ iron_guard]` display assertions become the
  `SCORE / TICKETS / RATING / COINS` header, persona name, and
  `5/5 / 1 / 26.0 / 26` assertions, plus explicit absence of `TEAM`.
  The fixture now seeds retained review aggregates instead of minting 55 coins
  and buying a team. Assertions for eligible/retired identities, off-thread
  loading, empty-store no-creation, view navigation, and width limits remain.
- `todo_panel/multiproject_tests.rs`: the successful manual 25-coin award fixture
  becomes a retained review aggregate. The old Economy heading and `25` display
  assertions become the Honor heading, `5/5`, and `26.0` assertions. Persona
  loading and Ops-tab selection assertions remain.

## Native launch and briefing coverage

`personas/tests_economy_complete.rs` retains both tests and their harness,
process-lease, environment, workflow-preview, and project isolation checks.

- The 45-coin award, 20-coin workspace debit, and 10-coin return debit fixture
  becomes a reviewed persona with 26 total coins and a free workspace.
- `Welcome back` and `15 coins (45 lifetime earned...)` become `Hello` and
  `Score: 5/5 · Tickets: 1 · Rating: 26.0 · Total Coins: 26`.
- Final balance `15` and lifetime earnings `45` become unchanged total coins
  `26` and verified returns `0`: launching alone earns no experience.
- The three-line first-incarnation perk welcome becomes a two-line greeting
  with explicit unrated Score/Rating and zero tickets/coins.
- Dossier balance `30` and lifetime earnings `40` become total coins `36`,
  two evaluated tickets, and rating `18.0`.
- The brief dossier and workflow formerly displayed both global accomplishments.
  They now assert the latest global accomplishment and explicit absence of the
  older one, enforcing the requested compact briefing. Full dossier history
  remains available separately. Each retains the positive current-project note
  assertion and negative other-project note assertion.

## Adversarial authorization and lifecycle coverage

`personas/tests_hardening.rs` retains all four tests.

- A transfer with an explicit victim source formerly returned `forbidden`; it
  now returns `deprecated_action`, including otherwise well-formed legacy args.
- The victim color-purchase authorization check becomes a victim free-rename
  check and continues to require `forbidden`.
- Arbitrary `persona.award` formerly returned `forbidden`; it now returns
  `deprecated_action`. The removed direct award-function self-mint check is
  replaced by the retired API assertion and unchanged victim coin/identity
  assertions. No arbitrary minting implementation remains available.
- Victim fixture balance `100` becomes retained reviewed total coins `26`;
  attempted actions must leave that total and consolidation state untouched.
- Closing self-assigned unreviewed work formerly succeeded without `coin_award`;
  it now must fail explicitly and leave total coins zero.
- A supervisor's priority-based Done award of `20` becomes a formal score-4
  review and accepted Done, producing total coins `10` and no legacy
  `coin_award` response. The worker's direct-completion rejection remains.
- Returning after dead-process reclamation formerly reduced balance from `20`
  to `10`; now total coins remain `20` and verified returns remain `0`.
  Failed-launch rollback likewise preserves `20` and an eligible persona.
- The concurrency test formerly minted fifty one-coin awards. It now projects
  fifty distinct score-4 reviews, asserting total coins `500`. Six concurrent
  threads still verify no SQLite busy errors, readable help cards, bounded
  leaderboard results, note writes, and no files from absent-store reads.

## Added surface regressions

- CLI routing for free rename/workspace, operator governance, and retired verbs.
- Signed negative coin display and unrated display.
- Retired actions hidden from discovery while direct calls return
  `deprecated_action`, without creating a ledger.
- Untrusted governance rejection and free rename/workspace identity preservation.
- Exact new-name boundaries for `^[a-z]{1,7}_[a-z]{1,7}$`, including uppercase,
  digit, hyphen, multiple-underscore, whitespace, and overlong-word rejection.
- Web operator authorization, step-up requirements, agent-header fencing, and
  viewer rejection for governance and formal review actions.

## Verification at surface handoff

The two native-launch/briefing tests and all four hardening tests passed after
fixing deprecated schema compatibility and aligning dossier/note project IDs
with help/workflow IDs. All four API surface tests passed. The parent owns the
final full-suite, strict lint/Clippy, build, and terminal verification results.
