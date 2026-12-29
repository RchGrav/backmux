use super::*;

#[test]
fn v07_additional_viewer_never_steals_sizing_and_disconnect_retains_last_size() {
    let mut auth = SizeAuthority::new(42, 80, 24, true);

    // First view ("console") attaches and claims initial Fit at epoch 1.
    let (s1, changed1) = auth.register_view(CONSOLE_VIEW_ID, true);
    assert!(changed1);
    assert_eq!(s1.control_epoch, 1);
    assert!(s1.is_controller(CONSOLE_VIEW_ID));

    // Console resizes to 100x30.
    let step = auth.propose_size(
        CONSOLE_VIEW_ID,
        ProposeSize {
            session_generation: Some(42),
            view_id: CONSOLE_VIEW_ID.into(),
            epoch: 1,
            request_id: 1,
            cols: 100,
            rows: 30,
            pixel_width: None,
            pixel_height: None,
        },
    );
    let ticket = step.pending_ticket.expect("console proposal must produce ticket");
    let done = auth.complete_ticket(ticket.ticket_id, true, 100, 30, 128, None).unwrap();
    assert_eq!(done.result.status, SizeResultStatus::Applied);
    assert_eq!((done.state.committed_cols, done.state.committed_rows), (100, 30));
    assert_eq!(done.state.size_revision, 1);

    // Second viewer ("web:v1") opens: MUST NOT steal sizing!
    let (s2, changed2) = auth.register_view("web:v1", true);
    assert!(!changed2);
    assert_eq!(s2.control_epoch, 1);
    assert!(s2.is_controller(CONSOLE_VIEW_ID));
    assert!(!s2.is_controller("web:v1"));

    // Un-elected proposal from web:v1 gets Observer without resizing.
    let obs = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(42),
            view_id: "web:v1".into(),
            epoch: 1,
            request_id: 1,
            cols: 120,
            rows: 40,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert!(obs.pending_ticket.is_none());
    assert_eq!(obs.immediate_result.unwrap().status, SizeResultStatus::Observer);

    // Controller ("console") disconnects: keep 100x30 and set controller: None (no auto-promotion!).
    let s3 = auth.unregister_view(CONSOLE_VIEW_ID).expect("controller disconnect updates state");
    assert_eq!(s3.policy, SizePolicy::Fit { controller: None });
    assert_eq!((s3.committed_cols, s3.committed_rows), (100, 30));

    // web:v1 STILL cannot resize without an explicit SetResolution!
    let obs2 = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(42),
            view_id: "web:v1".into(),
            epoch: 1,
            request_id: 2,
            cols: 120,
            rows: 40,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert!(obs2.pending_ticket.is_none());
    assert_eq!(obs2.immediate_result.unwrap().status, SizeResultStatus::Observer);

    // Explicit SetResolution(Fit) from web:v1 elects web:v1 at epoch 2!
    let elect = auth.set_resolution(
        "web:v1",
        SetResolution {
            session_generation: Some(42),
            request_id: 3,
            target: SetResolutionTarget::Fit { view_id: "web:v1".into() },
        },
    );
    assert_eq!(elect.immediate_result.unwrap().status, SizeResultStatus::Applied);
    assert_eq!(auth.state().control_epoch, 2);
    assert!(auth.state().is_controller("web:v1"));

    // Now web:v1's ProposeSize at epoch 2 resizes to 120x40!
    let win = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(42),
            view_id: "web:v1".into(),
            epoch: 2,
            request_id: 4,
            cols: 120,
            rows: 40,
            pixel_width: Some(960),
            pixel_height: Some(640),
        },
    );
    let t2 = win.pending_ticket.unwrap();
    let c2 = auth.complete_ticket(t2.ticket_id, true, 120, 40, 256, None).unwrap();
    assert_eq!(c2.result.status, SizeResultStatus::Applied);
    assert_eq!((c2.state.committed_cols, c2.state.committed_rows), (120, 40));
    assert_eq!(c2.state.size_revision, 2);
}

#[test]
fn v07_browser_resize_while_console_attached_and_stale_epoch_race() {
    let mut auth = SizeAuthority::new(7, 80, 24, true);
    auth.register_view(CONSOLE_VIEW_ID, true); // epoch 1 -> console
    auth.register_view("web:v1", false);

    // Browser explicitly selects Fit while console is still attached!
    let elect = auth.set_resolution(
        "web:v1",
        SetResolution {
            session_generation: Some(7),
            request_id: 1,
            target: SetResolutionTarget::Fit { view_id: "web:v1".into() },
        },
    );
    assert_eq!(elect.immediate_result.unwrap().status, SizeResultStatus::Applied);
    assert_eq!(auth.state().control_epoch, 2);

    // Stale proposal from console at old epoch 1 loses with Stale!
    let stale = auth.propose_size(
        CONSOLE_VIEW_ID,
        ProposeSize {
            session_generation: Some(7),
            view_id: CONSOLE_VIEW_ID.into(),
            epoch: 1,
            request_id: 2,
            cols: 80,
            rows: 24,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert!(stale.pending_ticket.is_none());
    assert_eq!(stale.immediate_result.unwrap().status, SizeResultStatus::Stale);

    // Current epoch 2 proposal from web:v1 succeeds!
    let ok = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(7),
            view_id: "web:v1".into(),
            epoch: 2,
            request_id: 2,
            cols: 132,
            rows: 43,
            pixel_width: None,
            pixel_height: None,
        },
    );
    let tk = ok.pending_ticket.unwrap();
    let done = auth.complete_ticket(tk.ticket_id, true, 132, 43, 500, None).unwrap();
    assert_eq!(done.result.status, SizeResultStatus::Applied);
    assert_eq!(done.committed.unwrap().cols, 132);

    // Duplicate size returns Unchanged with zero new tickets.
    let unch = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(7),
            view_id: "web:v1".into(),
            epoch: 2,
            request_id: 3,
            cols: 132,
            rows: 43,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert!(unch.pending_ticket.is_none());
    assert_eq!(unch.immediate_result.unwrap().status, SizeResultStatus::Unchanged);
}

#[test]
fn v07_supersede_fixed_resolution_failure_resync_and_pipe_distinction() {
    let mut auth = SizeAuthority::new(9, 80, 24, false); // pipe-only session
    auth.register_view("web:v1", true);

    // Two proposals before broker commits: first is Superseded, second wins.
    let p1 = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(9),
            view_id: "web:v1".into(),
            epoch: 1,
            request_id: 10,
            cols: 90,
            rows: 25,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert!(p1.pending_ticket.is_some());
    let p2 = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(9),
            view_id: "web:v1".into(),
            epoch: 1,
            request_id: 11,
            cols: 110,
            rows: 35,
            pixel_width: None,
            pixel_height: None,
        },
    );
    let sup = p2.superseded.expect("p1 must be superseded");
    assert_eq!(sup.request_id, 10);
    assert_eq!(sup.status, SizeResultStatus::Superseded);

    // Out-of-order older request_id 9 is rejected as Superseded.
    let old = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(9),
            view_id: "web:v1".into(),
            epoch: 1,
            request_id: 9,
            cols: 100,
            rows: 30,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert_eq!(old.immediate_result.unwrap().status, SizeResultStatus::Superseded);

    // Pipe session commit reports is_pty=false and pipe diagnostic.
    let tk2 = p2.pending_ticket.unwrap();
    let done = auth.complete_ticket(tk2.ticket_id, true, 110, 35, 64, None).unwrap();
    assert!(!done.result.is_pty);
    assert!(done.result.diagnostic.as_deref().unwrap_or("").contains("pipe"));

    // Explicit Fixed resolution stays fixed until changed; automatic Fit proposals get Observer.
    let fx = auth.set_resolution(
        "cli",
        SetResolution {
            session_generation: None,
            request_id: 1,
            target: SetResolutionTarget::Fixed {
                cols: 160,
                rows: 50,
                pixel_width: None,
                pixel_height: None,
            },
        },
    );
    let ftk = fx.pending_ticket.unwrap();
    // Simulate OS failure while OS stayed at 110x35: retains confirmed geometry 110x35!
    let fail = auth
        .complete_ticket(ftk.ticket_id, false, 110, 35, 64, Some("EINVAL".into()))
        .unwrap();
    assert_eq!(fail.result.status, SizeResultStatus::Failed);
    assert_eq!((auth.state().committed_cols, auth.state().committed_rows), (110, 35));
    assert_eq!(auth.state().policy, SizePolicy::Fixed { cols: 110, rows: 35 });

    let obs = auth.propose_size(
        "web:v1",
        ProposeSize {
            session_generation: Some(9),
            view_id: "web:v1".into(),
            epoch: auth.state().control_epoch,
            request_id: 12,
            cols: 80,
            rows: 24,
            pixel_width: None,
            pixel_height: None,
        },
    );
    assert_eq!(obs.immediate_result.unwrap().status, SizeResultStatus::Observer);
}

#[test]
fn v07_console_self_handoff_resumes_fit_but_never_steals_after_browser_disconnect() {
    let mut auth = SizeAuthority::new(11, 80, 24, true);
    // Plain `backmux attach` claims epoch 1, then hands off `<id>.sock` to `mux`.
    auth.register_view(CONSOLE_VIEW_ID, true);
    assert_eq!(auth.state().control_epoch, 1);
    auth.unregister_view(CONSOLE_VIEW_ID);
    assert_eq!(auth.state().policy, SizePolicy::Fit { controller: None });

    let (s_mux, resumed) = auth.register_view(CONSOLE_VIEW_ID, true);
    assert!(resumed);
    assert_eq!(s_mux.control_epoch, 2);
    assert!(s_mux.is_controller(CONSOLE_VIEW_ID));

    // Now browser view explicitly takes Fit, resizes, and disconnects; console detaches & reattaches.
    auth.register_view("web:v1", false);
    auth.set_resolution(
        "web:v1",
        SetResolution {
            session_generation: Some(11),
            request_id: 1,
            target: SetResolutionTarget::Fit { view_id: "web:v1".into() },
        },
    );
    auth.unregister_view(CONSOLE_VIEW_ID);
    auth.unregister_view("web:v1");
    assert_eq!(auth.state().policy, SizePolicy::Fit { controller: None });

    // Re-attaching console after browser controller disconnect MUST NOT steal retained size (§6.1)!
    let (s_after, stole) = auth.register_view(CONSOLE_VIEW_ID, true);
    assert!(!stole);
    assert_eq!(s_after.policy, SizePolicy::Fit { controller: None });
}

#[test]
fn v07_colliding_multi_tab_view_ids_get_distinct_canonical_ids_and_elect_self() {
    let mut auth = SizeAuthority::new(13, 120, 36, true);

    // Tab A connects as "tap:1" (auto-claiming initial Fit), then binds requested "view-1".
    auth.register_view("tap:1", true);
    let id_a = auth.bind_unique_view("tap:1", "view-1", 1);
    assert_eq!(id_a, "view-1");
    assert!(auth.state().is_controller("view-1"));

    // Tab B connects independently in another browser tab and ALSO requests "view-1"!
    auth.register_view("tap:2", false);
    let id_b = auth.bind_unique_view("tap:2", "view-1", 2);
    assert_eq!(id_b, "view-1#2");
    assert!(auth.state().is_controller("view-1"));
    assert!(!auth.state().is_controller("view-1#2"));

    // Even if Tab B sends SetResolution(Fit) naming its pre-rename requested alias "view-1",
    // set_resolution_for_client MUST elect Tab B ("view-1#2"), NOT Tab A ("view-1")!
    let elect_b = auth.set_resolution_for_client(
        &id_b,
        Some("view-1"),
        SetResolution {
            session_generation: Some(13),
            request_id: 1,
            target: SetResolutionTarget::Fit { view_id: "view-1".into() },
        },
    );
    assert_eq!(elect_b.immediate_result.unwrap().status, SizeResultStatus::Applied);
    assert!(auth.state().is_controller("view-1#2"));
    assert!(!auth.state().is_controller("view-1"));
}
