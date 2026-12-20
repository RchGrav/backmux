//! Unit tests for bottom-bar layout, Left/Right Button Manager, and inward stacking.
use super::*;

fn mk(btn_id: c_int, group: c_int, rank: c_int, full_w: c_int, payload: c_int, slot: c_int) -> BarItemIn {
    BarItemIn {
        btn_id,
        group,
        rank,
        brief_rank: rank,
        full_w,
        brief_w: 0,
        action: slot + 1,
        payload,
        slot_index: slot,
    }
}

#[test]
fn default_bar_is_mux_first_without_ai_or_effects() {
    let bar = BmBar::new();
    assert!(bar.is_visible(0)); // counters
    assert!(bar.is_visible(1)); // chat
    assert!(bar.is_visible(2)); // info
    assert!(bar.is_visible(3)); // records
    assert!(!bar.is_visible(11)); // todo hidden by default
    assert!(!bar.is_visible(12)); // agents hidden by default
    assert!(!bar.is_visible(13)); // effects hidden by default
    assert!(!bar.is_visible(14)); // vault hidden by default
    assert!(!bar.is_visible(15)); // server hidden by default
}

#[test]
fn hide_and_readd_stacks_inward_on_both_sides() {
    let mut bar = BmBar::new();
    // Left: [counters(0), chat(1), info(2)] -> hide chat, re-add -> [counters, info, chat]
    bar.toggle(1);
    assert!(!bar.is_visible(1));
    bar.toggle(1);
    assert_eq!(bar.left_order, vec![0, 2, 1]);

    // Right: [records(3), move(4), lock(5), ...] -> hide lock, re-add -> [lock, records, move, ...]
    bar.toggle(5);
    assert!(!bar.is_visible(5));
    bar.toggle(5);
    assert_eq!(bar.right_order[0], 5);
    assert_eq!(bar.right_order[1], 3);
}

#[test]
fn switch_side_places_inward_and_persists_roundtrip() {
    let mut bar = BmBar::new();
    bar.switch_side(1); // chat Left -> Right inward
    assert_eq!(bar.right_order[0], 1);
    let saved = bar.save();
    let mut reloaded = BmBar::new();
    reloaded.load(&saved);
    assert_eq!(reloaded.left_order, bar.left_order);
    assert_eq!(reloaded.right_order, bar.right_order);
    // Malformed input resets cleanly.
    reloaded.load("nonsense");
    assert_eq!(reloaded.left_order, DEFAULT_LEFT.to_vec());
}

#[test]
fn layout_keeps_menu_leftmost_braille_rightmost_and_center_centered() {
    let bar = BmBar::new();
    let items = [
        mk(-1, 0, 99, 3, 0, 0), // ' ☰ '
        mk(0, 0, 9, 3, 0, 1),   // counters
        mk(1, 0, 10, 6, 0, 2),  // chat
        mk(-1, 0, 99, 2, 1, 3), // winmap
        mk(-1, 0, 99, 2, 1, 4), // zonemap
        mk(-1, 1, 10, 10, 0, 5), // pinned terminal center
        mk(3, 2, 6, 9, 0, 6),   // records
    ];
    let out = bar.layout(&items, 100);
    assert_eq!(out[0].slot_index, 0); // ' ☰ ' far left
    assert_eq!(out[0].x0, 1);
    let left: Vec<_> = out.iter().filter(|o| o.group == 0).collect();
    assert_eq!(left[left.len() - 2].slot_index, 3); // winmap rightmost in left
    assert_eq!(left[left.len() - 1].slot_index, 4); // zonemap rightmost in left
    let mid = out.iter().find(|o| o.group == 1).unwrap();
    assert!(mid.x0 > left.last().unwrap().x1 && mid.x1 < out.last().unwrap().x0);

    // Even on a very narrow bar (12 cols), ' ☰ ' and Braille pair survive.
    let narrow = bar.layout(&items, 12);
    assert!(narrow.iter().any(|o| o.slot_index == 0));
    assert!(narrow.iter().any(|o| o.slot_index == 3));
    assert!(narrow.iter().any(|o| o.slot_index == 4));
}

#[test]
fn drops_rank_zero_passive_label_before_shortening_records() {
    let bar = BmBar::new();
    let mut rec = mk(3, 2, 6, 9, 0, 1);
    rec.brief_rank = 8;
    rec.brief_w = 3;
    let items = [mk(-1, 2, 0, 10, 98, 0), rec]; // Saved (rank 0) + Records (brief_rank 8)
    let out = bar.layout(&items, 14);
    assert!(!out.iter().any(|o| o.slot_index == 0));
    let r = out.iter().find(|o| o.slot_index == 1).expect("records kept");
    assert!(!r.use_brief, "Records must remain full when dropping Saved frees enough room");
}

#[test]
fn shortens_low_rank_controls_before_dropping_saved_label() {
    let bar = BmBar::new();
    let mut mv = mk(4, 2, 5, 6, 0, 1);
    mv.brief_rank = 5;
    mv.brief_w = 3;
    let mut lk = mk(5, 2, 3, 6, 0, 2);
    lk.brief_rank = 3;
    lk.brief_w = 3;
    let mut sl = mk(6, 2, 1, 7, 0, 3);
    sl.brief_rank = 1;
    sl.brief_w = 3;
    let mut rec = mk(3, 2, 6, 9, 0, 4);
    rec.brief_rank = 8;
    rec.brief_w = 3;
    // Full width: 2 + 10 + 6 + 6 + 7 + 9 + 4 = 44. Shortening Move/Lock/Slide frees 10 cols -> 34.
    let items = [mk(-1, 2, 0, 10, 98, 0), mv, lk, sl, rec];
    let out = bar.layout(&items, 36);
    assert!(out.iter().any(|o| o.slot_index == 0), "Saved must remain when shortening Move/Lock/Slide fits");
    for slot in [1, 2, 3] {
        assert!(out.iter().find(|o| o.slot_index == slot).unwrap().use_brief);
    }
    assert!(!out.iter().find(|o| o.slot_index == 4).unwrap().use_brief, "Records stays full");
}
