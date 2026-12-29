//! Process-wide bidirectional `BMPEER01` session pool (#131).
//!
//! Once *either* node opens an authenticated `WSS` or `SSH` cord, both nodes
//! register the live `MuxHandle` here and multiplex `Rpc` (`todo.sync`,
//! `todo.cluster_rpc`, `peer.alias_updated`) and `Msg` (`message.send`) frames
//! over the already-open bidirectional stream without dialing reverse `:8787`.
use super::mux::{MsgEnvelopeMeta, MuxHandle};
use super::transport_wss::{connect_peer, PeerDialMode};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, Notify};

const ALIAS_BROADCAST_QUEUE_CAP: usize = 64;

struct PoolInner {
    sessions: Mutex<HashMap<String, MuxHandle>>,
    changed: Arc<Notify>,
}

type AliasBroadcastMsg = (Vec<String>, Value);

static POOL: OnceLock<PoolInner> = OnceLock::new();
static SHARED_RT: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
static ALIAS_TX: OnceLock<Option<mpsc::Sender<AliasBroadcastMsg>>> = OnceLock::new();

fn pool() -> &'static PoolInner {
    POOL.get_or_init(|| PoolInner {
        sessions: Mutex::new(HashMap::new()),
        changed: Arc::new(Notify::new()),
    })
}

fn shared_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    let rt = SHARED_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("bm-peer-pool")
            .build()
            .map_err(|e| format!("cannot start peer mesh runtime: {e}"))
    });
    match rt {
        Ok(runtime) => Ok(runtime),
        Err(e) => Err(e.clone()),
    }
}

/// Shared lazy Tokio runtime for synchronous callers (`todo.sync`, `peer_api`),
/// avoiding per-RPC thread-pool creation/teardown overhead.
pub fn run_async<F, T>(fut: F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>> + Send,
    T: Send,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
            return tokio::task::block_in_place(|| handle.block_on(fut));
        }
        return std::thread::scope(|s| {
            s.spawn(|| shared_runtime()?.block_on(fut))
                .join()
                .unwrap_or_else(|_| Err("peer mesh async worker panicked".into()))
        });
    }
    shared_runtime()?.block_on(fut)
}

/// Register a live authenticated bidirectional `MuxHandle` (inbound or outbound)
/// keyed by the remote peer's canonical `node_id`.
pub fn register_session(handle: MuxHandle) {
    let peer_id = handle.peer_node_id().to_string();
    let p = pool();
    {
        let mut map = p.sessions.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(peer_id, handle);
    }
    p.changed.notify_waiters();
}

/// Remove a peer session when its transport closes (only if the handle still matches).
pub fn unregister_session(peer_node_id: &str) {
    let p = pool();
    {
        let mut map = p.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(peer_node_id).is_some_and(MuxHandle::is_closed) {
            map.remove(peer_node_id);
        }
    }
    p.changed.notify_waiters();
}

/// Force-remove a session by `node_id` (used on explicit shutdown or test teardown).
pub fn clear_session(peer_node_id: &str) {
    let p = pool();
    let mut map = p.sessions.lock().unwrap_or_else(|e| e.into_inner());
    map.remove(peer_node_id);
    p.changed.notify_waiters();
}

/// Look up an open bidirectional session for `peer_node_id`, pruning closed handles.
pub fn get_active(peer_node_id: &str) -> Option<MuxHandle> {
    let p = pool();
    let mut map = p.sessions.lock().unwrap_or_else(|e| e.into_inner());
    match map.get(peer_node_id) {
        Some(h) if !h.is_closed() => Some(h.clone()),
        Some(_) => {
            map.remove(peer_node_id);
            None
        }
        None => None,
    }
}

/// List all currently open `peer_node_id`s in the session pool.
pub fn active_peer_ids() -> Vec<String> {
    let p = pool();
    let mut map = p.sessions.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, h| !h.is_closed());
    map.keys().cloned().collect()
}

/// Subscribe to pool connect/disconnect events (register before inspecting state).
pub fn session_notify() -> Arc<Notify> {
    Arc::clone(&pool().changed)
}

/// Execute an RPC over an existing open bidirectional cord if available,
/// otherwise fall back to dialing `connect_peer(PeerDialMode::Auto)`.
pub async fn call_rpc(
    store_dir: &Path,
    peer_node_id: &str,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    if let Some(mux) = get_active(peer_node_id) {
        return mux.rpc(method, params, timeout).await;
    }
    let (mux, _transport, task) = connect_peer(store_dir, peer_node_id, PeerDialMode::Auto).await?;
    let res = mux.rpc(method, params, timeout).await;
    mux.shutdown();
    let _ = task.await;
    res
}

/// Deliver a structured `MuxChannel::Msg` over an existing open bidirectional cord if available,
/// otherwise fall back to `connect_peer(PeerDialMode::Auto)`.
pub async fn send_msg(
    store_dir: &Path,
    peer_node_id: &str,
    target: &str,
    sender: &str,
    text: &str,
    meta: MsgEnvelopeMeta,
    timeout: Duration,
) -> Result<(String, Value), String> {
    if let Some(mux) = get_active(peer_node_id) {
        let receipt = mux
            .send_msg_with_meta(target, sender, text, meta, timeout)
            .await?;
        return Ok(("pooled_cord".to_string(), receipt));
    }
    let (mux, transport, task) = connect_peer(store_dir, peer_node_id, PeerDialMode::Auto).await?;
    let receipt = mux
        .send_msg_with_meta(target, sender, text, meta, timeout)
        .await?;
    mux.shutdown();
    let _ = task.await;
    Ok((transport.to_string(), receipt))
}

async fn dispatch_alias_broadcast(peers: Vec<String>, payload: Value) {
    let mut tasks = Vec::with_capacity(peers.len());
    for peer_id in peers {
        if let Some(mux) = get_active(&peer_id) {
            let p = payload.clone();
            tasks.push(tokio::spawn(async move {
                let _ = mux.rpc("peer.alias_updated", p, Duration::from_secs(5)).await;
            }));
        }
    }
    for t in tasks {
        let _ = t.await;
    }
}

fn alias_broadcast_tx() -> Option<&'static mpsc::Sender<AliasBroadcastMsg>> {
    ALIAS_TX
        .get_or_init(|| {
            let rt = shared_runtime().ok()?;
            let (tx, mut rx) = mpsc::channel::<AliasBroadcastMsg>(ALIAS_BROADCAST_QUEUE_CAP);
            rt.spawn(async move {
                while let Some((peers, payload)) = rx.recv().await {
                    dispatch_alias_broadcast(peers, payload).await;
                }
            });
            Some(tx)
        })
        .as_ref()
}

/// Broadcast a local alias rename event (`peer.alias_updated`) over all active peer cords.
/// Genuinely non-blocking across both `current_thread`/`multi_thread` Tokio runtimes and sync callers.
pub fn broadcast_alias_updated(
    node_id: &str,
    run_id: &str,
    persona_id: Option<&str>,
    display_name: &str,
) {
    let peers = active_peer_ids();
    if peers.is_empty() {
        return;
    }
    let payload = json!({
        "node_id": node_id,
        "run_id": run_id,
        "persona_id": persona_id,
        "display_name": display_name,
    });
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(dispatch_alias_broadcast(peers, payload));
        return;
    }
    if let Some(tx) = alias_broadcast_tx() {
        let _ = tx.try_send((peers, payload));
    }
}
