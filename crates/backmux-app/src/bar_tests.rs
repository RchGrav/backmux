//! Unit tests for bottom-bar layout, Left/Right Button Manager, and inward stacking.
use super::*;

fn mk(btn_id: u8, group: u8, rank: u8, full_w: u16, payload: u8, slot: u8) -> BarItemIn {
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
fn default_bar_is_minimal_with_hideable_braille_maps() {
    let mut bar = BmBar::new();
    for id in 0..16u8 {
        assert!(!bar.is_visible(id), "button {id} should be hidden by default");
    }
    assert!(bar.is_visible(BTN_WINDOWS));
    assert!(bar.is_visible(BTN_ZONES));

    // Both Braille map buttons can be hidden and restored in order.
    bar.toggle(BTN_WINDOWS);
    assert!(!bar.is_visible(BTN_WINDOWS));
    assert!(bar.is_visible(BTN_ZONES));
    bar.toggle(BTN_WINDOWS);
    assert_eq!(bar.left_order, vec![BTN_WINDOWS, BTN_ZONES]);
}

#[test]
fn hide_and_readd_stacks_inward_before_braille_pair() {
    let mut bar = BmBar::new();
    bar.toggle(0); // counters (left)
    bar.toggle(2); // info (left)
    bar.toggle(1); // chat (left)
    assert_eq!(bar.left_order, vec![0, 2, 1, BTN_WINDOWS, BTN_ZONES]);

    bar.toggle(3); // records (right)
    bar.toggle(5); // lock (right)
    assert_eq!(bar.right_order, vec![5, 3]);
    bar.toggle(5);
    assert!(!bar.is_visible(5));
    bar.toggle(5);
    assert_eq!(bar.right_order, vec![5, 3]);
}

#[test]
fn switch_side_places_inward_and_persists_roundtrip() {
    let mut bar = BmBar::new();
    bar.toggle(1); // chat on left
    bar.switch_side(1);
    assert_eq!(bar.right_order[0], 1);
    bar.toggle(BTN_ZONES);
    let saved = bar.save();
    assert_eq!(saved, "L:windows;R:chat");
    let mut reloaded = BmBar::new();
    reloaded.load(&saved);
    assert_eq!(reloaded.left_order, bar.left_order);
    assert_eq!(reloaded.right_order, bar.right_order);
    reloaded.load("nonsense");
    assert_eq!(reloaded.left_order, DEFAULT_LEFT.to_vec());
    assert_eq!(reloaded.right_order, DEFAULT_RIGHT.to_vec());
}

#[test]
fn layout_keeps_menu_leftmost_braille_rightmost_and_center_centered() {
    let mut bar = BmBar::new();
    bar.toggle(0); // counters
    bar.toggle(1); // chat
    bar.toggle(3); // records
    let items = [
        mk(BTN_NONE, 0, 99, 3, 0, 0),
        mk(0, 0, 9, 3, 0, 1),
        mk(1, 0, 10, 6, 0, 2),
        mk(BTN_WINDOWS, 0, 99, 2, 1, 3),
        mk(BTN_ZONES, 0, 99, 2, 1, 4),
        mk(BTN_NONE, 1, 10, 10, 0, 5),
        mk(3, 2, 6, 9, 0, 6),
    ];
    let out = bar.layout(&items, 100);
    assert_eq!(out[0].slot_index, 0);
    assert_eq!(out[0].x0, 1);
    let left: Vec<_> = out.iter().filter(|o| o.group == 0).collect();
    assert_eq!(left[left.len() - 2].slot_index, 3);
    assert_eq!(left[left.len() - 1].slot_index, 4);
    let mid = out.iter().find(|o| o.group == 1).unwrap();
    assert!(mid.x0 > left.last().unwrap().x1 && mid.x1 < out.last().unwrap().x0);

    let narrow = bar.layout(&items, 12);
    assert!(narrow.iter().any(|o| o.slot_index == 0));
    assert!(narrow.iter().any(|o| o.slot_index == 3));
    assert!(narrow.iter().any(|o| o.slot_index == 4));
}

#[test]
fn drops_rank_zero_passive_label_before_shortening_records() {
    let mut bar = BmBar::new();
    bar.toggle(3); // records
    let mut rec = mk(3, 2, 6, 9, 0, 1);
    rec.brief_rank = 8;
    rec.brief_w = 3;
    let items = [mk(BTN_NONE, 2, 0, 10, 98, 0), rec];
    let out = bar.layout(&items, 14);
    assert!(!out.iter().any(|o| o.slot_index == 0));
    let r = out.iter().find(|o| o.slot_index == 1).expect("records kept");
    assert_eq!(r.flags & BAR_F_BRIEF, 0, "Records must remain full when dropping Saved frees enough room");
}

#[test]
fn shortens_low_rank_controls_before_dropping_saved_label() {
    let mut bar = BmBar::new();
    for id in [3u8, 4, 5, 6] {
        bar.toggle(id);
    }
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
    let items = [mk(BTN_NONE, 2, 0, 10, 98, 0), mv, lk, sl, rec];
    let out = bar.layout(&items, 36);
    assert!(out.iter().any(|o| o.slot_index == 0), "Saved must remain when shortening Move/Lock/Slide fits");
    for slot in [1, 2, 3] {
        assert_ne!(out.iter().find(|o| o.slot_index == slot).unwrap().flags & BAR_F_BRIEF, 0);
    }
    assert_eq!(out.iter().find(|o| o.slot_index == 4).unwrap().flags & BAR_F_BRIEF, 0, "Records stays full");
}

#[test]
fn chat_auto_pin_hide_and_restore_preserve_saved_buttons() {
    let mut bar = BmBar::new();
    bar.load("L:windows,zones;R:server,records,stats");
    let chat = mk(CHAT, 0, 10, 6, 1, 0);
    assert!(bar.auto_chat);
    assert_eq!(bar.layout(&[chat], 80).len(), 1);
    assert!(bar.layout(&[], 80).is_empty());
    bar.toggle(CHAT);
    assert!(bar.is_visible(CHAT) && !bar.auto_chat);
    bar.toggle(CHAT);
    let saved = bar.save();
    bar.load(&saved);
    assert!(!bar.auto_chat && bar.layout(&[chat], 80).is_empty());
    bar.toggle(CHAT);
    assert!(bar.auto_chat);
    assert!(bar.is_visible(3) && bar.is_visible(9));
    for id in [18, 19] {
        assert!(!bar.is_visible(id));
        bar.toggle(id);
        bar.load(&bar.save());
        assert_eq!(bar.is_visible(id), id == 18); // Weather remains independent of Drain.
    }
}
