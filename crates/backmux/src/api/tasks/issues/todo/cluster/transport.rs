//! Peer RPC transport adapter for `backmux todo` clustering.
//!
//! In production, routes `todo.*` RPCs across `peer_mesh::connect_peer`
//! (`WSS <-> SSH` failover) and injects `_remote_cwd` from `TrustedPeer`.
//! In unit tests, an optional thread-local mock router simulates full 3-node
//! partitions, link drops, and competing promotions deterministically.
use crate::peer_mesh::roster::PeerRoster;
use crate::peer_mesh::transport_wss::{connect_peer, PeerDialMode};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

#[cfg(test)]
pub(super) type TestRpcHook =
    dyn Fn(&str, &str, Value) -> std::result::Result<Value, String> + 'static;

#[cfg(test)]
thread_local! {
    static TEST_HOOK: std::cell::RefCell<Option<Box<TestRpcHook>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(in crate::api::tasks::issues::todo) fn has_test_rpc_hook() -> bool {
    TEST_HOOK.with(|cell| cell.borrow().is_some())
}

#[cfg(test)]
pub(super) fn with_test_rpc_hook<R>(
    hook: impl Fn(&str, &str, Value) -> std::result::Result<Value, String> + 'static,
    f: impl FnOnce() -> R,
) -> R {
    TEST_HOOK.with(|cell| {
        let prev = cell.borrow_mut().replace(Box::new(hook));
        let out = f();
        *cell.borrow_mut() = prev;
        out
    })
}

/// Invoke a `todo.*` RPC on a trusted peer over `BMPEER01` (`WSS <-> SSH` failover).
pub(in crate::api::tasks::issues::todo) fn call_peer_todo(
    store_dir: &Path,
    peer_id_or_alias: &str,
    remote_cwd: Option<&str>,
    method: &str,
    mut params: Value,
) -> std::result::Result<Value, String> {
    #[cfg(test)]
    {
        let mocked = TEST_HOOK.with(|cell| {
            let borrow = cell.borrow();
            borrow.as_ref().map(|h| h(peer_id_or_alias, method, params.clone()))
        });
        if let Some(res) = mocked {
            return res;
        }
    }
    if store_dir.as_os_str().is_empty() {
        return Err("no local Backmux store for peer RPC".into());
    }
    let roster = PeerRoster::load(store_dir)?;
    let peer = roster
        .resolve_trusted(peer_id_or_alias)
        .ok_or_else(|| format!("unknown or untrusted todo peer '{peer_id_or_alias}'"))?;
    if !peer.capabilities.todo_sync {
        return Err(format!("peer '{}' lacks todo_sync capability", peer.alias));
    }
    if let Some(cwd) = remote_cwd.or(peer.remote_cwd.as_deref()) {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("_remote_cwd".into(), Value::String(cwd.to_string()));
        }
    }
    let store_buf = store_dir.to_path_buf();
    let peer_node = peer.node_id.clone();
    let method_s = method.to_string();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("cannot start todo cluster runtime: {e}"))?;
    rt.block_on(async move {
        let (mux, _transport, task) =
            connect_peer(&store_buf, &peer_node, PeerDialMode::Auto).await?;
        let res = mux.rpc(&method_s, params, Duration::from_secs(30)).await;
        mux.shutdown();
        let _ = task.await;
        res
    })
}
