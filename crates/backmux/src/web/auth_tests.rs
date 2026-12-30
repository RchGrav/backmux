use super::*;
use axum::http::header;
use std::net::IpAddr;

#[test]
fn exchange_code_is_single_use() {
    let store = AuthStore {
        store_dir: None,
        operator_hash: sha256_bytes(b"op-token-example"),
        viewer_hash: None,
        sessions: Mutex::new(HashMap::new()),
        sessions_path: None,
        codes: Mutex::new(HashMap::new()),
        mcp_keys: Mutex::new(HashMap::new()),
        operator_token_path: None,
        viewer_token_path: None,
    };
    let code = store.create_exchange_code(Role::Operator);
    assert_eq!(code.len(), 64);
    assert_eq!(store.redeem_exchange_code(&code), Some(Role::Operator));
    assert_eq!(store.redeem_exchange_code(&code), None);
    assert_eq!(store.redeem_exchange_code("nonexistent"), None);
}

#[test]
fn sessions_persist_across_reload_slide_and_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let (store1, _, _) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
    let sid = store1.create_session(Role::Operator);
    let path = dir.path().join("web").join("sessions.json");
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(
        !raw.contains(&sid),
        "raw session id must never be stored on disk"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // Reload simulates server restart.
    let (store2, _, _) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        format!("{SESSION_COOKIE}={sid}").parse().unwrap(),
    );
    assert_eq!(store2.session_role(&hdrs), Some(Role::Operator));

    // Near-expiry session slides forward on access.
    let digest = sha256_bytes(sid.as_bytes());
    let old_exp = unix_now() + 120;
    store2
        .sessions
        .lock()
        .unwrap()
        .get_mut(&digest)
        .unwrap()
        .expires_unix = old_exp;
    assert_eq!(store2.session_role(&hdrs), Some(Role::Operator));
    let new_exp = store2
        .sessions
        .lock()
        .unwrap()
        .get(&digest)
        .unwrap()
        .expires_unix;
    assert!(new_exp > old_exp + 3600);

    // Revocation persists across restart.
    store2.revoke_session(&sid);
    let (store3, _, _) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
    assert_eq!(store3.session_role(&hdrs), None);
}

#[test]
fn loopback_bootstrap_csrf_step_up_and_agent_fencing() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _, _) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
    let lo: IpAddr = "127.0.0.1".parse().unwrap();

    let mut nav = HeaderMap::new();
    nav.insert(header::HOST, "127.0.0.1:8787".parse().unwrap());
    nav.insert(
        header::ACCEPT,
        "text/html,application/xhtml+xml".parse().unwrap(),
    );
    nav.insert("sec-fetch-site", "none".parse().unwrap());
    nav.insert("sec-fetch-mode", "navigate".parse().unwrap());
    assert!(can_auto_bootstrap_loopback(
        true,
        false,
        Some(lo),
        Some(lo),
        &nav
    ));
    assert!(!can_auto_bootstrap_loopback(
        false,
        false,
        Some(lo),
        Some(lo),
        &nav
    ));
    assert!(!can_auto_bootstrap_loopback(
        true,
        true,
        Some(lo),
        Some(lo),
        &nav
    ));
    assert!(!can_auto_bootstrap_loopback(
        true,
        false,
        Some("203.0.113.9".parse().unwrap()),
        Some(lo),
        &nav
    ));
    assert!(!can_auto_bootstrap_loopback(
        true,
        false,
        Some(lo),
        Some("203.0.113.9".parse().unwrap()),
        &nav
    ));

    for hdr in [
        "x-forwarded-for",
        "forwarded",
        "x-real-ip",
        "x-forwarded-host",
        "x-forwarded-proto",
        "via",
    ] {
        let mut fwd = nav.clone();
        fwd.insert(hdr, "127.0.0.1".parse().unwrap());
        assert!(
            !can_auto_bootstrap_loopback(true, false, Some(lo), Some(lo), &fwd),
            "header {hdr} must block loopback auto"
        );
    }

    let mut rebind = nav.clone();
    rebind.insert(header::HOST, "evil.example:8787".parse().unwrap());
    assert!(!can_auto_bootstrap_loopback(
        true,
        false,
        Some(lo),
        Some(lo),
        &rebind
    ));

    let mut xsite = nav.clone();
    xsite.insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert!(!can_auto_bootstrap_loopback(
        true,
        false,
        Some(lo),
        Some(lo),
        &xsite
    ));

    let (sid, csrf) = store.create_session_with_origin(Role::Operator, AuthOrigin::LoopbackAuto);
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        format!("{SESSION_COOKIE}={sid}").parse().unwrap(),
    );
    assert!(store.verify_mutation_csrf(&hdrs).is_err());
    assert!(store.require_step_up(&hdrs).is_err());

    hdrs.insert(CSRF_HEADER, csrf.parse().unwrap());
    assert!(store.verify_mutation_csrf(&hdrs).is_ok());

    let (v_sid, _) = store.create_session_with_origin(Role::Operator, AuthOrigin::VerifiedOperator);
    let mut v_hdrs = HeaderMap::new();
    v_hdrs.insert(
        header::COOKIE,
        format!("{SESSION_COOKIE}={v_sid}").parse().unwrap(),
    );
    assert!(store.require_step_up(&v_hdrs).is_ok());

    // Pending 2FA session does not grant authenticated role.
    let (p_sid, _) =
        store.create_session_with_origin(Role::Operator, AuthOrigin::PendingWebAuthn2fa);
    let mut p_hdrs = HeaderMap::new();
    p_hdrs.insert(
        header::COOKIE,
        format!("{SESSION_COOKIE}={p_sid}").parse().unwrap(),
    );
    assert_eq!(store.session_role(&p_hdrs), None);
    assert!(store.has_pending_2fa(&p_hdrs));

    // Agent-origin approval fence.
    let mut ag = HeaderMap::new();
    ag.insert(AGENT_HEADER, "1".parse().unwrap());
    assert!(is_agent_approval_blocked(
        &ag,
        "issue.update",
        &serde_json::json!({"action": "approve"})
    ));
    assert!(is_agent_approval_blocked(
        &ag,
        "todo.update",
        &serde_json::json!({"action": "state", "state": "Done"})
    ));
    assert!(!is_agent_approval_blocked(
        &ag,
        "todo.status",
        &serde_json::json!({})
    ));
    assert!(is_step_up_action("vault.get", &serde_json::json!({})));
    assert!(is_step_up_action(
        "todo.unlock",
        &serde_json::json!({"force": true})
    ));
    assert!(!is_step_up_action("todo.unlock", &serde_json::json!({})));
}

#[test]
fn paired_device_cookie_and_bearer_revoke_without_affecting_viewer() {
    let dir = tempfile::tempdir().unwrap();
    let (auth, _, viewer) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
    let (device, secret) =
        super::super::pairing::record_paired_device(dir.path(), "Desktop", "direct-https-browser")
            .unwrap();
    let (sid, _) = auth.create_paired_device_session(Role::Operator, &device.device_id);
    let mut cookie = HeaderMap::new();
    cookie.insert("cookie", format!("{SESSION_COOKIE}={sid}").parse().unwrap());
    let mut bearer = HeaderMap::new();
    bearer.insert(
        "authorization",
        format!("Bearer bm_pair_{}:{}", device.device_id, *secret)
            .parse()
            .unwrap(),
    );
    assert_eq!(auth.session_role(&cookie), Some(Role::Operator));
    assert_eq!(auth.session_role(&bearer), Some(Role::Operator));
    super::super::pairing::revoke_paired_device(dir.path(), None, &device.device_id).unwrap();
    assert_eq!(auth.session_role(&cookie), None);
    assert_eq!(auth.session_role(&bearer), None);
    assert_eq!(auth.verify_token(&viewer.unwrap()), Some(Role::Viewer));
}
