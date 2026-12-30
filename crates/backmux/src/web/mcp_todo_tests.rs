//! Deterministic end-to-end tests for M1 Streamable HTTP `/mcp/todo` + MCP OAuth 2.1 (#201).
use crate::api::{self, CallerScope};
use crate::todo_panel::{TodoPanel, ViewTab};
use crate::web::api::{build_app_router, WebState};
use crate::web::auth::AuthStore;
use crate::web::events::EventHub;
use crate::web::manage::read_status_snapshot;
use crate::web::mcp_http::MCP_SESSION_HEADER;
use crate::web::state::{StatusTracker, WebStatusFile};
use axum::http::{header, StatusCode};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn setup_env() -> (tempfile::TempDir, PathBuf, PathBuf, WebState, String) {
    crate::http_client::ensure_ring_provider();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let proj = tmp.path().join("proj");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj.join(".git")).unwrap();
    super::state::WebConfigFile {
        todo_mcp_enabled: true,
        ..Default::default()
    }
    .save(&store)
    .unwrap();
    let (auth, op_tok, _) = AuthStore::load_or_create(&store, None, None).unwrap();
    let events = EventHub::new();
    let status = StatusTracker::new(&store, WebStatusFile::default());
    let state = WebState::new(
        store.clone(),
        proj.clone(),
        auth,
        events,
        false,
        vec![],
        false,
        status,
        Arc::new(tokio::sync::Notify::new()),
    );
    (tmp, store, proj, state, op_tok.unwrap())
}

fn open_seed_host(store: &Path, proj: &Path) -> api::Host {
    api::Host::open(api::Config {
        session_id: "http-seed".into(),
        store_dir: store.to_path_buf(),
        vault_path: Some(store.join("vault")),
        control: true,
        caller: CallerScope {
            operator: true,
            local_account: true,
            cwd: Some(proj.to_path_buf()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

fn seed_proposal_with_asset(store: &Path, proj: &Path) -> (i64, i64, String) {
    let mut host = open_seed_host(store, proj);
    let holder = host
        .call(
            "todo.create",
            json!({ "title": "Asset holder", "state": "Backlog" }),
            None,
        )
        .unwrap();
    let holder_id = holder.body["data"]["issue"]["id"].as_i64().unwrap();
    let text = "Architecture Evidence: outbound tunnel + OAuth 2.1 PKCE verified.";
    let up1 = host
        .call(
            "todo.upload",
            json!({ "id": holder_id, "name": "evidence.txt", "media_type": "text/plain", "size": text.len() }),
            None,
        )
        .unwrap();
    let asset = up1.body["data"]["asset"].as_str().unwrap().to_string();
    let up2 = host
        .call(
            "todo.upload",
            json!({
                "id": holder_id,
                "asset": asset,
                "offset": 0,
                "content": STANDARD.encode(text.as_bytes()),
            }),
            None,
        )
        .unwrap();
    let asset_url = up2.body["data"]["assetUrl"].as_str().unwrap().to_string();

    let p = host
        .call(
            "issue.create",
            json!({ "title": "Proposal: Remote ChatGPT Todo Connector", "priority": "high" }),
            None,
        )
        .unwrap();
    let prop_id = p.body["data"]["issue"]["id"].as_i64().unwrap();
    let _ = host
        .call(
            "issue.update",
            json!({ "id": prop_id, "action": "investigate", "note": "Inspected OAuth 2.1 requirements." }),
            None,
        )
        .unwrap();
    let _ = host
        .call(
            "issue.update",
            json!({
                "id": prop_id,
                "action": "propose",
                "note": format!("Review evidence at {asset_url}")
            }),
            None,
        )
        .unwrap();
    (prop_id, holder_id, asset_url)
}

fn wait_for_panel(panel: &mut TodoPanel) {
    let wfd = *panel.watch_fds().last().expect("worker wake fd");
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut pfd, 1, 5000) }, 1);
    assert!(panel.on_ready(0));
}

fn pkce_pair(seed: &str) -> (String, String) {
    let verifier = format!("pkce_verifier_{seed}_0123456789abcdefghijklmnopqrstuvwxyzABCD");
    let mut sha = Sha256::new();
    sha.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(sha.finalize());
    (verifier, challenge)
}

async fn mint_pkce_oauth_token(
    client: &reqwest::Client,
    base: &str,
    client_id: &str,
    redirect_uri: &str,
    op_tok: &str,
    seed: &str,
) -> Value {
    let (verifier, challenge) = pkce_pair(seed);
    let auth_url = reqwest::Url::parse_with_params(
        &format!("{base}/oauth/authorize"),
        &[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("scope", "todo:read todo:write todo:decide"),
            ("state", "st-123"),
        ],
    )
    .unwrap();
    let auth_get = client.get(auth_url).send().await.unwrap();
    assert_eq!(auth_get.status(), StatusCode::OK);
    let html = auth_get.text().await.unwrap();
    let marker = "name=\"consent_id\" value=\"";
    let start = html.find(marker).expect("consent_id in HTML") + marker.len();
    let end = html[start..].find('"').unwrap() + start;
    let consent_id = &html[start..end];

    let form_body = format!("consent_id={consent_id}&operator_token={op_tok}&decision=approve");
    let auth_post = client
        .post(format!("{base}/oauth/authorize"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
        .unwrap();
    assert_eq!(auth_post.status(), StatusCode::SEE_OTHER);
    let loc = auth_post
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    let parsed = reqwest::Url::parse(loc).unwrap();
    let code = parsed
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned())
        .expect("redirect code");

    let encoded_redir = reqwest::Url::parse("http://x")
        .unwrap()
        .query_pairs_mut()
        .append_pair("u", redirect_uri)
        .finish()
        .query()
        .unwrap()
        .strip_prefix("u=")
        .unwrap()
        .to_string();
    let tok_body = format!(
        "grant_type=authorization_code&code={code}&redirect_uri={encoded_redir}&client_id={client_id}&code_verifier={verifier}"
    );
    let tok_resp = client
        .post(format!("{base}/oauth/token"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(tok_body)
        .send()
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), StatusCode::OK);
    tok_resp.json().await.unwrap()
}

#[tokio::test]
async fn http_todo_mcp_oauth_discovery_pkce_isolation_revocation_and_reconnect() {
    let (_tmp, store, proj, state, op_tok) = setup_env();
    let (prop_id, holder_id, asset_url) = seed_proposal_with_asset(&store, &proj);

    let app = build_app_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // 1. Unauthenticated /mcp/todo returns 401 with RFC 9728 WWW-Authenticate metadata URL.
    let unauth = client
        .post(format!("{base}/mcp/todo"))
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let www_auth = unauth
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        www_auth.contains("/.well-known/oauth-protected-resource"),
        "{www_auth}"
    );

    // 2. Browser session cookie login NEVER grants access to /mcp/todo (separate auth!).
    let login = client
        .post(format!("{base}/api/auth/login"))
        .header("Origin", &base)
        .header("Host", addr.to_string())
        .json(&json!({ "token": op_tok }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let cookie_only_mcp = client
        .post(format!("{base}/mcp/todo"))
        .header(header::COOKIE, &cookie)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(cookie_only_mcp.status(), StatusCode::UNAUTHORIZED);

    // 3. OAuth 2.1 Protected Resource + Authorization Server discovery & Dynamic Registration.
    let prm: Value = client
        .get(format!("{base}/.well-known/oauth-protected-resource"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prm["resource"], format!("{base}/mcp/todo"));
    let asm: Value = client
        .get(format!("{base}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));

    let bad_reg = client
        .post(asm["registration_endpoint"].as_str().unwrap())
        .json(&json!({ "client_name": "Evil", "redirect_uris": ["http://evil.example.com/cb"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_reg.status(), StatusCode::BAD_REQUEST);

    let redirect_uri = "https://chatgpt.com/connector_platform_oauth_redirect";
    let reg: Value = client
        .post(asm["registration_endpoint"].as_str().unwrap())
        .json(&json!({ "client_name": "ChatGPT", "redirect_uris": [redirect_uri] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let client_id = reg["client_id"].as_str().unwrap();

    // Plain PKCE must be rejected (S256 mandatory).
    let plain_url = reqwest::Url::parse_with_params(
        &format!("{base}/oauth/authorize"),
        &[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            (
                "code_challenge",
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEF",
            ),
            ("code_challenge_method", "plain"),
        ],
    )
    .unwrap();
    let plain_pkce = client.get(plain_url).send().await.unwrap();
    assert_eq!(plain_pkce.status(), StatusCode::BAD_REQUEST);

    // 4. Mint PKCE OAuth token & prove plaintext token never hits disk.
    let tok_json =
        mint_pkce_oauth_token(&client, &base, client_id, redirect_uri, &op_tok, "g1").await;
    let access_tok = tok_json["access_token"].as_str().unwrap().to_string();
    let refresh_tok = tok_json["refresh_token"].as_str().unwrap().to_string();
    let on_disk = fs::read_to_string(store.join("web").join("mcp_oauth_tokens.json")).unwrap();
    assert!(!on_disk.contains(&access_tok) && !on_disk.contains(&refresh_tok));
    assert_eq!(
        fs::metadata(store.join("web").join("mcp_oauth_tokens.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // 5. Prove Todo OAuth token CANNOT access full /mcp broker or /api/action!
    let full_broker = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&access_tok)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(full_broker.status(), StatusCode::UNAUTHORIZED);

    // 6. Execute full M1 workflow over Streamable HTTP /mcp/todo:
    let init = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&access_tok)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "ChatGPT" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init.status(), StatusCode::OK);
    let sid = init
        .headers()
        .get(MCP_SESSION_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let find_res: Value = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&access_tok)
        .header(MCP_SESSION_HEADER, &sid)
        .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"todo_find","arguments":{"state":"proposed"}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        find_res["result"]["structuredContent"]["data"]["issues"][0]["id"],
        prop_id
    );

    let att_res: Value = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&access_tok)
        .header(MCP_SESSION_HEADER, &sid)
        .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"todo_read_attachment","arguments":{"id":holder_id,"url":asset_url}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(att_res["result"]["structuredContent"]["data"]["text"]
        .as_str()
        .unwrap()
        .contains("Architecture Evidence"));

    let decide_res: Value = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&access_tok)
        .header(MCP_SESSION_HEADER, &sid)
        .json(&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"todo_decide","arguments":{"id":prop_id,"decision":"approve","revision":1,"note":"Approved over HTTP OAuth"}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        decide_res["result"]["structuredContent"]["data"]["issue"]["state"],
        "approved"
    );

    let create_res: Value = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&access_tok)
        .header(MCP_SESSION_HEADER, &sid)
        .json(&json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"todo_create","arguments":{"title":"HTTP Follow-up","related":prop_id,"blockedBy":prop_id}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let followup_id = create_res["result"]["structuredContent"]["data"]["issue"]["id"]
        .as_i64()
        .unwrap();

    // 7. Refresh token rotation + revocation + reconnect!
    let rot_resp: Value = client
        .post(format!("{base}/oauth/token"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!(
            "grant_type=refresh_token&refresh_token={refresh_tok}&client_id={client_id}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let rotated_at = rot_resp["access_token"].as_str().unwrap().to_string();
    // Replaying old refresh_token fails.
    let replay_rt = client
        .post(format!("{base}/oauth/token"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!(
            "grant_type=refresh_token&refresh_token={refresh_tok}&client_id={client_id}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_rt.status(), StatusCode::BAD_REQUEST);

    let rev = client
        .post(format!("{base}/oauth/revoke"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("token={rotated_at}&client_id={client_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), StatusCode::OK);

    let after_revoke = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(&rotated_at)
        .header(MCP_SESSION_HEADER, &sid)
        .json(&json!({"jsonrpc":"2.0","id":6,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);

    let tok2 = mint_pkce_oauth_token(&client, &base, client_id, redirect_uri, &op_tok, "g2").await;
    let access_tok2 = tok2["access_token"].as_str().unwrap();
    let reconn: Value = client
        .post(format!("{base}/mcp/todo"))
        .bearer_auth(access_tok2)
        .json(&json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"todo_show","arguments":{"id":followup_id}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let reconn_body: Value =
        serde_json::from_str(reconn["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reconn_body["status"], "ok");
    assert!(reconn_body["data"]["related"]
        .as_array()
        .unwrap()
        .contains(&json!(prop_id)));

    let snap = read_status_snapshot(&store, Some(&proj));
    assert_eq!(snap["todo_mcp"]["enabled"], true);
    assert_eq!(snap["todo_mcp"]["path"], "/mcp/todo");
    assert_eq!(snap["todo_mcp"]["active_oauth_grants"], 1);

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    wait_for_panel(&mut panel);
    panel.tab = ViewTab::Issues;
    panel.selected_id = Some(followup_id);
    panel.refresh();
    wait_for_panel(&mut panel);
    let fv = panel.show_cache.get(&followup_id).unwrap();
    assert_eq!(fv["events"][0]["actor"]["name"], "ChatGPT", "{fv}");
    assert!(fv["blocked_by"]
        .as_array()
        .unwrap()
        .contains(&json!(prop_id)));

    srv.abort();
    let _ = srv.await;
}

#[path = "mcp_oauth_regression_tests.rs"]
mod regression;
