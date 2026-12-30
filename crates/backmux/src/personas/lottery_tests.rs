use super::*;
fn candidate(id: &str, coins: i64, tickets: u64) -> PersonaAccount {
    PersonaAccount {
        persona_id: id.into(),
        display_name: id.into(),
        total_coins: coins,
        evaluated_tickets: tickets,
        status: PersonaStatus::Eligible,
        ..Default::default()
    }
}
#[test]
fn rating_weights_are_exact_two_to_one_without_heat_or_skip_overrides() {
    let mut a = candidate("a", 200, 10);
    let b = candidate("b", 50, 5);
    a.recency_heat = u32::MAX;
    a.skip_streak = u32::MAX;
    let (w, total) = exact_integer_weights(&[&a, &b]);
    assert_eq!(w[0], 2 * w[1]);
    assert_eq!(total, 3 * w[1]);
    let draw = select_reincarnation(&[a.clone(), b], 42, 7).unwrap();
    let selected = &draw.updated_accounts[0];
    assert_eq!(draw.updated_accounts.len(), 1);
    assert_eq!(selected.reincarnations, 0);
    assert_eq!(
        selected.total_coins,
        if selected.persona_id == "a" { 200 } else { 50 }
    );
}
#[test]
fn exact_worker_eligibility_and_governance_boundaries() {
    let mut p = candidate("a", 10, 1);
    assert!(is_eligible_for_draw(&p));
    p.total_coins = 9;
    assert!(!is_eligible_for_draw(&p));
    p.total_coins = i64::MAX;
    p.evaluated_tickets = u64::MAX;
    assert!(!is_eligible_for_draw(&p));
    p.evaluated_tickets = 0;
    assert!(!is_eligible_for_draw(&p));
    p.evaluated_tickets = 1;
    p.retired_by_operator = true;
    assert!(!is_eligible_for_draw(&p));
    p.retired_by_operator = false;
    p.role_tier = PersonaRoleTier::Reviewer;
    assert!(!is_eligible_for_draw(&p));
    p.role_tier = PersonaRoleTier::Supervisor;
    assert!(!is_eligible_for_draw(&p));
    p.role_tier = PersonaRoleTier::Worker;
    p.status = PersonaStatus::Active;
    assert!(!is_eligible_for_draw(&p));
    p.status = PersonaStatus::Eligible;
    p.consolidated_into = Some("b".into());
    assert!(!is_eligible_for_draw(&p));
    assert!(select_reincarnation(&[p], 0, 1).is_none());
}
#[test]
fn maximum_pool_sum_fits_and_excess_is_rejected() {
    let p = candidate("a", i64::MAX, 1);
    let refs = vec![&p; MAX_DRAW_CANDIDATES];
    let (_, sum) = exact_integer_weights(&refs);
    assert!(sum < 1u128 << 127);
    assert!(sum > u128::from(u64::MAX));
    let accounts = vec![p; MAX_DRAW_CANDIDATES + 1];
    assert!(select_reincarnation(&accounts, 1, 1).is_none());
}
#[test]
fn rejection_sampling_and_every_interval_are_reachable_above_u64() {
    let p = candidate("a", i64::MAX, 1);
    let q = candidate("b", i64::MAX / 2, 1);
    let (weights, total) = exact_integer_weights(&[&p, &q]);
    let threshold = total.wrapping_neg() % total;
    assert!(threshold > 0);
    let mut sequence = [0, threshold - 1, threshold + 42].into_iter();
    assert_eq!(
        uniform_u128_below(total, || sequence.next().unwrap()),
        (threshold + 42) % total
    );
    for (target, expected) in [(0, "a"), (weights[0], "b")] {
        // One whole multiple of the bound places this word above the rejection region.
        let draw =
            select_reincarnation_with_rng(&[p.clone(), q.clone()], || total + target, 1).unwrap();
        assert_eq!(draw.winner_persona_id, expected);
    }
}
#[test]
fn empirical_draw_tracks_rating_without_mutating_losers() {
    let accounts = [candidate("a", 20, 1), candidate("b", 10, 1)];
    let a = (0..20_000)
        .filter(|seed| {
            select_reincarnation(&accounts, *seed, 1)
                .unwrap()
                .winner_persona_id
                == "a"
        })
        .count();
    assert!(
        (13_000..13_700).contains(&a),
        "two-to-one rating draw observed {a}/20000"
    );
}

#[test]
fn all_twenty_high_weight_candidates_remain_reachable_with_expected_shares() {
    let accounts: Vec<_> = (0..20)
        .map(|i| candidate(&format!("candidate_{i}"), i64::MAX / (i + 1), 1))
        .collect();
    let refs: Vec<_> = accounts.iter().collect();
    let (weights, total) = exact_integer_weights(&refs);
    assert!(total > u128::from(u64::MAX));
    let mut counts = [0usize; 20];
    let trials = 20_000;
    for seed in 0..trials {
        let winner = select_reincarnation(&accounts, seed, 1).unwrap();
        let idx = accounts
            .iter()
            .position(|a| a.persona_id == winner.winner_persona_id)
            .unwrap();
        counts[idx] += 1;
    }
    for (i, count) in counts.into_iter().enumerate() {
        let probability = weights[i] as f64 / total as f64;
        let expected = probability * trials as f64;
        let sigma = (expected * (1.0 - probability)).sqrt().max(1.0);
        assert!(count > 0, "candidate {i} unreachable");
        assert!(
            (count as f64 - expected).abs() <= 5.0 * sigma + 5.0,
            "candidate {i}: {count} versus {expected}"
        );
    }
}
