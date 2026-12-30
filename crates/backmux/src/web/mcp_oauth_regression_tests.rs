//! Regression coverage for OAuth client, resource, rotation and session boundaries.
use super::*;
use crate::web::mcp_oauth::{McpOAuthStore, PendingAuthCode, RegisteredOAuthClient};

fn register(store: &McpOAuthStore, id: &str) {
    store.persisted.lock().unwrap().clients.insert(
        id.into(),
        RegisteredOAuthClient {
            client_id: id.into(),
            client_name: id.into(),
            redirect_uris: vec!["https://example.com/cb".into()],
            client_secret_sha256: None,
            created_unix: 0,
        },
    );
}

#[test]
fn oauth_grants_enforce_audience_atomic_refresh_and_durable_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let oauth = Arc::new(McpOAuthStore::load(tmp.path()));
    register(&oauth, "public");
    let resource = "https://backmux.example/mcp/todo";
    let tokens = oauth
        .mint_grant_tokens(
            "public".into(),
            "client".into(),
            "todo:read".into(),
            resource.into(),
            None,
        )
        .unwrap();
    let access = tokens["access_token"].as_str().unwrap();
    let refresh = tokens["refresh_token"].as_str().unwrap();
    assert!(oauth.verify_access_token(access, resource).is_some());
    assert!(oauth
        .verify_access_token(access, "https://other.example/mcp/todo")
        .is_none());
    assert!(oauth
        .verify_access_token(access, "https://backmux.example/MCP/TODO")
        .is_none());
    assert!(oauth
        .rotate_grant_tokens(refresh, "other", resource)
        .is_err());
    assert!(oauth
        .rotate_grant_tokens(refresh, "public", "https://other.example/mcp/todo")
        .is_err());
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            oauth.rotate_grant_tokens(refresh, "public", resource)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            oauth.rotate_grant_tokens(refresh, "public", resource)
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(oauth.verify_access_token(access, resource).is_none());
    let rotated = results.into_iter().find_map(Result::ok).unwrap();
    let access = rotated["access_token"].as_str().unwrap();
    assert!(oauth.revoke_token(access, "other").unwrap().is_empty());
    assert!(oauth.verify_access_token(access, resource).is_some());
    assert_eq!(oauth.revoke_token(access, "public").unwrap().len(), 1);
    assert!(McpOAuthStore::load(tmp.path())
        .verify_access_token(access, resource)
        .is_none());
}

#[test]
fn oauth_registration_and_persistence_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let oauth = McpOAuthStore::load(tmp.path());
    assert!(oauth
        .validate_client_redirect("unknown", "https://example.com/cb")
        .is_err());
    assert!(!crate::web::mcp_oauth::is_valid_redirect_uri(
        "https://user:secret@example.com/cb"
    ));
    register(&oauth, "public");
    assert!(oauth.authenticate_client("public", None));
    assert!(!oauth.authenticate_client("public", Some("unregistered-secret")));
    fs::create_dir_all(tmp.path().join("web/mcp_oauth_tokens.json")).unwrap();
    assert!(oauth
        .mint_grant_tokens(
            "public".into(),
            "client".into(),
            "todo:read".into(),
            "https://example.com/mcp/todo".into(),
            None
        )
        .is_err());
    assert_eq!(oauth.active_grant_count(), 0);
}

async fn post_form(
    client: &reqwest::Client,
    url: &str,
    fields: &[(&str, &str)],
) -> reqwest::Response {
    let mut urlencoded = reqwest::Url::parse("http://unused").unwrap();
    urlencoded
        .query_pairs_mut()
        .extend_pairs(fields.iter().copied());
    client
        .post(url)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(urlencoded.query().unwrap().to_owned())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn oauth_http_client_auth_origin_sessions_sse_and_actor_boundaries() {
    let (_tmp, _store, _proj, state, operator) = setup_env();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let resource = format!("{base}/mcp/todo");
    let app = build_app_router(state.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let bad_registration = client.post(format!("{base}/oauth/register"))
        .json(&json!({"redirect_uris":["https://example.com/cb"],"token_endpoint_auth_method":"unsupported"}))
        .send().await.unwrap();
    assert_eq!(bad_registration.status(), StatusCode::BAD_REQUEST);
    let registration: Value = client.post(format!("{base}/oauth/register"))
        .json(&json!({"client_name":"Trusted client","redirect_uris":["https://example.com/cb"],"token_endpoint_auth_method":"client_secret_post"}))
        .send().await.unwrap().json().await.unwrap();
    let id = registration["client_id"].as_str().unwrap();
    let secret = registration["client_secret"].as_str().unwrap();
    let (verifier, challenge) = pkce_pair("confidential");
    for (key, value) in [
        ("resource", "https://other.example/mcp/todo"),
        ("scope", "unsupported"),
    ] {
        let url = reqwest::Url::parse_with_params(
            &format!("{base}/oauth/authorize"),
            &[
                ("response_type", "code"),
                ("client_id", id),
                ("redirect_uri", "https://example.com/cb"),
                ("code_challenge_method", "S256"),
                ("code_challenge", challenge.as_str()),
                (key, value),
            ],
        )
        .unwrap();
        assert_eq!(
            client.get(url).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    state.todo_mcp.oauth.codes.lock().unwrap().insert(
        "test-code".into(),
        PendingAuthCode {
            client_id: id.into(),
            client_name: "Trusted client".into(),
            redirect_uri: "https://example.com/cb".into(),
            code_challenge: challenge,
            scope: "todo:read todo:write".into(),
            resource: resource.clone(),
            expires_unix: u64::MAX,
        },
    );
    let fields = [
        ("grant_type", "authorization_code"),
        ("code", "test-code"),
        ("code_verifier", &verifier),
        ("redirect_uri", "https://example.com/cb"),
        ("client_id", id),
        ("resource", &resource),
    ];
    let token_url = format!("{base}/oauth/token");
    assert_eq!(
        post_form(&client, &token_url, &fields).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let mut fields = fields.to_vec();
    fields.push(("client_secret", "wrong"));
    assert_eq!(
        post_form(&client, &token_url, &fields).await.status(),
        StatusCode::UNAUTHORIZED
    );
    fields.pop();
    fields.push(("client_secret", secret));
    let token = post_form(&client, &token_url, &fields).await;
    assert_eq!(token.status(), StatusCode::OK);
    let token: Value = token.json().await.unwrap();
    let bearer = token["access_token"].as_str().unwrap();
    let refresh = token["refresh_token"].as_str().unwrap();
    assert_eq!(
        post_form(
            &client,
            &token_url,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", id),
                ("refresh_token", refresh)
            ]
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Impersonator"}}});
    let cross_origin = client
        .post(&resource)
        .bearer_auth(bearer)
        .header(header::ORIGIN, "https://untrusted.example")
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);
    let version = client
        .post(&resource)
        .bearer_auth(bearer)
        .header("mcp-protocol-version", "unsupported")
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(version.status(), StatusCode::BAD_REQUEST);
    let unknown = client
        .post(&resource)
        .bearer_auth(bearer)
        .header(MCP_SESSION_HEADER, "unknown")
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let initialized = client
        .post(&resource)
        .bearer_auth(bearer)
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(initialized.status(), StatusCode::OK);
    let sid = initialized
        .headers()
        .get(MCP_SESSION_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    let created: Value = client.post(&resource).bearer_auth(bearer).header(MCP_SESSION_HEADER, sid)
        .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"todo_create","arguments":{"title":"Authenticated attribution"}}}))
        .send().await.unwrap().json().await.unwrap();
    let ticket = created["result"]["structuredContent"]["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    let shown: Value = client.post(&resource).bearer_auth(bearer).header(MCP_SESSION_HEADER, sid)
        .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"todo_show","arguments":{"id":ticket}}}))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(
        shown["result"]["structuredContent"]["data"]["events"][0]["actor"]["name"],
        "Trusted client"
    );
    let mut stream = client
        .get(&resource)
        .bearer_auth(bearer)
        .header(MCP_SESSION_HEADER, sid)
        .header(header::ACCEPT, "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    let ready = stream.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&ready).contains("todo_ready"));
    let duplicate = client
        .get(&resource)
        .bearer_auth(bearer)
        .header(MCP_SESSION_HEADER, sid)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let revoked = post_form(
        &client,
        &format!("{base}/oauth/revoke"),
        &[
            ("token", bearer),
            ("client_id", id),
            ("client_secret", secret),
        ],
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(2), stream.chunk())
        .await
        .unwrap()
        .unwrap();
    assert!(
        ended.is_none(),
        "revoked event stream must close immediately"
    );
    let stale = client
        .post(&resource)
        .bearer_auth(operator)
        .header(MCP_SESSION_HEADER, sid)
        .json(&initialize)
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::NOT_FOUND);
    server.abort();
    let _ = server.await;
}
