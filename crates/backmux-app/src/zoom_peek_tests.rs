use super::*;

#[test]
fn zoom_switch_preserves_original_return_focus_and_cleans_up() {
    let mut z = BmZoomPeek::new();
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    assert_eq!(z.zoomed_id.as_deref(), Some(c"p2"));
    // Switching to p3 keeps original return_focus_id ("p1").
    assert_eq!(z.toggle_zoom("p3", "p2", true), (1, None));
    assert_eq!(z.toggle_zoom("p3", "p3", true), (0, Some("p1".into())));
    assert!(z.zoomed_id.is_none());

    // Single-pane toggle denied when allow_single=false.
    assert_eq!(z.toggle_zoom("p1", "p1", false), (-1, None));

    // Pane gone clears both bar pin and active zoom.
    assert!(z.toggle_bar_pane("p2"));
    assert!(z.has_bar_pane("p2"));
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    assert_eq!(z.on_pane_gone("p2"), (true, Some("p1".into())));
    assert!(!z.has_bar_pane("p2"));
    assert!(z.zoomed_id.is_none());
}

#[test]
fn double_click_detector_respects_400ms_window() {
    let mut z = BmZoomPeek::new();
    assert!(!z.panel_click("p1", 1000));
    assert!(z.panel_click("p1", 1300));
    // Third click starts a fresh pair.
    assert!(!z.panel_click("p1", 1350));
    assert!(!z.panel_click("p1", 1800));
    assert!(!z.panel_click("p2", 1850));
}

#[test]
fn menu_handles_empty_partial_and_full_windows() {
    let mut z = BmZoomPeek::new();
    // Empty window with free slot.
    z.open_menu("", "Window 3", false, false, false, 8, 5, 10);
    assert_eq!(z.menu_items.len(), 2);
    assert_eq!(z.menu_items[0].action, MenuAct::NewTerm);
    assert!(z.menu_items[0].usable);
    assert_eq!(z.menu_items[1].action, MenuAct::Attach);
    assert_eq!(z.menu_key(b"n"), (MenuAct::NewTerm, true));

    // Existing pane in a partially filled window shows Add to bar + New terminal + Attach...
    z.open_menu("abc123def456", "builder", true, false, false, 9, 5, 10);
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Add to bar")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Attach));

    // Full window hides New terminal / Attach... on pane menu; Edit disabled on remote.
    z.toggle_bar_pane("abc123def456");
    z.open_menu("abc123def456", "builder", true, true, true, -1, 5, 10);
    assert!(!z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Zoom && it.label.to_str() == Ok("Zoom off")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Remove from bar")));
    assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Edit && !it.usable));
}

#[test]
fn follow_zoom_keeps_zoom_and_original_return_focus() {
    let mut z = BmZoomPeek::new();
    // No-op when not zoomed.
    z.follow_zoom("p2");
    assert!(z.zoomed_id.is_none());
    // When zoomed on p2 (with original return focus p1), following p3 keeps zoom and return p1.
    assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
    z.follow_zoom("p3");
    assert_eq!(z.zoomed_id.as_deref(), Some(c"p3"));
    // Empty pane_id is ignored.
    z.follow_zoom("");
    assert_eq!(z.zoomed_id.as_deref(), Some(c"p3"));
    // Exiting zoom restores original return_focus_id ("p1").
    assert_eq!(z.exit_zoom(), Some("p1".into()));
    assert!(z.zoomed_id.is_none());
}
