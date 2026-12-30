//! Rating-proportional worker return selection. No debit or launch-time experience.
use super::{PersonaAccount, PersonaRoleTier, PersonaStatus};

pub const MAX_DRAW_CANDIDATES: usize = 65_536;
const WEIGHT_SCALE: u128 = 1 << 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawOutcome {
    pub winner_persona_id: String,
    pub eligible_count: usize,
    pub updated_accounts: Vec<PersonaAccount>,
}

/// Exact widened comparison, including adversarial i64/u64 boundary values.
pub fn has_return_rating(p: &PersonaAccount) -> bool {
    p.evaluated_tickets > 0 && i128::from(p.total_coins) >= 10 * i128::from(p.evaluated_tickets)
}

pub fn is_eligible_for_draw(p: &PersonaAccount) -> bool {
    matches!(p.status, PersonaStatus::Eligible | PersonaStatus::Retired)
        && p.consolidated_into.is_none()
        && !p.retired_by_operator
        && p.role_tier == PersonaRoleTier::Worker
        && has_return_rating(p)
}

/// Candidate count is capped before allocation; callers reject excess eligible pools.
/// With this cap, each weight is <2^111 and the sum is <2^127.
pub fn exact_integer_weights(candidates: &[&PersonaAccount]) -> (Vec<u128>, u128) {
    assert!(candidates.len() <= MAX_DRAW_CANDIDATES);
    let weights: Vec<u128> = candidates
        .iter()
        .map(|p| {
            let coins = u128::try_from(p.total_coins).expect("eligible positive coins");
            (coins * WEIGHT_SCALE / u128::from(p.evaluated_tickets)).max(1)
        })
        .collect();
    let total = weights.iter().sum();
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

/// Select one idle worker. Only the winner changes; unrelated accounts incur no writes.
pub fn select_reincarnation_with_rng(
    accounts: &[PersonaAccount],
    next_u128: impl FnMut() -> u128,
    next_seq: u64,
) -> Option<DrawOutcome> {
    let candidates: Vec<&PersonaAccount> = accounts
        .iter()
        .filter(|p| is_eligible_for_draw(p))
        .take(MAX_DRAW_CANDIDATES + 1)
        .collect();
    if candidates.is_empty() || candidates.len() > MAX_DRAW_CANDIDATES {
        return None;
    }
    let (weights, total) = exact_integer_weights(&candidates);
    let target = uniform_u128_below(total, next_u128);
    let mut cumulative = 0;
    let index = weights.iter().position(|w| {
        cumulative += w;
        target < cumulative
    })?;
    let mut winner = candidates[index].clone();
    winner.status = PersonaStatus::Active;
    winner.last_selected_seq = next_seq;
    Some(DrawOutcome {
        winner_persona_id: winner.persona_id.clone(),
        eligible_count: candidates.len(),
        updated_accounts: vec![winner],
    })
}

#[cfg(test)]
#[path = "lottery_tests.rs"]
mod tests;
