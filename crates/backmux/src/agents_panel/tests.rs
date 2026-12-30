use super::*;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn wait_worker_ready(panel: &mut AgentsPanel) {
    let wfd = panel.watch_fd();
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    for _ in 0..8 {
        let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
        assert_eq!(rc, 1, "expected wake pipe readiness on AgentsPanel worker");
        if panel.on_watch_ready() {
            return;
        }
    }
    panic!("AgentsPanel worker never delivered a ready update");
}

#[test]
fn reopening_model_picker_preserves_the_selected_model_on_enter() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_owned());
    panel.toggle(None, true);
    panel.handle_key(b"n", 24, None);
    let AgentsMode::Form(f) = &mut panel.mode else {
        panic!()
    };
    f.provider_idx = Some(0);
    f.field = 3;
    f.models = ["first", "saved", "last"]
        .into_iter()
        .map(|id| {
            serde_json::from_value(serde_json::json!({
                "provider": "venice", "provider_id": "venice", "id": id, "name": id
            }))
            .unwrap()
        })
        .collect();
    f.model = "saved".into();
    panel.handle_key(b"\r", 24, None);
    panel.handle_key(b"\r", 24, None);
    let AgentsMode::Form(f) = &panel.mode else {
        panic!()
    };
    assert_eq!(f.model, "saved");
    panel.handle_key(b"\r", 24, None);
    panel.handle_key(b"\x1b[B", 24, None);
    panel.handle_key(b"\r", 24, None);
    let AgentsMode::Form(f) = &panel.mode else {
        panic!()
    };
    assert_eq!(f.model, "last");
}

#[test]
fn agents_panel_creates_saves_and_launches_profile() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    assert!(panel.bar_summary().open);
    assert_eq!(panel.tab, PanelTab::Agents);

    panel.handle_key(b"n", 24, None);
    panel.handle_key(b"s", 24, None);
    assert_eq!(panel.profiles.len(), 1);

    let act = panel.handle_key(b"\r", 24, None);
    match act {
        InboxAction::OpenEditor(launch) => {
            assert!(
                !launch.argv.iter().any(|a| a == "interface"),
                "{:?}",
                launch.argv
            );
            assert!(
                launch.argv.first().is_some_and(|a| a == "/bin/sh"),
                "{:?}",
                launch.argv
            );
            assert!(!launch.pane_name.is_empty());
        }
        other => panic!("expected OpenEditor launch, got {other:?}"),
    }
}

#[test]
fn tab_switches_between_agents_and_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    assert_eq!(panel.tab, PanelTab::Agents);
    panel.handle_key(b"\t", 24, None);
    assert_eq!(panel.tab, PanelTab::Changes);
    panel.handle_key(b"\t", 24, None);
    assert_eq!(panel.tab, PanelTab::Agents);
}

#[test]
fn editing_profile_with_missing_provider_refuses_silent_direct_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let saved = AgentProfile {
        name: "custom-coder".into(),
        harness: "opencode".into(),
        connection: profiles::ConnectionMode::Proxy(crate::bmux::gateway::Route {
            provider: "deleted-provider".into(),
            model: "m1".into(),
            ..Default::default()
        }),
        cwd: Some("/tmp".into()),
        policy: None,
        keep: false,
    };
    profiles::upsert_profile(dir.path(), saved).unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    panel.handle_key(b"e", 24, None);
    // Pressing 's' must refuse silent downgrade to Direct while missing_provider is unresolved.
    panel.handle_key(b"s", 24, None);
    assert!(matches!(panel.mode, AgentsMode::Form(_)));
    let stored = profiles::find_profile(dir.path(), "custom-coder").unwrap();
    assert!(matches!(
        stored.connection,
        profiles::ConnectionMode::Proxy(_)
    ));
}

#[test]
fn in_panel_api_key_entry_masks_input_saves_vault_and_wraps_mechanism() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    panel.handle_key(b"n", 24, None);
    // Move to Connection field (index 2) and switch to Venice proxy.
    panel.handle_key(b"\x1b[B", 24, None);
    panel.handle_key(b"\x1b[B", 24, None);
    panel.handle_key(b"\x1b[C", 24, None);

    // Mechanism line wraps within 80 columns.
    let before = panel.render(22, 80);
    for row in &before.rows {
        let text: String = row.iter().map(|s| s.text.as_str()).collect();
        if text.contains("Mechanism:") {
            assert!(text.chars().count() <= 80, "mechanism overflowed: {text}");
        }
    }

    // Narrow 60-col, 48-col, and 44-col (48x28 floating body) rendering must stay unclipped.
    for cols in [60usize, 48, 44] {
        let narrow = panel.render(22, cols);
        let last = narrow
            .rows
            .last()
            .unwrap()
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>();
        assert!(
            last.contains("Save only") && last.contains("Cancel") && last.chars().count() <= cols,
            "narrow footer overflow at {cols}: {last}"
        );
        for row in &narrow.rows {
            let text: String = row.iter().map(|s| s.text.as_str()).collect();
            if text.contains("Connection:") || text.contains("Action:") {
                assert!(
                    text.chars().count() <= cols,
                    "row overflow at {cols}: {text}"
                );
            }
        }
    }

    // Press 'k' to open masked API key entry and paste a 40-byte synthetic key.
    let synthetic = "sk-demo-secret-value-0123456789-98765abc";
    assert_eq!(synthetic.len(), 40);
    panel.handle_key(b"k", 24, None);
    panel.handle_key(
        format!("\x1b[200~{synthetic}\x1b[201~").as_bytes(),
        24,
        None,
    );
    let during = panel.render(22, 80);
    let joined: String = during
        .rows
        .iter()
        .map(|r| r.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !joined.contains(synthetic),
        "key leaked in render: {joined}"
    );
    assert!(
        !joined.contains("5abc"),
        "key tail leaked in render: {joined}"
    );
    assert!(
        joined.contains(&"*".repeat(40)),
        "expected 40 masked stars: {joined}"
    );

    // Save key into vault, verify persistence, and confirm 44-col form + harness picker stay unclipped.
    panel.handle_key(b"\r", 24, None);
    let vault = crate::vault::Vault::open(dir.path().join("vault")).unwrap();
    assert_eq!(vault.get("venice"), Some(synthetic));

    let saved_narrow = panel.render(22, 44);
    for row in &saved_narrow.rows {
        let text: String = row.iter().map(|s| s.text.as_str()).collect();
        assert!(!text.contains("5abc"), "saved form leaked key tail: {text}");
        assert!(
            text.chars().count() <= 44,
            "saved form overflow at 44 cols: {text}"
        );
    }

    // Open harness picker (field 1) and verify 44-col summary hint fits cleanly.
    panel.handle_key(b"\x1b[A", 24, None);
    panel.handle_key(b"\r", 24, None);
    let picker_narrow = panel.render(22, 44);
    for row in &picker_narrow.rows {
        let text: String = row.iter().map(|s| s.text.as_str()).collect();
        assert!(
            text.chars().count() <= 44,
            "harness picker overflow at 44 cols: {text}"
        );
    }
}

#[test]
fn store_logs_and_runs_writes_trigger_zero_agents_panel_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    let runs = dir.path().join("runs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::create_dir_all(&runs).unwrap();

    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    // Drain any initial watch state.
    let _ = panel.on_watch_ready();
    let before = panel.refresh_agents_count;

    // Repeated writes to store/logs and store/runs must never wake AgentsPanel.
    for i in 0..5 {
        std::fs::write(logs.join(format!("proc-{i}.log")), format!("line {i}\n")).unwrap();
        std::fs::write(runs.join(format!("run-{i}.json")), "{}").unwrap();
    }
    let wfd = panel.watch_fd();
    if wfd >= 0 {
        let mut pfd = libc::pollfd {
            fd: wfd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
        assert_eq!(
            rc, 0,
            "store/logs and store/runs writes must not trigger watch_fd"
        );
    }
    assert!(!panel.on_watch_ready());
    assert_eq!(
        panel.refresh_agents_count, before,
        "store/logs writes must trigger zero AgentsPanel::refresh_agents calls"
    );
}

#[test]
fn matrix_custom_recipe_and_form_keys_return_immediately_and_complete_via_watch_fd() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);

    // 'v' switches to ByHarness asynchronously without blocking on Monty / Vault.
    let t0 = Instant::now();
    let act = panel.handle_key(b"v", 24, None);
    let v_elapsed = t0.elapsed();
    assert!(matches!(act, InboxAction::Redraw));
    assert_eq!(panel.view, AgentsView::ByHarness);
    assert!(panel.matrix_loading);
    assert!(
        v_elapsed.as_millis() < 20,
        "pressing 'v' blocked compositor thread for {v_elapsed:?}"
    );
    wait_worker_ready(&mut panel);
    assert!(!panel.matrix_loading);

    // 'x' triggers custom Monty recipe asynchronously and updates notice via watch_fd().
    let t1 = Instant::now();
    let act = panel.handle_key(b"x", 24, None);
    let x_elapsed = t1.elapsed();
    assert!(matches!(act, InboxAction::Redraw));
    assert!(
        x_elapsed.as_millis() < 20,
        "pressing 'x' blocked compositor thread for {x_elapsed:?}"
    );
    wait_worker_ready(&mut panel);
    assert!(
        panel
            .notice
            .as_deref()
            .is_some_and(|n| n.starts_with("Custom recipe")),
        "unexpected notice: {:?}",
        panel.notice
    );

    // 'n' opens form immediately and loads 47-harness PATH scan + Vault asynchronously.
    let t2 = Instant::now();
    let act = panel.handle_key(b"n", 24, None);
    let n_elapsed = t2.elapsed();
    assert!(matches!(act, InboxAction::Redraw));
    assert!(
        n_elapsed.as_millis() < 20,
        "pressing 'n' blocked compositor thread for {n_elapsed:?}"
    );
    wait_worker_ready(&mut panel);
    let AgentsMode::Form(f) = &panel.mode else {
        panic!("expected form mode")
    };
    assert!(
        f.harnesses
            .iter()
            .any(|h| h.status == "installed" || h.status == "available" || h.status == "registry"),
        "expected background harness scan to populate statuses"
    );

    // Save the profile, return to Profiles view, and verify 'e' also returns immediately.
    panel.handle_key(b"s", 24, None);
    panel.view = AgentsView::Profiles;
    let t3 = Instant::now();
    let act = panel.handle_key(b"e", 24, None);
    let e_elapsed = t3.elapsed();
    assert!(matches!(act, InboxAction::Redraw));
    assert!(
        e_elapsed.as_millis() < 20,
        "pressing 'e' blocked compositor thread for {e_elapsed:?}"
    );
    wait_worker_ready(&mut panel);
    assert!(matches!(panel.mode, AgentsMode::Form(_)));
}

#[test]
fn agents_panel_drop_cleanly_joins_worker_thread() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    let exited = panel.worker.exited_flag();
    assert!(!exited.load(Ordering::Acquire));
    panel.toggle(None, true);
    panel.handle_key(b"n", 24, None);
    drop(panel);
    assert!(
        exited.load(Ordering::Acquire),
        "AgentsPanel::drop must cleanly join its background worker thread"
    );
}

#[test]
fn agents_panel_leaderboard_view_loads_off_thread_and_renders_honor_and_retired() {
    let dir = tempfile::tempdir().unwrap();
    // Empty store: toggling Leaderboard via 'l' must NOT create personas/ directory.
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    let act = panel.handle_key(b"l", 24, None);
    assert!(matches!(act, InboxAction::Redraw));
    assert_eq!(panel.view, AgentsView::Leaderboard);
    wait_worker_ready(&mut panel);
    assert!(!panel.matrix_loading);
    assert!(panel.leaderboard_rows.is_empty());
    assert!(!dir.path().join("personas").exists());

    // Seed retained review aggregates and an unrated retired persona for rendering.
    {
        let store = crate::personas::store::PersonaStore::open(dir.path(), true).unwrap();
        let vet = store
            .create_persona("ag_111111111111", "regal_fleet", "account:501")
            .unwrap();
        let _retired = store
            .create_persona("ag_222222222222", "retired_scout", "account:501")
            .unwrap();
        store.db.execute(
            "UPDATE personas SET total_coins=26, evaluated_tickets=1, completed_tickets=1, last_review_score=5, status='eligible' WHERE persona_id=?1",
            [&vet.persona_id],
        ).unwrap();
    }

    // Cycle back to Profiles with 'l', then back to Leaderboard with 'l' (and check 'v' cycle too).
    panel.handle_key(b"l", 24, None);
    assert_eq!(panel.view, AgentsView::Profiles);
    panel.handle_key(b"l", 24, None);
    assert_eq!(panel.view, AgentsView::Leaderboard);
    wait_worker_ready(&mut panel);
    assert_eq!(panel.leaderboard_rows.len(), 2);

    let wide = panel.render(20, 110);
    let joined_wide: String = wide
        .rows
        .iter()
        .map(|r| r.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined_wide.contains("SCORE / TICKETS / RATING / COINS"),
        "{joined_wide}"
    );
    assert!(joined_wide.contains("regal_fleet"), "{joined_wide}");
    assert!(joined_wide.contains("5/5 / 1 / 26.0 / 26"), "{joined_wide}");
    assert!(!joined_wide.contains("TEAM"), "{joined_wide}");
    assert!(joined_wide.contains("retired_scout"), "{joined_wide}");
    assert!(joined_wide.contains("Eligible"), "{joined_wide}");
    assert!(joined_wide.contains("Retired"), "{joined_wide}");
    for r in &wide.rows {
        let line: String = r.iter().map(|s| s.text.as_str()).collect();
        assert!(
            line.chars().count() <= 110,
            "wide leaderboard overflow: {line}"
        );
    }

    for cols in [80usize, 44] {
        let narrow = panel.render(20, cols);
        for r in &narrow.rows {
            let line: String = r.iter().map(|s| s.text.as_str()).collect();
            assert!(
                line.chars().count() <= cols,
                "narrow leaderboard overflow at {cols}: {line}"
            );
        }
    }

    // Verify 'v' pivot from Leaderboard returns to Profiles.
    panel.handle_key(b"v", 24, None);
    assert_eq!(panel.view, AgentsView::Profiles);
}
