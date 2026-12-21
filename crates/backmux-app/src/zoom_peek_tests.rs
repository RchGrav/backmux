use super::*;

#[test]
fn zoom_switch_preserves_original_return_focus_and_cleans_up() {
    let mut z = BmZoomPeek::new();
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    assert!(z.zoomed_id == "p2");
    assert_eq!(z.toggle_zoom("p3", "p2", true), (1, None));
    assert_eq!(z.toggle_zoom("p3", "p3", true), (0, Some(FixedId::from_str("p1"))));
    assert!(z.zoomed_id.is_empty());

    assert_eq!(z.toggle_zoom("p1", "p1", false), (-1, None));

    assert!(z.toggle_bar_pane("p2"));
    assert!(z.has_bar_pane("p2"));
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    assert_eq!(z.on_pane_gone("p2"), (true, Some(FixedId::from_str("p1"))));
    assert!(!z.has_bar_pane("p2"));
    assert!(z.zoomed_id.is_empty());
}

#[test]
fn double_click_detector_respects_400ms_window() {
    let mut z = BmZoomPeek::new();
    assert!(!z.panel_click("p1", 1000));
    assert!(z.panel_click("p1", 1300));
    assert!(!z.panel_click("p1", 1350));
    assert!(!z.panel_click("p1", 1800));
    assert!(!z.panel_click("p2", 1850));
}

#[test]
fn menu_handles_empty_partial_and_full_windows() {
    let mut z = BmZoomPeek::new();
    z.open_menu("", "Window 3", 0, 8, 5, 10);
    assert_eq!(z.menu_items.len(), 2);
    assert_eq!(z.menu_items[0].action, MenuAct::NewTerm);
    assert!(z.menu_items[0].usable);
    assert_eq!(z.menu_items[1].action, MenuAct::Attach);
    assert_eq!(z.menu_key(b"n"), (MenuAct::NewTerm, true));

    z.open_menu("abc123def456", "builder", PM_F_HAS_RECORD, 9, 5, 10);
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Add to bar")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Attach));

    z.toggle_bar_pane("abc123def456");
    z.open_menu(
        "abc123def456",
        "builder",
        PM_F_HAS_RECORD | PM_F_IS_REMOTE | PM_F_IS_ZOOMED,
        -1,
        5,
        10,
    );
    assert!(!z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Zoom && it.label.to_str() == Ok("Zoom off")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Remove from bar")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Edit && !it.usable));
}

#[test]
fn follow_zoom_keeps_zoom_and_original_return_focus() {
    let mut z = BmZoomPeek::new();
    z.follow_zoom("p2");
    assert!(z.zoomed_id.is_empty());
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    z.follow_zoom("p3");
    assert!(z.zoomed_id == "p3");
    z.follow_zoom("");
    assert!(z.zoomed_id == "p3");
    assert_eq!(z.exit_zoom(), Some(FixedId::from_str("p1")));
    assert!(z.zoomed_id.is_empty());
}
