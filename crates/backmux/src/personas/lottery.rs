//! Pure, deterministic reincarnation lottery and anti-Sybil heat math (#133 + Addendum 2).
//!
//! Zero I/O, zero floating-point drift:
//! - Every eligible idle persona (`coin_balance >= 10`, not `ConsolidatedInto`) receives
//!   exactly ONE equal `10`-coin seat regardless of total balance (`10` vs `100`).
//! - Weight: `weight(i) = (1 + skips_i) / (5 + H_i)` computed with exact cross-multiplied
//!   `u128` integer arithmetic.
//! - Hard finite anti-starvation ceiling: `skip_ceiling = max(8, 2 * eligible_len)`.
//! - Proportional heat carry on transfers prevents splitting coins to wash `H` or multiply draw seats.
use super::{PersonaAccount, PersonaStatus, REENTRY_COST};

/// Outcome of one reincarnation draw over a candidate pool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawOutcome {
    pub winner_persona_id: String,
    pub forced_by_ceiling: bool,
    pub skip_ceiling: u32,
    pub eligible_count: usize,
    pub updated_accounts: Vec<PersonaAccount>,
}

/// Eligibility predicate: idle, `coin_balance >= REENTRY_COST`, never `ConsolidatedInto`.
pub fn is_eligible_for_draw(p: &PersonaAccount) -> bool {
    p.status == PersonaStatus::Eligible
        && p.consolidated_into.is_none()
        && p.coin_balance >= REENTRY_COST
}

/// Hard finite anti-starvation threshold for a pool of size `eligible_len`.
pub fn skip_ceiling_for(eligible_len: usize) -> u32 {
    8usize.max(eligible_len.saturating_mul(2)) as u32
}

fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

/// Compute exact integer cross-multiplied weights `(num_i, total)` for candidates where
/// each candidate's rational weight is `(1 + skips_i) / (5 + H_i)`.
/// Falls back cleanly to high-precision `10^12` fixed-point if LCM would overflow `u128`.
pub fn exact_integer_weights(candidates: &[&PersonaAccount]) -> (Vec<u128>, u128) {
    let mut lcm: u128 = 1;
    let mut lcm_ok = true;
    for c in candidates {
        let d = 5u128 + u128::from(c.recency_heat);
        let g = gcd_u128(lcm, d);
        if let Some(next) = (lcm / g).checked_mul(d) {
            lcm = next;
        } else {
            lcm_ok = false;
            break;
        }
    }
    let mut weights = Vec::with_capacity(candidates.len());
    let mut total: u128 = 0;
    if lcm_ok {
        for c in candidates {
            let n = 1u128 + u128::from(c.skip_streak);
            let d = 5u128 + u128::from(c.recency_heat);
            let w = (lcm / d).saturating_mul(n).max(1);
            weights.push(w);
            total = total.saturating_add(w);
        }
        return (weights, total);
    }
    const SCALE: u128 = 1_000_000_000_000;
    for c in candidates {
        let n = 1u128 + u128::from(c.skip_streak);
        let d = 5u128 + u128::from(c.recency_heat);
        let w = (n.saturating_mul(SCALE) / d).max(1);
        weights.push(w);
        total = total.saturating_add(w);
    }
    (weights, total)
}

/// Unbiased uniform integer in `[0, bound)` using 128-bit rejection sampling.
/// `next_u128` supplies uniform 128-bit words (`OsRng` in production, deterministic PRNG in tests).
pub fn uniform_u128_below(bound: u128, mut next_u128: impl FnMut() -> u128) -> u128 {
    debug_assert!(bound > 0);
    if bound <= 1 {
        return 0;
    }
    // threshold = 2^128 mod bound = (-bound mod 2^128) mod bound.
    // Every `r >= threshold` lies in an exact multiple of `bound`, eliminating modulo bias
    // and ensuring 100% reachability even when `bound > u64::MAX`.
    let threshold = bound.wrapping_neg() % bound;
    loop {
        let r = next_u128();
        if r >= threshold {
            return r % bound;
        }
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Run one deterministic reincarnation draw using `seed` (expanded via SplitMix64 to 128-bit words).
/// Returns `None` when no eligible persona exists (caller should mint a fresh `0`-coin persona).
pub fn select_reincarnation(
    accounts: &[PersonaAccount],
    seed: u64,
    next_seq: u64,
) -> Option<DrawOutcome> {
    let mut st = seed;
    select_reincarnation_with_rng(
        accounts,
        || {
            let hi = u128::from(splitmix64(&mut st));
            let lo = u128::from(splitmix64(&mut st));
            (hi << 64) | lo
        },
        next_seq,
    )
}

/// Run one reincarnation draw using unbiased 128-bit rejection sampling from `next_u128`.
pub fn select_reincarnation_with_rng(
    accounts: &[PersonaAccount],
    next_u128: impl FnMut() -> u128,
    next_seq: u64,
) -> Option<DrawOutcome> {
    let mut eligible_indices: Vec<usize> = accounts
        .iter()
        .enumerate()
        .filter_map(|(i, a)| is_eligible_for_draw(a).then_some(i))
        .collect();
    if eligible_indices.is_empty() {
        return None;
    }
    // Canonical deterministic ordering by persona_id before weighted draw.
    eligible_indices.sort_by(|&a, &b| accounts[a].persona_id.cmp(&accounts[b].persona_id));

    let eligible_count = eligible_indices.len();
    let skip_ceiling = skip_ceiling_for(eligible_count);

    // Hard anti-starvation ceiling check: if any eligible candidate hit skip_ceiling,
    // deterministically select maximal skip_streak (tie-break: lowest H, earliest last_selected_seq, persona_id).
    let ceiling_candidates: Vec<usize> = eligible_indices
        .iter()
        .copied()
        .filter(|&i| accounts[i].skip_streak >= skip_ceiling)
        .collect();

    let (winner_idx, forced_by_ceiling) = if !ceiling_candidates.is_empty() {
        let chosen = ceiling_candidates
            .into_iter()
            .min_by(|&a, &b| {
                let pa = &accounts[a];
                let pb = &accounts[b];
                pb.skip_streak
                    .cmp(&pa.skip_streak)
                    .then_with(|| pa.recency_heat.cmp(&pb.recency_heat))
                    .then_with(|| pa.last_selected_seq.cmp(&pb.last_selected_seq))
                    .then_with(|| pa.persona_id.cmp(&pb.persona_id))
            })
            .unwrap();
        (chosen, true)
    } else {
        let refs: Vec<&PersonaAccount> = eligible_indices.iter().map(|&i| &accounts[i]).collect();
        let (weights, total) = exact_integer_weights(&refs);
        let target = uniform_u128_below(total, next_u128);
        let mut acc: u128 = 0;
        let mut chosen = eligible_indices[eligible_indices.len() - 1];
        for (&idx, &w) in eligible_indices.iter().zip(weights.iter()) {
            acc = acc.saturating_add(w);
            if target < acc {
                chosen = idx;
                break;
            }
        }
        (chosen, false)
    };

    let mut updated = Vec::with_capacity(eligible_count);
    let winner_persona_id = accounts[winner_idx].persona_id.clone();
    for &idx in &eligible_indices {
        let mut p = accounts[idx].clone();
        if idx == winner_idx {
            p.coin_balance = p.coin_balance.saturating_sub(REENTRY_COST);
            p.reincarnations = p.reincarnations.saturating_add(1);
            p.recency_heat = p.recency_heat.saturating_add(10);
            p.skip_streak = 0;
            p.last_selected_seq = next_seq;
            p.status = PersonaStatus::Active;
        } else {
            p.recency_heat = p.recency_heat.saturating_sub(5);
            p.skip_streak = p.skip_streak.saturating_add(1);
        }
        updated.push(p);
    }

    Some(DrawOutcome {
        winner_persona_id,
        forced_by_ceiling,
        skip_ceiling,
        eligible_count,
        updated_accounts: updated,
    })
}

/// Anti-Sybil proportional heat carry on voluntary coin transfers (Addendum 2, Invariant B):
/// `delta_H = ceil(H_from * amount / max(balance_from_before, REENTRY_COST))`.
/// Recipient absorbs `delta_H`; sender's `H_from` is NOT reduced.
pub fn transfer_heat_carry(h_from: u32, amount: u64, balance_from_before: u64) -> u32 {
    if h_from == 0 || amount == 0 {
        return 0;
    }
    let denom = u128::from(balance_from_before.max(REENTRY_COST));
    let numer = u128::from(h_from).saturating_mul(u128::from(amount));
    numer.div_ceil(denom).min(u128::from(u32::MAX)) as u32
}

/// Heat merge on persona consolidation (`H_target = max(H_to, H_from)`).
pub fn consolidate_heat(h_from: u32, h_to: u32) -> u32 {
    h_to.max(h_from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: &str, bal: u64, heat: u32, skips: u32) -> PersonaAccount {
        PersonaAccount {
            persona_id: id.into(),
            display_name: id.into(),
            is_custom_name: false,
            custom_color: None,
            status: if bal >= REENTRY_COST {
                PersonaStatus::Eligible
            } else {
                PersonaStatus::Retired
            },
            consolidated_into: None,
            coin_balance: bal,
            lifetime_earned_coins: bal,
            gifted_coins_received: 0,
            gifted_coins_sent: 0,
            reincarnations: 0,
            projects_count: 1,
            completed_tickets: 1,
            supervisor_commendations: 0,
            recency_heat: heat,
            skip_streak: skips,
            last_selected_seq: 0,
            created_ms: 0,
            updated_ms: 0,
            has_personal_workspace: false,
            team_name: None,
            team_emblem: None,
        }
    }

    #[test]
    fn rested_100_vs_10_coins_has_exact_1_to_1_weights() {
        let a = mk("ag_aaaaaaaaaaaa", 100, 0, 0);
        let b = mk("ag_bbbbbbbbbbbb", 10, 0, 0);
        let (w, total) = exact_integer_weights(&[&a, &b]);
        assert_eq!(w[0], w[1]);
        assert_eq!(w[0] * 2, total);
    }

    #[test]
    fn consecutive_wins_heat_20_and_intervening_skip_heat_15_ratios() {
        // Two consecutive wins from H=0 without skip -> H=20 (weight 1/25 vs fresh 1/5 => 1:5)
        let vet_h20 = mk("ag_aaaaaaaaaaaa", 50, 20, 0);
        let fresh = mk("ag_bbbbbbbbbbbb", 10, 0, 0);
        let (w, _) = exact_integer_weights(&[&vet_h20, &fresh]);
        assert_eq!(w[1], w[0] * 5);

        // One intervening skip (-5 decay: 0 -> 10 -> 5 -> 15, weight 1/20 vs fresh 1/5 => 1:4)
        let vet_h15 = mk("ag_aaaaaaaaaaaa", 50, 15, 0);
        let (w2, _) = exact_integer_weights(&[&vet_h15, &fresh]);
        assert_eq!(w2[1], w2[0] * 4);
    }

    #[test]
    fn skipped_veteran_recovers_to_2_to_1_and_skip_ceiling_guarantees_selection() {
        // H=20 skipped 3 draws -> H=5, skips=3 => (1+3)/(5+5)=4/10 vs fresh 1/5=2/10 => 2:1 ahead
        let vet = mk("ag_aaaaaaaaaaaa", 40, 5, 3);
        let fresh = mk("ag_bbbbbbbbbbbb", 10, 0, 0);
        let (w, _) = exact_integer_weights(&[&vet, &fresh]);
        assert_eq!(w[0], w[1] * 2);

        // Hard finite anti-starvation ceiling: pool=2 -> ceiling=8
        let starved = mk("ag_aaaaaaaaaaaa", 10, 30, 8);
        let other = mk("ag_bbbbbbbbbbbb", 100, 0, 0);
        let out = select_reincarnation(&[starved, other], u64::MAX, 10).unwrap();
        assert!(out.forced_by_ceiling);
        assert_eq!(out.skip_ceiling, 8);
        assert_eq!(out.winner_persona_id, "ag_aaaaaaaaaaaa");
        let winner = out
            .updated_accounts
            .iter()
            .find(|p| p.persona_id == "ag_aaaaaaaaaaaa")
            .unwrap();
        assert_eq!(winner.coin_balance, 0);
        assert_eq!(winner.lifetime_earned_coins, 10);
        assert_eq!(winner.reincarnations, 1);
        assert_eq!(winner.recency_heat, 40);
        assert_eq!(winner.skip_streak, 0);
        let loser = out
            .updated_accounts
            .iter()
            .find(|p| p.persona_id == "ag_bbbbbbbbbbbb")
            .unwrap();
        assert_eq!(loser.skip_streak, 1);
        assert_eq!(loser.recency_heat, 0);
    }

    #[test]
    fn anti_sybil_transfer_heat_carry_and_consolidation_exclusion() {
        // High-heat persona (balance=20, H=30) transferring 10 coins carries delta_H = ceil(30*10/20) = 15
        assert_eq!(transfer_heat_carry(30, 10, 20), 15);
        assert_eq!(transfer_heat_carry(30, 5, 20), 8); // ceil(150/20) = 8
        assert_eq!(transfer_heat_carry(0, 10, 20), 0);
        assert_eq!(consolidate_heat(30, 5), 30);

        // ConsolidatedInto personas are permanently excluded from lottery draws
        let mut cons = mk("ag_cccccccccccc", 50, 0, 12);
        cons.status = PersonaStatus::ConsolidatedInto("ag_dddddddddddd".into());
        cons.consolidated_into = Some("ag_dddddddddddd".into());
        assert!(!is_eligible_for_draw(&cons));
        assert!(select_reincarnation(&[cons], 0, 1).is_none());
    }

    #[test]
    fn unbiased_128bit_sampling_reaches_all_candidates_when_total_exceeds_u64_max() {
        // Distinct prime-rich (5 + H_i) denominators force LCM and total >> u64::MAX.
        let heats: [u32; 20] = [
            2, 6, 8, 12, 14, 18, 24, 26, 32, 36, 38, 42, 48, 54, 56, 62, 66, 68, 74, 78,
        ];
        let accounts: Vec<PersonaAccount> = heats
            .iter()
            .enumerate()
            .map(|(i, &h)| mk(&format!("ag_{i:012x}"), 10, h, 0))
            .collect();
        let refs: Vec<&PersonaAccount> = accounts.iter().collect();
        let (weights, total) = exact_integer_weights(&refs);
        assert!(
            total > u128::from(u64::MAX),
            "expected total > u64::MAX, got {total}"
        );

        // Verify rejection sampling drops values < threshold = (2^128) % bound.
        let bound = u128::from(u64::MAX) + (u128::from(u64::MAX) / 2) + 7;
        let threshold = bound.wrapping_neg() % bound;
        assert!(threshold > 0);
        let mut seq = [0u128, threshold - 1, threshold + 42].into_iter();
        let picked = uniform_u128_below(bound, || seq.next().unwrap());
        assert_eq!(picked, (threshold + 42) % bound);

        // Empirical uniformity check across 20,000 draws: every candidate (including trailing ones)
        // must be selected and match its theoretical share closely.
        let mut counts = vec![0usize; accounts.len()];
        let trials = 20_000usize;
        let mut st = 0x1234_5678_9abc_def0u64;
        for _ in 0..trials {
            let draw = select_reincarnation_with_rng(
                &accounts,
                || {
                    let hi = u128::from(splitmix64(&mut st));
                    let lo = u128::from(splitmix64(&mut st));
                    (hi << 64) | lo
                },
                1,
            )
            .unwrap();
            let idx = accounts
                .iter()
                .position(|a| a.persona_id == draw.winner_persona_id)
                .unwrap();
            counts[idx] += 1;
        }
        // Trailing candidates (previously 0% reachable when total > u64::MAX) must all be hit
        // and match theoretical expectation within 5 sigma.
        for (i, &c) in counts.iter().enumerate() {
            let expected = (weights[i] as f64 / total as f64) * (trials as f64);
            let sigma = (expected * (1.0 - weights[i] as f64 / total as f64)).sqrt().max(1.0);
            assert!(
                c > 0,
                "candidate {i} was never selected (expected {expected:.1})"
            );
            assert!(
                ((c as f64) - expected).abs() <= 5.0 * sigma + 5.0,
                "candidate {i} count {c} deviated from expected {expected:.1} (sigma={sigma:.1})"
            );
        }
    }
}
