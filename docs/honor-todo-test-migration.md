# Todo honor review assertion migration (#225)

The following legacy expectations are intentionally replaced by the user-authorized
review model. Existing supervision, identity, measured-model, attribution, project
isolation, and replication assertions remain enabled.

## `supervisor_gate_tests.rs`

- The human self-assignee `Done` fixture now supplies `unscored: true`; its successful
  state assertion remains. An unscored bypass without human authority is rejected by
  the new honor tests.
- The parent fixture no longer supplies the retired 40-coin bounty. The assertion
  that its remaining pool equals 40 now asserts both retired bounty fields are NULL.
- The source child assertions `coin_bounty == 20` and `bounty_pool_remaining == 20`
  now assert both fields are NULL.
- The same two replicated-child assertions now assert both fields remain NULL.
- The existing worker custom-bounty rejection is retained.

## `tests_issue_186_and_tracks.rs`

- Unauthorized `persona.award` formerly returned `forbidden`; it now returns
  `deprecated_action` for every caller.
- The bound supervisor's `Done` success is retained, with a formal review recorded
  first by the operator.
- The supervisor manual-award success and 25-coin balance assertions are replaced
  by `deprecated_action`.
- The MCP manual-award request formerly had to succeed in the all-success loop;
  that specific response now must contain `deprecated_action`. Every other request
  still must succeed.
- Its resulting leaderboard balance of 30 is replaced by `total_coins == 0` and
  `evaluated_tickets == 0`, proving a retired award cannot mint credit.

## `tests_p1_p3_and_186.rs`

- Manual implementer award success, replay balance of 30, and duplicate-award error
  are replaced by two formal score-5 submissions with distinct revision digests,
  both accepted as evidence but exactly 26 canonical coins in total.
- Manual reviewer integrity-award success and duplicate-award error are replaced
  by the formal-review path; reviewers retain separate contribution rows and do
  not receive a worker coin award.
- Assignment coin-event count changes from two manual awards to one canonical
  builder review. Both implementer and reviewer contribution-count assertions stay.
- Returned balance 20 and lifetime earnings 30 become `total_coins == 26` and zero
  verified returns immediately after relaunch, proving no debit or free experience.
- The generic lottery fixture now scores the second worker and expects that eligible
  worker (`regal_fleet`), rather than the manually paid reviewer (`strict_magma`).
- Color purchase and arbitrary supervision mint setup are removed. Economy success,
  minted 55, sunk 30, circulating 25, immutable-award policy, null exchange rate,
  and disabled price-adjustment assertions are replaced by `deprecated_action`.
  The economy and its spending policy no longer exist.

## Catalog and migration expectations

- `mcp/tunnel_tests.rs`: Todo tool count 11 becomes 12 because `todo_review` is added.
- `todo_panel/tests.rs`: Todo journal `user_version` 3 becomes 4 for the immutable
  review, origin, attempt-epoch, and reconciliation-outbox migration.

New `honor_tests.rs` coverage exercises signed arithmetic, per-ticket denominators,
passing-review acceptance, duplicate/rebased credit, independent reviewer authority,
consolidated historical identities, exact revision invalidation, crash recovery,
unsigned-peer evidence withholding, offline ID remapping, and explicit operator
reopen/unscored boundaries. New CLI and shared-relay tests cover typed score bounds
and rejection of injected review authority.

The Gate 1 follow-up to `e00a1216` advances the same Todo journal version assertion
from 4 to 5 for indexed delivery acceptance and one-time duplicate-credit repair.
It adds reopen, invalidation, stale-delivery, migration, and native API regressions
without removing prior behavior assertions.

The next Gate 1 follow-up advances the version assertion from 5 to 6 for the causal
revocation index. Its index-only upgrade explicitly skips the earlier credit
migration. The prior test that allowed Done after a coin-superseded causal failure
now requires rejection, followed by successful repaired-revision acceptance with
unchanged credit; this fixes the newly reported ordering bug rather than removing
an acceptance check.
