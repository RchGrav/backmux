//! Installed local CLI/desktop pairing helper (`backmux web pair`, `#198` / `A3`).
//!
//! Enables a fresh LAN client machine (with zero pre-distributed keys or system-wide
//! Root CA changes) to discover a Backmux server (or use `--url` fallback), verify the
//! server's TLS `SPKI` via a channel-bound 7-word `SPAKE2+` proof, upgrade to strict
//! RFC 5280 `WebPkiServerVerifier` TLS, remember the paired host credential (`0600`),
//! and open an authenticated `127.0.0.1:<port>` loopback HTTP + WebSocket terminal view.
use super::acme::write_atomic_private;
use super::auth::unix_now;
use super::browser::open_browser_url;
use super::discovery::{default_friendly_name, discover_lan_servers};
use super::pair_relay::{
    build_spki_observing_connector, build_verified_connector, https_json_post, parse_https_target,
    serve_loopback_relay,
};
use super::pairing::{
    list_paired_devices, mint_pairing_invite, normalize_phrase, revoke_paired_device,
};
use super::spake2p;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use zeroize::Zeroizing;

pub const PAIRED_HOSTS_FILE: &str = "paired_hosts.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedHostRecord {
    pub server_url: String,
    pub friendly_name: String,
    pub device_id: String,
    pub device_name: String,
    pub route_used: String,
    pub reconnect_secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_ca_pem: Option<String>,
    pub pinned_spki_sha256: String,
    pub paired_unix: u64,
}

pub fn paired_hosts_path(store_dir: &Path) -> PathBuf {
    store_dir.join("web").join(PAIRED_HOSTS_FILE)
}

pub fn load_paired_hosts(store_dir: &Path) -> Vec<PairedHostRecord> {
    std::fs::read(paired_hosts_path(store_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_paired_hosts(store_dir: &Path, hosts: &[PairedHostRecord]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(hosts)
        .map_err(|e| format!("Failed to serialize paired hosts: {e}"))?;
    write_atomic_private(&paired_hosts_path(store_dir), &bytes)
}

pub fn cmd_pair(args: &[String], store_dir: &Path) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        Some("list") => return cmd_pair_list(store_dir),
        Some("revoke") => {
            let id = args
                .get(1)
                .ok_or("Usage: backmux web pair revoke <device_id>")?;
            let revoked = revoke_paired_device(store_dir, None, id)?;
            if !revoked {
                return Err(format!("No active paired device matching '{id}'."));
            }
            println!("revoked device_id={id}");
            return Ok(0);
        }
        Some("invite") => {
            if std::env::var_os("BACKMUX_ID").is_some() {
                return Err("Pairing phrases cannot be printed inside a recorded Backmux pane. Use Pair device in a top-level Server window.".into());
            }
            let (inv, phrase) = mint_pairing_invite(store_dir)?;
            println!(
                "pairing_id={} expires_unix={}",
                inv.pairing_id, inv.expires_unix
            );
            println!("phrase={}", *phrase);
            return Ok(0);
        }
        _ => {}
    }

    let mut url: Option<String> = None;
    let mut device_name: Option<String> = None;
    let mut listen_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let mut reconnect_target: Option<String> = None;
    let mut reconnect_mode = false;
    let mut export_ca: Option<PathBuf> = None;
    let mut ready_file: Option<PathBuf> = None;
    let mut open_browser = true;
    let mut pair_only = false;
    let mut managed_relay = false;
    let mut json_out = false;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("Provide a value for {flag}."))
        };
        match flag {
            "--url" => url = Some(next(&mut i)?),
            "--name" => device_name = Some(next(&mut i)?),
            "--listen" => {
                listen_addr = next(&mut i)?
                    .parse()
                    .map_err(|e| format!("Invalid --listen address: {e}"))?;
                if !listen_addr.ip().is_loopback() {
                    return Err("--listen must be a loopback address (127.0.0.1 or [::1]).".into());
                }
            }
            "--reconnect" => {
                reconnect_mode = true;
                if args.get(i + 1).is_some_and(|a| !a.starts_with('-')) {
                    i += 1;
                    reconnect_target = Some(args[i].clone());
                }
            }
            "--export-ca" => export_ca = Some(PathBuf::from(next(&mut i)?)),
            "--ready-file" => ready_file = Some(PathBuf::from(next(&mut i)?)),
            "--no-open" => open_browser = false,
            "--pair-only" => pair_only = true,
            "--managed-relay" => managed_relay = true,
            "--json" => json_out = true,
            other => {
                return Err(format!(
                    "Unknown pair option '{other}'. Run 'backmux help web' for usage."
                ));
            }
        }
        i += 1;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Failed to start runtime: {e}"))?;

    rt.block_on(async move {
        let record = if reconnect_mode {
            resolve_reconnect_record(store_dir, url.as_deref(), reconnect_target.as_deref()).await?
        } else {
            let raw_phrase = prompt_phrase_stdin()?;
            let norm_phrase = normalize_phrase(&raw_phrase)?;
            let target_url = match url {
                Some(u) => u,
                None => discover_single_server_url().await?,
            };
            let dev_name = device_name.unwrap_or_else(default_friendly_name);
            perform_spake2_pairing(store_dir, &target_url, &norm_phrase, &dev_name).await?
        };

        if let Some(ref ca_out) = export_ca {
            if let Some(ref pem) = record.lan_ca_pem {
                write_atomic_private(ca_out, pem.as_bytes())?;
            }
        }

        // Verify strict RFC 5280 WebPkiServerVerifier TLS + live credential before opening relay.
        let verified_conn = build_verified_connector(record.lan_ca_pem.as_deref())?;
        let parsed_target = parse_https_target(&record.server_url)?;
        let rec_body = serde_json::to_vec(&json!({
            "device_id": record.device_id,
            "reconnect_secret": record.reconnect_secret,
        }))
        .unwrap();
        let (code, body) = https_json_post(
            &verified_conn,
            &parsed_target,
            "/api/pair/reconnect",
            &rec_body,
        )
        .await?;
        if code != 200 {
            let msg = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(String::from))
                .unwrap_or_else(|| format!("Reconnect verification failed (HTTP {code})."));
            return Err(msg);
        }

        if pair_only {
            if json_out {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "device_id": record.device_id,
                        "device_name": record.device_name,
                        "server_url": record.server_url,
                        "route_used": record.route_used,
                        "pinned_spki_sha256": record.pinned_spki_sha256,
                    })
                );
            } else {
                println!(
                    "paired device_id={} route={} server={}",
                    record.device_id, record.route_used, record.server_url
                );
            }
            return Ok(0);
        }

        if !managed_relay {
            let store = store_dir.to_path_buf();
            let device = record.device_id.clone();
            let (local_url, process_id) = tokio::task::spawn_blocking(move || {
                super::pair_service::launch_relay(&store, &device, listen_addr)
            })
            .await
            .map_err(|e| e.to_string())??;
            let info = json!({
                "ok": true, "local_relay_url": local_url, "process_id": process_id,
                "server_url": record.server_url, "device_id": record.device_id,
                "device_name": record.device_name, "route_used": record.route_used,
            });
            if let Some(ref path) = ready_file {
                write_atomic_private(path, info.to_string().as_bytes())?;
            }
            if json_out {
                println!("{info}");
            } else {
                println!("Paired '{}' via {}", record.device_name, record.route_used);
                println!("process_id={process_id}");
                println!("local_relay_url={local_url}");
            }
            if open_browser {
                if let Err(e) = open_browser_url(&local_url) {
                    eprintln!("Browser launch failed: {e}. Open {local_url}");
                }
            }
            return Ok(0);
        }

        let relay_listener = TcpListener::bind(listen_addr)
            .await
            .map_err(|e| format!("Failed to bind local loopback relay {listen_addr}: {e}"))?;
        let bound_relay = relay_listener.local_addr().map_err(|e| e.to_string())?;
        let local_url = format!("http://{bound_relay}");

        let ready = ready_file.ok_or("Managed relay requires a readiness path.")?;
        let store = store_dir.to_path_buf();
        let device = record.device_id.clone();
        let url = local_url.clone();
        tokio::task::spawn_blocking(move || {
            super::pair_service::publish_ready(&store, &ready, &device, &url)
        })
        .await
        .map_err(|e| e.to_string())??;
        if json_out {
            println!(
                "{}",
                json!({
                    "ok": true,
                    "local_relay_url": local_url,
                    "server_url": record.server_url,
                    "device_id": record.device_id,
                    "route_used": record.route_used,
                })
            );
        } else {
            println!("Paired '{}' via {}", record.device_name, record.route_used);
            println!("local_relay_url={local_url}");
        }
        let _ = std::io::stdout().flush();

        if open_browser {
            let _ = open_browser_url(&local_url);
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut signals = signal_hook::iterator::Signals::new([libc::SIGTERM, libc::SIGINT])
            .map_err(|e| format!("Cannot register relay shutdown: {e}"))?;
        let signal_handle = signals.handle();
        let signal_thread = std::thread::spawn(move || {
            if signals.forever().next().is_some() {
                let _ = shutdown_tx.send(true);
            }
        });
        let bearer = Arc::new(format!(
            "bm_pair_{}:{}",
            record.device_id, record.reconnect_secret
        ));
        let result = serve_loopback_relay(
            relay_listener,
            bound_relay,
            verified_conn,
            parsed_target,
            bearer,
            shutdown_rx,
        )
        .await;
        signal_handle.close();
        let _ = signal_thread.join();
        result?;
        Ok(0)
    })
}

fn cmd_pair_list(store_dir: &Path) -> Result<i32, String> {
    let devices = list_paired_devices(store_dir);
    for d in &devices {
        println!(
            "server_device id={} name={:?} route={} status={}",
            d.device_id,
            d.device_name,
            d.route_used,
            if d.revoked { "revoked" } else { "active" }
        );
    }
    let hosts = load_paired_hosts(store_dir);
    for h in &hosts {
        println!(
            "client_host server={} device_id={} route={}",
            h.server_url, h.device_id, h.route_used
        );
    }
    if devices.is_empty() && hosts.is_empty() {
        println!("no paired devices");
    }
    Ok(0)
}

fn prompt_phrase_stdin() -> Result<Zeroizing<String>, String> {
    if unsafe { libc::isatty(0) } == 1 {
        return super::cli_auth::read_hidden_line("Enter 7-word pairing phrase: ");
    }
    eprint!("Enter 7-word pairing phrase: ");
    let _ = std::io::stderr().flush();
    let mut line = Zeroizing::new(String::new());
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("Failed to read pairing phrase: {e}"))?;
    if line.trim().is_empty() {
        return Err("Pairing phrase is required on standard input.".into());
    }
    Ok(line)
}

async fn discover_single_server_url() -> Result<String, String> {
    let found = discover_lan_servers(Duration::from_millis(800)).await?;
    let open: Vec<_> = found.iter().filter(|s| s.pairing_open).collect();
    if open.len() > 1 {
        let choices = open
            .iter()
            .map(|s| {
                format!(
                    "{} ({})",
                    s.friendly_name,
                    s.urls.first().map_or("no address", String::as_str)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Multiple hosts are ready to pair: {choices}. Select the intended Host URL in Server, or pass --url."));
    }
    let pick = open
        .first()
        .copied()
        .or_else(|| (found.len() == 1).then(|| &found[0]));
    let Some(srv) = pick else {
        return Err(
            "No Backmux LAN server with an open pairing invitation was discovered. If multicast/UDP discovery is blocked on this network, pass --url https://<server-ip>:<port>."
                .into(),
        );
    };
    srv.urls
        .first()
        .cloned()
        .ok_or_else(|| "Discovered server did not advertise a usable HTTPS URL.".into())
}

async fn resolve_reconnect_record(
    store_dir: &Path,
    url_opt: Option<&str>,
    query: Option<&str>,
) -> Result<PairedHostRecord, String> {
    let hosts = load_paired_hosts(store_dir);
    if hosts.is_empty() {
        return Err("No remembered paired hosts found. Pair first with a 7-word phrase.".into());
    }
    let matched = if let Some(u) = url_opt {
        hosts
            .into_iter()
            .rev()
            .find(|h| h.server_url.trim_end_matches('/') == u.trim_end_matches('/'))
    } else if let Some(q) = query {
        hosts
            .into_iter()
            .rev()
            .find(|h| h.device_id == q || h.server_url.contains(q) || h.friendly_name.contains(q))
    } else {
        hosts.into_iter().next_back()
    };
    matched.ok_or_else(|| "No matching remembered paired host found.".into())
}

async fn perform_spake2_pairing(
    store_dir: &Path,
    server_url_raw: &str,
    normalized_phrase: &str,
    device_name: &str,
) -> Result<PairedHostRecord, String> {
    let server_url = server_url_raw.trim_end_matches('/').to_string();
    let target = parse_https_target(&server_url)?;
    let (obs_conn, observed_spki) = build_spki_observing_connector()?;

    // Step 1: Fetch PBKDF2 salt & iteration count while observing peer TLS leaf SPKI.
    let (s0_code, s0_body) =
        https_json_post(&obs_conn, &target, "/api/pair/spake2/start", b"{}").await?;
    let s0: Value = serde_json::from_slice(&s0_body).unwrap_or_default();
    if s0_code != 200 {
        let err = s0["error"]
            .as_str()
            .unwrap_or("Pairing invitation unavailable.");
        return Err(err.to_string());
    }
    let spki_0 = observed_spki
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or("TLS handshake did not yield a server leaf SPKI.")?;
    let salt_hex = s0["salt_hex"]
        .as_str()
        .ok_or("Missing salt_hex from server.")?;
    let iters = s0["pbkdf2_iters"]
        .as_u64()
        .ok_or("Missing pairing work factor.")?;
    if !(1..=210_000).contains(&iters) || salt_hex.len() != 32 {
        return Err("Unsupported pairing parameters.".into());
    }
    let iters = iters as u32;

    // Step 2: Send prover share pA (`X`) and receive server share pB (`Y`) + MAC `cB`.
    let client_ch = spake2p::client_start(normalized_phrase, salt_hex, iters)?;
    let start_body = serde_json::to_vec(&json!({ "share_p": client_ch.share_p_hex })).unwrap();
    let (s1_code, s1_body) =
        https_json_post(&obs_conn, &target, "/api/pair/spake2/start", &start_body).await?;
    let s1: Value = serde_json::from_slice(&s1_body).unwrap_or_default();
    if s1_code != 200 {
        let err = s1["error"].as_str().unwrap_or("SPAKE2+ start rejected.");
        return Err(err.to_string());
    }
    let spki_1 = observed_spki
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or("Missing server SPKI on challenge step.")?;
    if spki_0 != spki_1 {
        return Err("Server TLS SPKI changed during pairing handshake (possible MITM).".into());
    }
    let cid = s1["challenge_id"].as_str().ok_or("Missing challenge_id.")?;
    let share_v = s1["share_v"].as_str().ok_or("Missing share_v.")?;
    let server_mac = s1["server_mac"].as_str().ok_or("Missing server_mac.")?;

    // Step 3: Verify server MAC `cB` and seal channel-bound payload with observed leaf SPKI!
    let route = "desktop-helper-loopback";
    let bound_msg = format!("pair:{cid}:{spki_1}:{route}:{device_name}");
    let proof = spake2p::client_finish(&client_ch, share_v, server_mac, &bound_msg)?;
    let fin_body = serde_json::to_vec(&json!({
        "challenge_id": cid,
        "client_mac": proof.client_mac,
        "aead_nonce": proof.aead_nonce,
        "aead_ct": proof.aead_ct,
        "device_name": device_name,
        "route_used": route,
    }))
    .unwrap();
    let (s2_code, s2_body) =
        https_json_post(&obs_conn, &target, "/api/pair/spake2/finish", &fin_body).await?;
    let s2: Value = serde_json::from_slice(&s2_body).unwrap_or_default();
    if s2_code != 200 {
        let err = s2["error"]
            .as_str()
            .unwrap_or("Incorrect 7-word pairing phrase.");
        return Err(err.to_string());
    }

    let payload = s2["confirmed_payload"]
        .as_str()
        .ok_or("Missing pairing result confirmation.")?;
    proof.verify_result(payload, s2["confirmation"].as_str().unwrap_or_default())?;
    let s2: Value =
        serde_json::from_str(payload).map_err(|_| "Invalid confirmed pairing result.")?;
    if s2["binding"].as_str() != Some(bound_msg.as_str()) {
        return Err("Pairing result belongs to a different connection.".into());
    }
    let rec = PairedHostRecord {
        server_url: server_url.clone(),
        friendly_name: s2["friendly_name"]
            .as_str()
            .unwrap_or(&server_url)
            .to_string(),
        device_id: s2["device_id"].as_str().unwrap_or_default().to_string(),
        device_name: s2["device_name"]
            .as_str()
            .unwrap_or(device_name)
            .to_string(),
        route_used: s2["route_used"].as_str().unwrap_or(route).to_string(),
        reconnect_secret: s2["reconnect_secret"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        lan_ca_pem: s2["lan_ca_pem"].as_str().map(String::from),
        pinned_spki_sha256: spki_1,
        paired_unix: unix_now(),
    };
    let mut hosts = load_paired_hosts(store_dir);
    hosts.retain(|h| !(h.server_url == rec.server_url && h.device_id == rec.device_id));
    hosts.push(rec.clone());
    save_paired_hosts(store_dir, &hosts)?;
    Ok(rec)
}
