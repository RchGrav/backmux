# Honor lifecycle and help assertion migration (#225)

This inventory covers assertions replaced by the authorized removal of the #133/#160
spendable economy. It complements the Todo, surface, sync, and core migration reports.
Identity, project isolation, rollback, and rejection-sampling safety assertions remain.

## Lottery (`personas/lottery.rs` → `lottery_tests.rs`)

| Previous test/assertions | Replacement |
|---|---|
| `rested_100_vs_10_coins_has_exact_1_to_1_weights`: equal weights and total twice either weight | `rating_weights_are_exact_two_to_one_without_heat_or_skip_overrides`: average 200/10 versus 50/5 yields exact 2:1 weights and total three times the smaller weight. |
| `consecutive_wins_heat_20_and_intervening_skip_heat_15_ratios`: 1:5 and 1:4 heat-adjusted ratios | The same replacement sets legacy heat and skip fields to `u32::MAX` and verifies they have no effect. |
| `skipped_veteran_recovers_to_2_to_1_and_skip_ceiling_guarantees_selection`: skip-adjusted 2:1, forced selection, ceiling 8, predetermined winner | No override exists. Selection follows rating weights; deterministic interval tests and a 20,000-draw 2:1 distribution test verify the replacement. |
| That test's winner balance 0, lifetime earned 10, reincarnations 1, heat 40, skips 0; loser skips 1 and heat 0 | Winner retains total coins and zero launch-time experience. Only the winner appears in changed accounts; losers incur no writes. Verified work, rather than selection, qualifies return experience. |
| `anti_sybil_transfer_heat_carry_and_consolidation_exclusion`: transfer heat 15/8/0 and consolidated heat 30 | Transfers and their heat math are removed. Retired-action tests reject transfers without creating a ledger. Consolidated candidates remain ineligible and a consolidated-only pool returns no winner. |
| `unbiased_128bit_sampling_reaches_all_candidates_when_total_exceeds_u64_max`: high total, positive rejection threshold, rejection outcome, all 20 candidates reachable and within five-sigma tolerance | Retained in two tests with rating weights: `rejection_sampling_and_every_interval_are_reachable_above_u64` and `all_twenty_high_weight_candidates_remain_reachable_with_expected_shares`. Heat-based setup is replaced, not the statistical assertions. |

Additional tests cover exact widened eligibility boundaries, operator retirement,
upper-tier exclusion, the 65,536-candidate overflow bound, and excess-pool rejection.

## Explicit launch (`tests_economy_resurrection.rs`)

The module moved from the retired economy module to `leases::policy::tests`.

| Previous test/assertions | Replacement |
|---|---|
| `explicit_launch_resurrection_is_atomic_and_preserves_awards`: returned flag/name, balance 190, lifetime earned 200, replay balance 190, unchanged issuance, sink 10 | `explicit_launch_and_replay_preserve_coins_and_verified_returns`: flag/name retained; total coins 200 and evaluated tickets 10 stay unchanged; verified returns remain 0, replay creates no return, exactly one session exists, no negative currency events exist. |
| `explicit_choice_cannot_be_silently_replaced_by_thread_persona`: both launch paths reject the conflicting thread persona, other balance 200, sink 0 | Both conflict assertions retained. Total coins remain 200; direct absence of negative events replaces the removed sink-report field. |
| `economy_separates_team_creation_and_project_prices_without_double_counting`: one purchase at each of 30/10/25/50, total sunk 115, supply 285, historical project subtype classification | Removed shop operations return `deprecated_action`; no ledger is created. Legacy sync tests retain historical events as inert audit records. There is no current price, sink, or supply classification to assert. |
| `award_replay_key_cannot_silently_acknowledge_a_different_award`: repeat receipt equality; changed amount/project idempotency conflicts; balance 220; three award events | `review_replay_uid_cannot_acknowledge_different_review_evidence`: replaying identical formal review evidence succeeds; changed score or project under the same immutable review UID fails; exactly one candidate evidence row remains. Arbitrary manual amounts are no longer mintable. |
| `explicit_resurrection_cannot_replace_another_personas_active_run`: conflict error, original owner unchanged, other balance 200 | Conflict and identity assertions retained; total coins 200 replaces spendable balance. |
| `empty_ledger_economy_reports_prices_and_open_bounties_without_creating_ledger`: successful Todo creation/report, nine prices, one open ticket, bounty 20, no ledger creation | The economy endpoint is retired, so `removed_shop_economy_and_manual_mint_verbs_fail_without_creating_ledger` asserts deprecation for economy, award, transfer, and perk actions and retains no-ledger-creation verification. Todo creation remains independently covered by Todo tests. |

New launch tests also retain shared-thread identity until the last sibling exits,
rollback of failed provisional sessions, upper-tier explicit assignment, operator
retirement, and zero-work exit/relaunch yielding no verified experience.

## Help (`backmux-app/src/help.rs`)

`persona_help_card_renders_welcome_back_briefing_and_new_incarnation` replaced these
obsolete banner assertions:

- `Welcome back, regal_fleet.` → identity greeting plus `Practitioner`.
- `47 coins (127 lifetime earned · 10 gifted)` → `Score: 4/5 · Tickets: 3 · Rating: 15.3 · Total Coins: 46`.
- `12 completed tickets · 3 commendations` and leaderboard rank/status → four-line
  maximum fixture with concise stats, one accomplishment, and one project note.
- Accomplishment and project-note presence assertions remain; unrated placeholders
  and display width are additionally checked.

Review task cards now direct reviewers to `todo review --score --note` before their
existing state-verdict instruction. Implementation handoff and review-role assertions
remain. The app previously excluded its entire help module during unit tests; enabling
its test compilation makes all 13 help tests executable, including the 80-column
identity-plus-active-Todo first-page regression.

## Read proportionality and note compatibility

The real context-aware help query is instrumented with SQLite VM-step, full-scan,
statement, and page-cache-miss counters at 100 and 10,000 unrelated rows. It reads at
most two indexed note rings, merges at most six rows, and returns at most three.
Read-only tests hold the writer lock, verify absent-store lookup creates no files,
and preserve legacy project notes without a Git commit-graph walk. Transition tests
cover notes written before and after first Todo initialization, legacy notes, unrelated
project exclusion, and the unchanged single-namespace helper contract.

## Retained execution names (native return regression)

The native-launch regression in `tests_economy_complete.rs` previously required
`plan.name == "regal_fleet"` and `BACKMUX_NAME == "regal_fleet"` for a returned
persona. These two assertions now require automatic process-name allocation and
no stale name override, while retaining the same persona ID, display name,
briefing, workspace, and accounting assertions. Process aliases belong to
retained execution records; persona names survive across executions. Explicit
non-harness process names remain unchanged. Fresh personas use their generated
name directly without scanning unrelated process history. The native E2E retains
old process records through three launches and verifies distinct executions of
the same persona, zero-work return accounting, and subsequent verified work.
