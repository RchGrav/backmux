# #225 sync and retired-perk assertion migration

`personas/tests_perks_and_sync.rs` replaces the obsolete #133/#160 perk/currency contracts. This is an intentional requested behavior change, not removal of unrelated coverage. The original identity, workspace-file existence, authorization, idempotency, and project-note isolation assertions remain in the replacement tests.

## Retired perk test

The former `all_seven_autonomy_perks_preserve_lifetime_earned_coins_and_enforce_rules` test is replaced by `retired_perks_cannot_spend_or_assign_and_retained_identity_tools_are_free`:

| Former assertions | Replacement assertions |
|---|---|
| Rename succeeds, name becomes `iron_falcon`, balance becomes 185 | Rename still succeeds and preserves the name assertion; Total Coins remains 0 without an award or debit. |
| Color purchase succeeds, color becomes 220, balance becomes 175 | `persona.perk(custom_color)` returns `deprecated_action`; CLI `color` is rejected. |
| Workspace purchase succeeds, `purchased=true`, balance becomes 155 | Workspace creation succeeds with `created=true`; Total Coins remains 0; README still exists and path preserves immutable `workspaces/<persona_id>`. |
| Repeated workspace purchase has `purchased=false`, balance remains 155 | Repeated workspace creation has `created=false`; Total Coins remains 0. |
| Paid ticket claim returns `ticket_blocked` or `already_assigned` for blocked/taken tickets | The entire paid claim action returns `deprecated_action` before assignment; CLI `claim-ticket` is rejected. Normal Todo assignment/dependency validation remains owned by Todo tests. |
| Successful paid claim returns `ok`, balance becomes 140, assignee becomes `iron_falcon` | Paid claim is rejected; neither persona gains/loses coins or reviewed/completed tickets. |
| Independent project purchase succeeds and balance becomes 90 | Its retired perk action returns `deprecated_action`; CLI `propose-independent` is rejected. |
| Scratch project purchase succeeds and balance becomes 65 | Its retired perk action returns `deprecated_action`; there is no debit. |
| Gift succeeds; sender balance becomes 50, recipient balance becomes 40, recipient lifetime earned stays 25 | `persona.transfer` returns `deprecated_action`; CLI gift/transfer are rejected; both personas retain zero Total Coins and zero evaluated/completed tickets. |
| Team establishment succeeds, `established=true`, balance becomes 20, lifetime earned stays 200, name/emblem become `sentinel_corps`/`🛡` | Team-emblem action returns `deprecated_action`; CLI team is rejected. No team membership or appearance entitlement is created. |
| Team join succeeds, `established=false`, balance becomes 30, lifetime earned stays 25, emblem is `🛡` | The team action is retired for all callers; both personas retain zero Total Coins and evaluated/completed tickets. |

Additional assertions reject `persona.award`, `persona.economy`, and the retired award CLI, without creating artificial review credit.

## Cross-store convergence test

The former `cross_store_persona_sync_converges_concurrent_ledgers_idempotently_without_leaking_diaries` is replaced by `signed_cross_store_reviews_converge_idempotently_without_leaking_diaries`:

| Former assertions | Replacement assertions |
|---|---|
| Untrusted local agent sync is `forbidden` | Preserved unchanged. |
| First sync pulls at least 2 events and pushes at least 4 | Pull remains at least 2; push is at least 3, reflecting removal of the purchased team-emblem event. Signed review/session events and self-note remain real exported events. |
| Repeated sync applies/pushes zero duplicates | Preserved unchanged. |
| `regal_fleet` balance is 45 and lifetime earned is 75 after legacy awards/team purchase | Signed canonical reviews produce Total Coins 32 (+10 −4 +26), two evaluated tickets, and exact mark counts `[0,1,0,0,1,1]`. A second passing SHA on the same ticket attempt is explicitly ignored. |
| Team name/emblem survive sync | Replaced by independent legacy replay tests proving team/perk and currency events are retained audit-only with no new effects. |
| Three manually awarded accomplishments exist | Replaced by zero completed tickets until an accepted Done event; formal reviews alone do not manufacture completion. Accomplishment derivation is verified by honor/Todo tests. |
| Wrong-project diary is empty and correct-project diary has one note | Preserved unchanged. |
| `pi_ranger` balance/lifetime earned both equal 25 | One genuine score-4 review produces Total Coins 10 and one evaluated ticket. |

`personas/sync_tests.rs` additionally verifies sender-side downgrade refusal without cursor/store creation; transaction rollback on unknown events; legacy audit idempotency; bounded excluded-origin export pages; immutable signed governance with operator-enrolled keys; rejection of arbitrary operator/peer claims; and member-signed reviews without granting governance authority.

## Transport validation

Nine focused sync tests include signed review/Whammy arrival permutations across two independent receiving stores, duplicate replay after convergence, and a legacy read-only database that remains byte-for-byte unchanged and Unrated. Peer authorization uses existing node signatures and locally enrolled capability scopes: Todo members can relay review evidence, while governance signatures require an enrolled operator node (`todo_sync` and `shell_control`). Request JSON cannot promote a signer.

Pre-rotation events from an identity no longer enrolled fail closed with the cursor retained; this change does not introduce a historical-key enrollment or rotation-history transport. Ordinary already-ingested events remain idempotent.
