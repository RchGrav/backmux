//! Typed `peer.*` API / MCP handlers backed by `crate::peer_mesh`.
use super::native::Runner;
use super::reply::Reply;
use crate::peer_mesh::identity::NodeIdentity;
use crate::peer_mesh::mux::MsgEnvelopeMeta;
use crate::peer_mesh::roster::{ApprovedJoinCard, InviteBundle, PeerCapabilities, PeerRoster};
use crate::peer_mesh::session_pool;
use crate::peer_mesh::transport_ssh::{handle_ssh_exchange, join_over_ssh, SshExchangeCard};
use crate::peer_mesh::transport_wss::{claim_approved_join, connect_peer, join_over_https, PeerDialMode};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

fn run_rt<F: std::future::Future<Output = Result<T, String>>, T>(fut: F) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("cannot start peer runtime: {e}"))?;
    rt.block_on(fut)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn local_wss_url(store_dir: &Path) -> Option<String> {
    let p = store_dir.join("web").join("status.json");
    let raw = std::fs::read_to_string(p).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let u = val["local_url"].as_str()?;
    Some(format!(
        "{}/ws/peer",
        u.replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1)
            .trim_end_matches('/')
    ))
}

fn local_lan_ca_pem(store_dir: &Path) -> Option<String> {
    std::fs::read_to_string(store_dir.join("web").join("lan_ca.crt"))
        .ok()
        .filter(|s| s.contains("BEGIN CERTIFICATE"))
}

impl Runner<'_> {
    /// Attempt cross-node `message.send` delivery over `BMPEER01` when `recipient@peer`
    /// matches a trusted peer with `messaging` capability. Returns `Ok(None)` when not a peer.
    pub(crate) fn try_peer_mesh_message(
        &self,
        target: &str,
        text: &str,
    ) -> Option<Result<Value, Reply>> {
        let (recipient, peer_name) = target.split_once('@')?;
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() || recipient.trim().is_empty() || peer_name.trim().is_empty() {
            return None;
        }
        let roster = PeerRoster::load(store).ok()?;
        let peer = roster.resolve_trusted(peer_name)?;
        if !peer.capabilities.messaging {
            return Some(Err(Reply::fail(
                "capability_denied",
                "Trusted peer does not have messaging capability.",
                "message.send",
            )));
        }
        let local_node_id = NodeIdentity::load_or_create(store)
            .map(|id| id.node_id)
            .ok();
        let participant = self.participant().ok();
        let run_id = participant
            .as_ref()
            .and_then(|p| p["process"].as_str().map(str::to_string))
            .or_else(|| {
                (!self.config.session_id.is_empty() && self.config.session_id != "default")
                    .then(|| self.config.session_id.clone())
            });
        let display_name = participant
            .as_ref()
            .and_then(|p| p["name"].as_str().map(str::to_string))
            .or_else(|| std::env::var("BACKMUX_NAME").ok().filter(|s| !s.is_empty()));
        let persona_id = participant
            .as_ref()
            .and_then(|p| p["persona_id"].as_str().map(str::to_string));
        let sender = display_name
            .clone()
            .or_else(|| run_id.clone())
            .unwrap_or_else(|| self.config.session_id.clone());
        let meta = MsgEnvelopeMeta {
            sender_node_id: local_node_id,
            sender_run_id: run_id,
            sender_persona_id: persona_id,
            sender_display_name: display_name,
        };
        let store_buf = store.clone();
        let peer_id = peer.node_id.clone();
        let recipient_s = recipient.to_string();
        let text_s = text.to_string();
        let res: Result<Result<Value, String>, String> = session_pool::run_async(async move {
            if let Some(mux) = session_pool::get_active(&peer_id) {
                let receipt = mux
                    .send_msg_with_meta(&recipient_s, &sender, &text_s, meta, Duration::from_secs(15))
                    .await;
                return Ok(receipt.map(|receipt| {
                    json!({ "transport": "pooled_cord", "peer": peer_id, "receipt": receipt })
                }));
            }
            let (mux, transport, task) =
                connect_peer(&store_buf, &peer_id, PeerDialMode::Auto).await?;
            let receipt = mux
                .send_msg_with_meta(&recipient_s, &sender, &text_s, meta, Duration::from_secs(15))
                .await;
            mux.shutdown();
            let _ = task.await;
            Ok(receipt.map(|receipt| {
                json!({ "transport": transport, "peer": peer_id, "receipt": receipt })
            }))
        });
        Some(match res {
            Err(e) => Err(Reply::fail("peer_unavailable", &e, "message.send")),
            Ok(receipt) => receipt.map_err(|e| Reply::fail("peer_delivery", &e, "message.send")),
        })
    }

    pub(super) fn peer_mesh(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(Reply::fail("peer_unavailable", "No local Backmux store.", name));
        }
        let fail = |e: String| Reply::fail("peer_error", &e, name);
        match name {
            "peer.status" => {
                let id = NodeIdentity::load_or_create(store).map_err(fail)?;
                let roster = PeerRoster::load(store).map_err(fail)?;
                Ok(Reply::ok(json!({
                    "node": {
                        "node_id": id.node_id,
                        "alias": id.alias,
                        "public_key_b64": id.public_key_b64,
                        "key_epoch": id.key_epoch,
                        "wss_url": local_wss_url(store),
                    },
                    "trusted_peers": roster.trusted_peers,
                    "pending_joins": roster.pending_joins,
                    "revoked_peers": roster.revoked_peers,
                    "active_invites": roster.invites.len(),
                })))
            }
            "peer.exchange" => {
                let card: SshExchangeCard = serde_json::from_value(x.clone())
                    .map_err(|e| Reply::fail("invalid_operand", &format!("invalid exchange card: {e}"), name))?;
                let reply = handle_ssh_exchange(store, &card, local_wss_url(store)).map_err(fail)?;
                Ok(Reply::ok(serde_json::to_value(reply).map_err(|e| fail(e.to_string()))?))
            }
            "peer.invite" => {
                let caps = match x["capabilities"].as_str() {
                    Some(csv) => PeerCapabilities::parse_csv(csv).map_err(fail)?,
                    None => PeerCapabilities::default_member(),
                };
                let ttl_secs = x["ttl_secs"].as_u64().unwrap_or(600);
                let alias_hint = x["alias"].as_str().map(str::to_string);
                let url = x["url"].as_str().map(str::to_string).or_else(|| local_wss_url(store));
                let spki = x["spki"].as_str().map(str::to_string);
                let id = NodeIdentity::load_or_create(store).map_err(fail)?;
                let (rec, token) = PeerRoster::with_lock(store, |r| {
                    Ok((r.mint_invite(caps, ttl_secs, alias_hint, now_ms())?, true))
                })
                .map_err(fail)?;
                let bundle = url.map(|u| {
                    InviteBundle {
                        url: u.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1).trim_end_matches("/ws/peer").to_string(),
                        server_node_id: id.node_id,
                        server_alias: id.alias,
                        server_public_key_b64: id.public_key_b64,
                        token: token.clone(),
                        tls_spki_sha256: spki,
                        lan_ca_pem: local_lan_ca_pem(store),
                        expires_ms: rec.expires_ms,
                    }
                    .encode()
                }).transpose().map_err(fail)?;
                Ok(Reply::ok(json!({
                    "invite_id": rec.invite_id,
                    "expires_ms": rec.expires_ms,
                    "capabilities": rec.capabilities.as_list(),
                    "token": token,
                    "bundle": bundle,
                })))
            }
            "peer.join" => {
                let caps = match x["capabilities"].as_str() {
                    Some(csv) => PeerCapabilities::parse_csv(csv).map_err(fail)?,
                    None => PeerCapabilities::full_operator(),
                };
                if let Some(ssh) = x["ssh"].as_str() {
                    let peer = join_over_ssh(
                        store,
                        ssh,
                        x["alias"].as_str(),
                        x["cwd"].as_str(),
                        local_wss_url(store),
                        caps,
                    )
                    .map_err(fail)?;
                    return Ok(Reply::ok(json!({ "status": "approved", "transport": "ssh", "peer": peer })));
                }
                if let Some(req_id) = x["claim"].as_str() {
                    let url = x["url"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide url with claim", name))?;
                    let data = run_rt(claim_approved_join(store, url, req_id, x["ca_pem"].as_str().map(str::to_string), x["spki"].as_str().map(str::to_string))).map_err(fail)?;
                    return Ok(Reply::ok(data));
                }
                let target = x["token"].as_str().filter(|t| t.starts_with("bmjoin1:"))
                    .or_else(|| x["url"].as_str())
                    .ok_or_else(|| Reply::fail("invalid_operand", "provide ssh, url, or bmjoin1 token", name))?;
                let tok = x["token"].as_str().filter(|t| !t.starts_with("bmjoin1:"));
                let tofu = x["tofu"].as_bool().unwrap_or(false);
                let ca_pem = x["ca_pem"].as_str().map(str::to_string);
                let data = run_rt(join_over_https(store, target, tok, ca_pem, tofu, local_wss_url(store), caps)).map_err(fail)?;
                Ok(Reply::ok(data))
            }
            "peer.approve" => {
                let target = x["request"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide request", name))?;
                let caps = x["capabilities"].as_str().map(PeerCapabilities::parse_csv).transpose().map_err(fail)?;
                let id = NodeIdentity::load_or_create(store).map_err(fail)?;
                let card = ApprovedJoinCard {
                    node_id: id.node_id,
                    alias: id.alias,
                    public_key_b64: id.public_key_b64,
                    key_epoch: id.key_epoch,
                    capabilities: caps.unwrap_or_else(PeerCapabilities::default_member),
                    wss_url: local_wss_url(store),
                    lan_ca_pem: local_lan_ca_pem(store),
                    tls_spki_sha256: None,
                };
                let peer = PeerRoster::with_lock(store, |r| {
                    Ok((r.approve_pending(target, caps, card, now_ms())?, true))
                })
                .map_err(fail)?;
                Ok(Reply::ok(json!({ "approved": peer })))
            }
            "peer.revoke" => {
                let target = x["peer"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide peer", name))?;
                let reason = x["reason"].as_str().unwrap_or("revoked by operator");
                let rev = PeerRoster::with_lock(store, |r| {
                    Ok((r.revoke_peer(target, reason, now_ms())?, true))
                })
                .map_err(fail)?;
                Ok(Reply::ok(json!({ "revoked": rev })))
            }
            "peer.rotate" => {
                let mut id = NodeIdentity::load_or_create(store).map_err(fail)?;
                let proof = id.rotate(now_ms()).map_err(fail)?;
                id.save(store).map_err(fail)?;
                Ok(Reply::ok(json!({
                    "node_id": id.node_id,
                    "alias": id.alias,
                    "key_epoch": id.key_epoch,
                    "rotation": proof,
                })))
            }
            "peer.ping" => {
                let peer = x["peer"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide peer", name))?;
                let mode = PeerDialMode::parse(x["transport"].as_str()).map_err(fail)?;
                let store_buf = store.clone();
                let peer_s = peer.to_string();
                let data = run_rt(async move {
                    let (mux, transport, task) = connect_peer(&store_buf, &peer_s, mode).await?;
                    let rtt_ms = mux.ping(Duration::from_secs(10)).await?;
                    let out = json!({
                        "peer": mux.peer_alias(),
                        "node_id": mux.peer_node_id(),
                        "transport": transport,
                        "rtt_ms": rtt_ms,
                        "rotation_applied": mux.rotation_applied(),
                    });
                    mux.shutdown();
                    let _ = task.await;
                    Ok(out)
                })
                .map_err(fail)?;
                Ok(Reply::ok(data))
            }
            "peer.msg" => {
                let peer = x["peer"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide peer", name))?;
                let target = x["target"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide target", name))?;
                let text = x["text"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide text", name))?;
                let mode = PeerDialMode::parse(x["transport"].as_str()).map_err(fail)?;
                let id = NodeIdentity::load_or_create(store).map_err(fail)?;
                let store_buf = store.clone();
                let (peer_s, target_s, text_s) = (peer.to_string(), target.to_string(), text.to_string());
                let data = run_rt(async move {
                    let (mux, transport, task) = connect_peer(&store_buf, &peer_s, mode).await?;
                    let receipt = mux.send_msg(&target_s, &id.alias, &text_s, Duration::from_secs(15)).await?;
                    mux.shutdown();
                    let _ = task.await;
                    Ok(json!({ "transport": transport, "receipt": receipt }))
                })
                .map_err(fail)?;
                Ok(Reply::ok(data))
            }
            "peer.exec" => {
                let peer = x["peer"].as_str().ok_or_else(|| Reply::fail("invalid_operand", "provide peer", name))?;
                let cmd: Vec<String> = x["command"]
                    .as_array()
                    .ok_or_else(|| Reply::fail("invalid_operand", "provide command array", name))?
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                let cwd = x["cwd"].as_str().map(str::to_string);
                let mode = PeerDialMode::parse(x["transport"].as_str()).map_err(fail)?;
                let store_buf = store.clone();
                let peer_s = peer.to_string();
                let data = run_rt(async move {
                    let (mux, transport, task) = connect_peer(&store_buf, &peer_s, mode).await?;
                    let out = mux.exec_shell(&cmd, cwd.as_deref(), None, Duration::from_secs(30)).await?;
                    mux.shutdown();
                    let _ = task.await;
                    Ok(json!({ "transport": transport, "output": out }))
                })
                .map_err(fail)?;
                Ok(Reply::ok(data))
            }
            _ => Err(Reply::fail("unsupported", name, "dispatch")),
        }
    }
}
