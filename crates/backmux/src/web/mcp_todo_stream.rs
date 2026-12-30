//! Session-bound Todo notifications, cancelled on expiration, revocation, or deletion.
use super::*;
use axum::body::{Body, Bytes};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};

struct StreamLease(Arc<AtomicBool>);
impl Drop for StreamLease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn session_live(state: &WebState, sid: &str, ident: &TodoBearerIdentity) -> bool {
    if !WebConfigFile::load(&state.store_dir).todo_mcp_enabled {
        return false;
    }
    state
        .todo_mcp
        .sessions
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(sid)
        .is_some_and(|session| {
            session.grant_id == ident.grant_id
                && session.role == ident.role
                && session.last_used.elapsed() < SESSION_TTL
        })
}

pub(super) async fn todo_mcp_get_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    let mut auth_changes = state.todo_mcp.oauth.subscribe_changes();
    let mut session_changes = state.todo_mcp.changes.subscribe();
    let mut events = state.events.subscribe();
    if !WebConfigFile::load(&state.store_dir).todo_mcp_enabled {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Todo MCP HTTP endpoint is disabled.",
        )
            .into_response();
    }
    let Some(ident) = verify_todo_mcp_bearer(&state, &headers) else {
        return unauthorized_mcp_response(&state, &headers);
    };
    let Some(sid) = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
    else {
        return (
            StatusCode::BAD_REQUEST,
            "Initialize an MCP session before opening its event stream.",
        )
            .into_response();
    };
    let active = {
        let sessions = state
            .todo_mcp
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(session) = sessions.get(&sid) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if session.last_used.elapsed() >= SESSION_TTL {
            return StatusCode::NOT_FOUND.into_response();
        }
        if session.grant_id != ident.grant_id || session.role != ident.role {
            return StatusCode::FORBIDDEN.into_response();
        }
        Arc::clone(&session.stream_active)
    };
    if active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return (
            StatusCode::CONFLICT,
            "This MCP session already has an event stream.",
        )
            .into_response();
    }
    let lease = StreamLease(active);
    let expires_in = ident
        .expires_unix
        .map(|deadline| deadline.saturating_sub(super::super::mcp_oauth::unix_now()))
        .unwrap_or(SESSION_TTL.as_secs());
    let stream = async_stream::stream! {
        let _lease = lease;
        let expiry = tokio::time::sleep(std::time::Duration::from_secs(expires_in));
        tokio::pin!(expiry);
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/backmux/todo_ready"});
        yield Ok::<_, Infallible>(Bytes::from(format!("event: message\ndata: {ready}\n\n")));
        loop {
            tokio::select! {
                _ = &mut expiry => break,
                result = auth_changes.changed() => {
                    if result.is_err() || verify_todo_mcp_bearer(&state, &headers).is_none() { break; }
                }
                result = session_changes.changed() => {
                    if result.is_err() || !session_live(&state, &sid, &ident) { break; }
                }
                result = events.recv() => {
                    let Ok(event) = result else { break; };
                    if !session_live(&state, &sid, &ident) || verify_todo_mcp_bearer(&state, &headers).is_none() { break; }
                    if event.kind != "tracker" { continue; }
                    // A coalesced invalidation contains no other project's state or event payload.
                    let message = json!({"jsonrpc": "2.0", "method": "notifications/backmux/todo_change"});
                    yield Ok(Bytes::from(format!("event: message\ndata: {message}\n\n")));
                }
            }
        }
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}
