use super::form::{FormFocus, HarnessChoice};
use super::matrix::AgentsView;
use super::*;
use crate::bmux::providers::Endpoint;
use crate::bmux::Provider;

fn poll_until(panel: &mut AgentsPanel, mut pred: impl FnMut(&AgentsPanel) -> bool) {
    let wfd = panel.watch_fd();
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    for _ in 0..8 {
        if pred(panel) {
            return;
        }
        let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
        assert_eq!(rc, 1, "expected watch_fd readiness");
        let _ = panel.on_watch_ready();
    }
    assert!(pred(panel), "condition not satisfied after watch wakeups");
}

#[test]
fn external_agents_json_creation_and_edit_live_refresh_open_agents_tab() {
    // Fresh store: neither `inference/` nor `agents.json` exists yet.
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    assert!(panel.profiles.is_empty());
    let _ = panel.on_watch_ready();

    // External creation of first profile on fresh store wakes watch_fd and refreshes Agents tab.
    profiles::upsert_profile(
        dir.path(),
        AgentProfile {
            name: "ext-alpha".into(),
            harness: "codex".into(),
            connection: profiles::ConnectionMode::Direct,
            cwd: None,
            policy: None,
            keep: false,
        },
    )
    .unwrap();
    poll_until(&mut panel, |p| {
        p.profiles.iter().any(|pr| pr.name == "ext-alpha")
    });

    // Subsequent external edit to agents.json also live-refreshes open Agents tab.
    profiles::upsert_profile(
        dir.path(),
        AgentProfile {
            name: "ext-beta".into(),
            harness: "claude".into(),
            connection: profiles::ConnectionMode::Direct,
            cwd: None,
            policy: None,
            keep: false,
        },
    )
    .unwrap();
    poll_until(&mut panel, |p| p.profiles.len() == 2);
    assert!(panel.profiles.iter().any(|pr| pr.name == "ext-beta"));
}

#[test]
fn watch_fd_multiplexes_fs_events_while_worker_job_is_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    let _ = panel.on_watch_ready();

    // Pause worker and submit a CustomRecipe so worker has an active in-flight job.
    panel.worker.set_paused(true);
    panel.handle_key(b"x", 24, None);

    // While worker is still busy, write a new profile externally: watch_fd MUST NOT shadow it!
    profiles::upsert_profile(
        dir.path(),
        AgentProfile {
            name: "while-busy".into(),
            harness: "codex".into(),
            connection: profiles::ConnectionMode::Direct,
            cwd: None,
            policy: None,
            keep: false,
        },
    )
    .unwrap();
    poll_until(&mut panel, |p| {
        p.profiles.iter().any(|pr| pr.name == "while-busy")
    });

    // Now unpause worker and confirm CustomRecipe also completes cleanly on the same watch_fd.
    panel.worker.set_paused(false);
    poll_until(&mut panel, |p| {
        p.notice
            .as_deref()
            .is_some_and(|n| n.starts_with("Custom recipe"))
    });
}

#[test]
fn multi_lane_jobs_v_then_x_do_not_cancel_each_other_or_strand_loading() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);

    panel.worker.set_paused(true);
    panel.handle_key(b"v", 24, None);
    assert_eq!(panel.view, AgentsView::ByHarness);
    assert!(panel.matrix_loading);
    panel.handle_key(b"x", 24, None);
    panel.worker.set_paused(false);

    poll_until(&mut panel, |p| {
        !p.matrix_loading
            && p.notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Custom recipe"))
    });
}

#[test]
fn apply_loaded_meta_preserves_saved_keys_remaps_picker_and_guards_missing_provider() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = AgentsPanel::new(dir.path().to_path_buf());
    panel.toggle(None, true);
    panel.handle_key(b"n", 24, None);

    let AgentsMode::Form(form) = &mut panel.mode else {
        panic!("expected form");
    };
    // 1. User saves a Vault key interactively while LoadFormMeta is still in flight.
    form.provider_idx = Some(0);
    form.save_vault_key(dir.path(), "venice", "sk-test-secret-key-1234567890")
        .unwrap();
    assert!(form.keys.iter().any(|(k, _)| k == "venice"));

    // 2. User opens PickHarness and selects the 2nd harness by identity.
    let target_id = form.harnesses[1].id.clone();
    form.focus = FormFocus::PickHarness {
        query: String::new(),
        selected: 1,
    };

    // 3. Stale LoadFormMeta arrives with reversed harness order, empty keys snapshot,
    //    and missing "venice" provider (simulating provider removal).
    let reordered: Vec<HarnessChoice> = form.harnesses.iter().rev().cloned().collect();
    let expected_new_idx = reordered
        .iter()
        .position(|h| h.id == target_id)
        .unwrap();
    form.field = 5; // Action field in 6-field Proxy layout
    form.note = Some("User validation note".into());

    form.apply_loaded_meta(
        dir.path(),
        reordered,
        vec![Endpoint::builtin(Provider::OpenRouter)],
        Vec::new(), // stale pre-save empty keys
    );

    // Saved Vault key MUST survive stale empty snapshot.
    assert!(
        form.keys.iter().any(|(k, _)| k == "venice"),
        "locally saved Vault key was clobbered: {:?}",
        form.keys
    );
    // PickHarness selection MUST remap to the same harness identity.
    assert_eq!(
        form.focus,
        FormFocus::PickHarness {
            query: String::new(),
            selected: expected_new_idx
        }
    );
    // Missing provider MUST be flagged (preventing silent Direct downgrade) & field remapped 5->4.
    assert_eq!(form.missing_provider.as_deref(), Some("venice"));
    assert!(form.provider_idx.is_none());
    assert_eq!(form.field, 4);
    assert!(form.field < form.field_count());
    assert_eq!(form.note.as_deref(), Some("User validation note"));

    // 4. Reloading with "venice" present resolves missing_provider, remaps field 4->5,
    //    and preserves unrelated user note.
    let harnesses_copy = form.harnesses.clone();
    form.apply_loaded_meta(
        dir.path(),
        harnesses_copy,
        vec![
            Endpoint::builtin(Provider::Venice),
            Endpoint::builtin(Provider::OpenRouter),
        ],
        Vec::new(),
    );
    assert!(form.missing_provider.is_none());
    assert_eq!(form.provider_idx, Some(0));
    assert_eq!(form.field, 5);
    assert_eq!(form.note.as_deref(), Some("User validation note"));
}
