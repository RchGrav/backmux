//! CLI frontend for `backmux peer <status|invite|join|approve|revoke|rotate|ping|msg|exec|relay|_stdio>`.
use super::identity::NodeIdentity;
use super::relay::PortRelayHandle;
use super::roster::{InviteBundle, PeerCapabilities, PeerRoster, TrustedPeer};
use super::transport_ssh::{join_over_ssh, serve_stdio_peer};
use super::transport_wss::{claim_approved_join, connect_peer, join_over_https, PeerDialMode};
use super::now_ms;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

fn run_rt<F: std::future::Future<Output = Result<T, String>>, T>(fut: F) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("cannot start async runtime: {e}"))?;
    rt.block_on(fut)
}

fn parse_flag_val(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            let v = args
                .get(i + 1)
                .ok_or_else(|| format!("{flag} requires a value"))?;
            return Ok(Some(v.clone()));
        }
        if let Some(rest) = args[i].strip_prefix(&format!("{flag}=")) {
            return Ok(Some(rest.to_string()));
        }
        i += 1;
    }
    Ok(None)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn local_wss_url(store_dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(store_dir.join("web").join("status.json")).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    if let Some(pid) = val["pid"].as_u64() {
        if pid > 1 {
            let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
            if !alive {
                return None;
            }
        }
    }
    let u = val["public_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| val["local_url"].as_str())?;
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

fn read_opt_file(path: Option<String>) -> Result<Option<String>, String> {
    match path {
        Some(p) => std::fs::read_to_string(&p)
            .map(Some)
            .map_err(|e| format!("cannot read {p}: {e}")),
        None => Ok(None),
    }
}

pub fn run_cli(args: &[String], store_dir: &Path) -> Result<i32, String> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let out = match sub {
        "_stdio" => {
            let proj = std::env::current_dir().ok();
            return serve_stdio_peer(store_dir, proj);
        }
        "status" | "ls" | "list" => {
            let id = NodeIdentity::load_or_create(store_dir)?;
            let roster = PeerRoster::load(store_dir)?;
            json!({
                "node": {
                    "node_id": id.node_id,
                    "alias": id.alias,
                    "public_key_b64": id.public_key_b64,
                    "key_epoch": id.key_epoch,
                    "wss_url": local_wss_url(store_dir),
                },
                "trusted_peers": roster.trusted_peers,
                "pending_joins": roster.pending_joins,
                "revoked_peers": roster.revoked_peers,
                "active_invites": roster.invites.len(),
            })
        }
        "alias" => {
            let name = rest.first().ok_or("usage: backmux peer alias <name>")?;
            let mut id = NodeIdentity::load_or_create(store_dir)?;
            id.set_alias(name)?;
            id.save(store_dir)?;
            json!({ "alias": id.alias, "node_id": id.node_id })
        }
        "invite" => {
            let url = parse_flag_val(rest, "--url")?.or_else(|| local_wss_url(store_dir));
            let caps_csv = parse_flag_val(rest, "--caps")?;
            let caps = match caps_csv.as_deref() {
                Some(c) => PeerCapabilities::parse_csv(c)?,
                None => PeerCapabilities::default_member(),
            };
            let ttl_secs = parse_flag_val(rest, "--ttl")?
                .map(|s| s.parse::<u64>().map_err(|_| "invalid --ttl seconds"))
                .transpose()?
                .unwrap_or(600);
            let alias_hint = parse_flag_val(rest, "--alias")?;
            let spki = parse_flag_val(rest, "--spki")?;
            let id = NodeIdentity::load_or_create(store_dir)?;
            let (rec, token) = PeerRoster::with_lock(store_dir, |roster| {
                let pair = roster.mint_invite(caps, ttl_secs, alias_hint, now_ms())?;
                Ok((pair, true))
            })?;
            let bundle = url.as_ref().map(|u| {
                let base = u
                    .replacen("wss://", "https://", 1)
                    .replacen("ws://", "http://", 1)
                    .trim_end_matches("/ws/peer")
                    .to_string();
                InviteBundle {
                    url: base,
                    server_node_id: id.node_id.clone(),
                    server_alias: id.alias.clone(),
                    server_public_key_b64: id.public_key_b64.clone(),
                    token: token.clone(),
                    tls_spki_sha256: spki,
                    lan_ca_pem: local_lan_ca_pem(store_dir),
                    expires_ms: rec.expires_ms,
                }
            });
            let bundle_str = match bundle {
                Some(ref b) => Some(b.encode()?),
                None => None,
            };
            json!({
                "invite_id": rec.invite_id,
                "expires_ms": rec.expires_ms,
                "capabilities": rec.capabilities.as_list(),
                "token": token,
                "bundle": bundle_str,
            })
        }
        "join" => {
            let ssh = parse_flag_val(rest, "--ssh")?;
            let url = parse_flag_val(rest, "--url")?;
            let token = parse_flag_val(rest, "--token")?;
            let alias = parse_flag_val(rest, "--alias")?;
            let cwd = parse_flag_val(rest, "--cwd")?;
            let claim = parse_flag_val(rest, "--claim")?;
            let ca_pem = read_opt_file(parse_flag_val(rest, "--ca-cert")?)?;
            let tofu = has_flag(rest, "--tofu");
            let caps = match parse_flag_val(rest, "--caps")?.as_deref() {
                Some(c) => PeerCapabilities::parse_csv(c)?,
                None => PeerCapabilities::full_operator(),
            };
            if let Some(target) = ssh {
                let peer: TrustedPeer = join_over_ssh(
                    store_dir,
                    &target,
                    alias.as_deref(),
                    cwd.as_deref(),
                    local_wss_url(store_dir),
                    caps,
                )?;
                json!({ "status": "approved", "transport": "ssh", "peer": peer })
            } else if let Some(req_id) = claim {
                let u = url.ok_or("usage: backmux peer join --url <https://...> --claim <request_id>")?;
                let spki = parse_flag_val(rest, "--spki")?;
                run_rt(claim_approved_join(store_dir, &u, &req_id, ca_pem, spki))?
            } else if let Some(tok) = token.as_deref().filter(|t| t.starts_with(super::roster::INVITE_PREFIX)) {
                run_rt(join_over_https(store_dir, tok, None, ca_pem, false, local_wss_url(store_dir), caps))?
            } else if let Some(u) = url {
                run_rt(join_over_https(store_dir, &u, token.as_deref(), ca_pem, tofu, local_wss_url(store_dir), caps))?
            } else {
                return Err("usage: backmux peer join (--ssh <host> | --token bmjoin1:... | --url <https://...> [--token <tok>|--tofu|--claim <id>])".into());
            }
        }
        "approve" => {
            let req = rest.first().ok_or("usage: backmux peer approve <request_id|node_id|alias> [--caps ...]")?;
            let caps = parse_flag_val(rest, "--caps")?
                .map(|c| PeerCapabilities::parse_csv(&c))
                .transpose()?;
            let id = NodeIdentity::load_or_create(store_dir)?;
            let local_card = super::roster::ApprovedJoinCard {
                node_id: id.node_id,
                alias: id.alias,
                public_key_b64: id.public_key_b64,
                key_epoch: id.key_epoch,
                capabilities: caps.unwrap_or_else(PeerCapabilities::default_member),
                wss_url: local_wss_url(store_dir),
                lan_ca_pem: local_lan_ca_pem(store_dir),
                tls_spki_sha256: None,
            };
            let peer = PeerRoster::with_lock(store_dir, |roster| {
                let p = roster.approve_pending(req, caps, local_card, now_ms())?;
                Ok((p, true))
            })?;
            json!({ "approved": peer })
        }
        "revoke" => {
            let target = rest.first().ok_or("usage: backmux peer revoke <node_id|alias> [--reason ...]")?;
            let reason = parse_flag_val(rest, "--reason")?.unwrap_or_else(|| "revoked by operator".into());
            let rev = PeerRoster::with_lock(store_dir, |roster| {
                let r = roster.revoke_peer(target, &reason, now_ms())?;
                Ok((r, true))
            })?;
            json!({ "revoked": rev })
        }
        "rotate" => {
            let mut id = NodeIdentity::load_or_create(store_dir)?;
            let proof = id.rotate(now_ms())?;
            id.save(store_dir)?;
            json!({
                "node_id": id.node_id,
                "alias": id.alias,
                "key_epoch": id.key_epoch,
                "rotation": proof,
            })
        }
        "ping" => {
            let peer = rest.first().ok_or("usage: backmux peer ping <peer> [--transport auto|wss|ssh]")?;
            let mode = PeerDialMode::parse(parse_flag_val(rest, "--transport")?.as_deref())?;
            run_rt(async move {
                let (mux, transport, task) = connect_peer(store_dir, peer, mode).await?;
                let rtt_ms = mux.ping(Duration::from_secs(10)).await?;
                let res = json!({
                    "peer": mux.peer_alias(),
                    "node_id": mux.peer_node_id(),
                    "transport": transport,
                    "rtt_ms": rtt_ms,
                    "rotation_applied": mux.rotation_applied(),
                    "granted_capabilities": mux.granted_capabilities().as_list(),
                });
                mux.shutdown();
                let _ = task.await;
                Ok(res)
            })?
        }
        "msg" => {
            let peer = rest.first().ok_or("usage: backmux peer msg <peer> <target> <text>")?;
            let target = rest.get(1).ok_or("usage: backmux peer msg <peer> <target> <text>")?;
            let text = rest[2..].join(" ");
            if text.trim().is_empty() {
                return Err("message text cannot be empty".into());
            }
            let mode = PeerDialMode::parse(parse_flag_val(rest, "--transport")?.as_deref())?;
            let id = NodeIdentity::load_or_create(store_dir)?;
            run_rt(async move {
                let (mux, transport, task) = connect_peer(store_dir, peer, mode).await?;
                let receipt = mux.send_msg(target, &id.alias, &text, Duration::from_secs(15)).await?;
                mux.shutdown();
                let _ = task.await;
                Ok(json!({ "transport": transport, "receipt": receipt }))
            })?
        }
        "exec" => {
            let peer = rest.first().ok_or("usage: backmux peer exec <peer> [--cwd <dir>] -- <cmd...>")?;
            let mode = PeerDialMode::parse(parse_flag_val(rest, "--transport")?.as_deref())?;
            let cwd = parse_flag_val(rest, "--cwd")?;
            let sep = rest.iter().position(|a| a == "--").ok_or("usage: backmux peer exec <peer> -- <cmd...>")?;
            let cmd: Vec<String> = rest[sep + 1..].to_vec();
            if cmd.is_empty() {
                return Err("command after -- cannot be empty".into());
            }
            run_rt(async move {
                let (mux, transport, task) = connect_peer(store_dir, peer, mode).await?;
                let out = mux.exec_shell(&cmd, cwd.as_deref(), None, Duration::from_secs(30)).await?;
                mux.shutdown();
                let _ = task.await;
                Ok(json!({ "transport": transport, "output": out }))
            })?
        }
        "relay" => {
            let peer = rest.first().ok_or("usage: backmux peer relay <peer> <local_port>:<remote_port>")?;
            let spec = rest.get(1).ok_or("usage: backmux peer relay <peer> <local_port>:<remote_port>")?;
            let (lp, rp) = spec.split_once(':').ok_or("use <local_port>:<remote_port>")?;
            let local_port: u16 = lp.parse().map_err(|_| "invalid local port")?;
            let remote_port: u16 = rp.parse().map_err(|_| "invalid remote port")?;
            let mode = PeerDialMode::parse(parse_flag_val(rest, "--transport")?.as_deref())?;
            run_rt(async move {
                let (mux, transport, task) = connect_peer(store_dir, peer, mode).await?;
                let relay = PortRelayHandle::bind_loopback(mux.clone(), local_port, remote_port).await?;
                eprintln!(
                    "backmux peer relay: 127.0.0.1:{} -> {} ({transport}) 127.0.0.1:{remote_port}",
                    relay.local_addr().port(),
                    mux.peer_alias()
                );
                let (sig_tx, sig_rx) = tokio::sync::oneshot::channel::<()>();
                if let Ok(mut signals) = signal_hook::iterator::Signals::new([
                    signal_hook::consts::SIGINT,
                    signal_hook::consts::SIGTERM,
                ]) {
                    std::thread::spawn(move || {
                        let _ = signals.forever().next();
                        let _ = sig_tx.send(());
                    });
                }
                let _ = sig_rx.await;
                relay.stop().await;
                mux.shutdown();
                let _ = task.await;
                Ok(json!({ "stopped": true, "local_addr": format!("127.0.0.1:{}", local_port) }))
            })?
        }
        other => {
            return Err(format!(
                "unknown peer subcommand '{other}' (use status|alias|invite|join|approve|revoke|rotate|ping|msg|exec|relay)"
            ));
        }
    };
    let rendered = serde_json::to_string_pretty(&out).unwrap_or_else(|_| Value::Null.to_string());
    println!("{rendered}");
    Ok(0)
}
