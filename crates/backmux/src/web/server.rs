//! Single-binary HTTPS + HTTP/2 + WebSocket server with ACME, manual TLS, and HTTP-only modes.
use super::acme::{preload_cached_certs, spawn_acme_loops, AcmeConfig};
use super::acme_http01::{build_http01_router, new_challenge_tokens, HttpsRedirectConfig};
use super::api::{build_app_router, WebState};
use super::auth::AuthStore;
use super::auth_config::{
    is_loopback_ip, validate_bind_policy, TlsProvenance, TlsProvenanceCell, WebAuthConfig,
};
use super::browser::launch_browser_with_code;
use super::events::{spawn_watchers, EventHub};
use super::lan_ca::issue_lan_server_pem;
use super::listeners::write_status_file;
use super::port_diag::bind_listener_with_diag;
pub use super::server_args::{parse_args, ServerConfig};
use super::server_loops::{serve_plain_loop, serve_tls_endpoints, LoopGate};
use super::state::{CertSlotStatus, StatusTracker, WebMode, WebStatusFile};
use super::tls_resolver::{
    build_server_config, ensure_ring_provider, load_certified_key_from_pem, DynamicCertResolver,
};
use instant_acme::LetsEncrypt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{watch, Notify};
use tokio_rustls::TlsAcceptor;

pub fn run_cli(args: &[String], store_dir: PathBuf) -> Result<i32, String> {
    let (cfg, launch_config) = super::service::configuration(&store_dir, args)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Failed to start Tokio runtime: {e}"))?;
    rt.block_on(run_server(cfg, store_dir, launch_config))?;
    Ok(0)
}

pub async fn run_server(
    cfg: ServerConfig,
    store_dir: PathBuf,
    launch_config: Option<super::state::WebConfigFile>,
) -> Result<(), String> {
    ensure_ring_provider();
    let auth_cfg_snapshot = WebAuthConfig::load(&store_dir);
    validate_bind_policy(&cfg, &auth_cfg_snapshot)?;
    let project_root = cfg
        .project_root
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .canonicalize()
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let (auth, op_token, viewer_token) = AuthStore::load_or_create(
        &store_dir,
        cfg.operator_token_secret.as_deref(),
        cfg.viewer_token_secret.as_deref(),
    )?;
    if cfg.print_token {
        if let Some(tok) = &op_token {
            println!("operator_token={tok}");
        }
        if let Some(tok) = &viewer_token {
            println!("viewer_token={tok}");
        }
    }

    let events = EventHub::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let acme_renew = Arc::new(Notify::new());
    let mut bg_tasks = spawn_watchers(
        Arc::clone(&events),
        store_dir.clone(),
        project_root.clone(),
        shutdown_rx.clone(),
    );
    // Process-wide SIGTERM/SIGINT graceful shutdown so `web.control stop` persists running=false cleanly.
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([libc::SIGTERM, libc::SIGINT]) {
        let sig_tx = shutdown_tx.clone();
        std::thread::spawn(move || {
            if signals.forever().next().is_some() {
                let _ = sig_tx.send(true);
            }
        });
    }

    let has_multi_proxy =
        cfg.local_http.is_some() || cfg.proxy_http.is_some() || cfg.proxy_https.is_some();
    let tls_active = cfg.proxy_https.is_some()
        || cfg.remote_enabled
        || (cfg.http_only.is_none() && !has_multi_proxy);
    let listener_is_loopback = if let Some(plain) = cfg.http_only {
        is_loopback_ip(plain.ip()) && !cfg.proxy_protocol && cfg.trusted_proxies.is_empty()
    } else if has_multi_proxy && !cfg.remote_enabled {
        false
    } else {
        is_loopback_ip(cfg.https_addr.ip()) && !cfg.proxy_protocol && cfg.trusted_proxies.is_empty()
    };
    let tls_provenance = TlsProvenanceCell::new(if !tls_active {
        TlsProvenance::PlainHttp
    } else {
        TlsProvenance::LanCaOrSelfSigned
    });
    let mut loop_gate = LoopGate {
        listener_is_loopback,
        proxy_protocol: cfg.proxy_protocol,
        trusted_proxies: Arc::from(cfg.trusted_proxies.clone()),
        tls_provenance: tls_provenance.clone(),
        tls_resolver: None,
    };
    let mode = if !tls_active {
        WebMode::HttpOnly
    } else if cfg.proxy_protocol || !cfg.trusted_proxies.is_empty() {
        WebMode::ReverseProxy
    } else {
        WebMode::Edge
    };
    let startup_fp = crate::executable::startup_binary_fingerprint();
    let persisted_web_cfg = super::state::WebConfigFile::load(&store_dir);
    let tracker = StatusTracker::new(
        &store_dir,
        WebStatusFile {
            launch_config,
            execution: cfg.execution.clone(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
            exe_path: startup_fp.map(|fp| fp.path.display().to_string()),
            exe_dev: startup_fp.map(|fp| fp.dev),
            exe_ino: startup_fp.map(|fp| fp.ino),
            pid: Some(std::process::id()),
            running: false,
            mode,
            tls: tls_active,
            uses_lan_ca: tls_active && cfg.self_signed && cfg.tls_cert.is_none(),
            domains: cfg.domains.clone(),
            public_ip: cfg.public_ip.map(|ip| ip.to_string()),
            acme_production: cfg.acme_directory == LetsEncrypt::Production.url(),
            acme_directory: cfg.acme_directory.clone(),
            operator_token_path: auth
                .operator_token_path
                .as_ref()
                .map(|p| p.display().to_string()),
            viewer_token_path: auth
                .viewer_token_path
                .as_ref()
                .map(|p| p.display().to_string()),
            ip_cert: CertSlotStatus {
                enabled: tls_active
                    && !cfg.self_signed
                    && !cfg.no_ip_cert
                    && cfg.public_ip.is_some(),
                subjects: cfg
                    .public_ip
                    .map(|ip| vec![ip.to_string()])
                    .unwrap_or_default(),
                ..Default::default()
            },
            fqdn_cert: CertSlotStatus {
                enabled: tls_active && !cfg.self_signed && !cfg.domains.is_empty(),
                ..Default::default()
            },
            todo_mcp_enabled: persisted_web_cfg.todo_mcp_enabled,
            todo_mcp_path: persisted_web_cfg
                .todo_mcp_enabled
                .then(|| "/mcp/todo".to_string()),
            todo_mcp_project: persisted_web_cfg
                .todo_mcp_project
                .or_else(|| Some(project_root.display().to_string())),
            ..Default::default()
        },
    );
    if cfg.execution.is_some() {
        if let Some(h) = super::upgrade_watch::spawn_binary_upgrade_watcher(
            store_dir.clone(),
            project_root.clone(),
            Arc::clone(&tracker),
            shutdown_rx.clone(),
        ) {
            bg_tasks.push(h);
        }
    }
    #[cfg(feature = "ai")]
    let project_root_for_rep = project_root.clone();
    let state = WebState::new(
        store_dir.clone(),
        project_root,
        Arc::clone(&auth),
        events,
        tls_active,
        cfg.trusted_proxies.clone(),
        tls_active,
        Arc::clone(&tracker),
        Arc::clone(&acme_renew),
    )
    .with_listener_policy(
        listener_is_loopback,
        cfg.proxy_protocol,
        cfg.domains
            .iter()
            .map(|d| DynamicCertResolver::normalize_sni(d))
            .collect(),
        tls_provenance.clone(),
        cfg.acme_ca_cert.clone(),
    );
    let app = build_app_router(state);
    #[cfg(feature = "ai")]
    if let Some(proj) = crate::project::Project::resolve(&project_root_for_rep) {
        let jpath = store_dir
            .join("tasks")
            .join(format!("{}.sqlite", proj.scope));
        bg_tasks.push(
            crate::api::tasks::issues::todo::auto_replicate::spawn_replication_actor(
                store_dir.clone(),
                jpath,
                proj.root,
                shutdown_rx.clone(),
            ),
        );
    }

    if let Some(plain_addr) = cfg.http_only {
        let listener = bind_listener_with_diag("--http-only", plain_addr).await?;
        let bound = listener.local_addr().map_err(|e| e.to_string())?;
        let host = if bound.ip().is_unspecified() {
            if bound.is_ipv6() {
                "[::1]".into()
            } else {
                "127.0.0.1".into()
            }
        } else if bound.is_ipv6() {
            format!("[{}]", bound.ip())
        } else {
            bound.ip().to_string()
        };
        tracker.update(|st| {
            st.running = true;
            st.http_addr = Some(bound.to_string());
            st.local_url = Some(format!("http://{host}:{}", bound.port()));
            st.public_url = cfg.domains.first().map(|d| format!("https://{d}"));
        });
        write_status_file(cfg.status_file.as_deref(), Some(bound), None, false);
        eprintln!(
            "backmux web: listening on http://{bound} (--http-only / TLS terminated upstream)"
        );
        if cfg.open_browser {
            launch_browser_with_code(
                &auth,
                "http",
                bound,
                cfg.domains.first().map(String::as_str),
            );
        }
        let res = serve_plain_loop(listener, app, loop_gate, shutdown_rx).await;
        tracker.update(|st| st.running = false);
        let _ = shutdown_tx.send(true);
        for h in bg_tasks {
            let _ = h.await;
        }
        return res;
    }

    if let Some(local_addr) = cfg.local_http {
        let local_listener = bind_listener_with_diag("--local-http", local_addr).await?;
        let bound = local_listener.local_addr().map_err(|e| e.to_string())?;
        let local_gate = LoopGate {
            listener_is_loopback: true,
            proxy_protocol: false,
            trusted_proxies: Arc::from([]),
            tls_provenance: TlsProvenanceCell::new(TlsProvenance::PlainHttp),
            tls_resolver: None,
        };
        tracker.update(|st| {
            // Don't announce readiness until all requested listeners are bound.
            st.running =
                !cfg.remote_enabled && cfg.proxy_http.is_none() && cfg.proxy_https.is_none();
            st.http_addr = Some(bound.to_string());
            st.local_http_addr = Some(bound.to_string());
            st.local_url = Some(format!("http://{bound}"));
        });
        eprintln!("backmux web: local listener on http://{bound} (never PROXY protocol)");
        if !cfg.remote_enabled && cfg.proxy_http.is_none() && cfg.proxy_https.is_none() {
            write_status_file(cfg.status_file.as_deref(), Some(bound), None, false);
            let res = serve_plain_loop(local_listener, app, local_gate, shutdown_rx).await;
            tracker.update(|st| st.running = false);
            let _ = shutdown_tx.send(true);
            for h in bg_tasks {
                let _ = h.await;
            }
            return res;
        }
        let local_app = app.clone();
        let local_rx = shutdown_rx.clone();
        bg_tasks.push(tokio::spawn(async move {
            let _ = serve_plain_loop(local_listener, local_app, local_gate, local_rx).await;
        }));
    }

    if let Some(proxy_addr) = cfg.proxy_http {
        let proxy_listener = bind_listener_with_diag("--proxy-http", proxy_addr).await?;
        let bound = proxy_listener.local_addr().map_err(|e| e.to_string())?;
        let proxy_gate = LoopGate {
            listener_is_loopback: false,
            proxy_protocol: cfg.proxy_protocol,
            trusted_proxies: Arc::from(cfg.trusted_proxies.clone()),
            tls_provenance: TlsProvenanceCell::new(TlsProvenance::PlainHttp),
            tls_resolver: None,
        };
        tracker.update(|st| st.proxy_http_addr = Some(bound.to_string()));
        eprintln!("backmux web: proxy HTTP listener on http://{bound}");
        if !cfg.remote_enabled && cfg.proxy_https.is_none() {
            tracker.update(|st| {
                st.running = true;
                if st.local_url.is_none() {
                    st.local_url = Some(format!("http://{bound}"));
                }
            });
            write_status_file(cfg.status_file.as_deref(), Some(bound), None, false);
            let res = serve_plain_loop(proxy_listener, app, proxy_gate, shutdown_rx).await;
            tracker.update(|st| st.running = false);
            let _ = shutdown_tx.send(true);
            for h in bg_tasks {
                let _ = h.await;
            }
            return res;
        }
        let proxy_app = app.clone();
        let proxy_rx = shutdown_rx.clone();
        bg_tasks.push(tokio::spawn(async move {
            let _ = serve_plain_loop(proxy_listener, proxy_app, proxy_gate, proxy_rx).await;
        }));
    }

    let resolver = Arc::new(DynamicCertResolver::new());
    let tls_bind = if cfg.remote_enabled {
        cfg.https_addr
    } else {
        cfg.proxy_https.unwrap_or(cfg.https_addr)
    };
    let manual_tls = match (&cfg.tls_cert, &cfg.tls_key) {
        (Some(crt), Some(key)) => {
            let cert_pem =
                std::fs::read(crt).map_err(|e| format!("Failed to read {}: {e}", crt.display()))?;
            let key_pem =
                std::fs::read(key).map_err(|e| format!("Failed to read {}: {e}", key.display()))?;
            let loaded = load_certified_key_from_pem(&cert_pem, &key_pem)?;
            tracker.update(|st| super::access::manual_status(st, &loaded));
            if !loaded.dns_names.is_empty() {
                resolver.set_fqdn_certs(&loaded.dns_names, Arc::clone(&loaded.key));
            }
            if !cfg.domains.is_empty() {
                resolver.set_fqdn_certs(&cfg.domains, Arc::clone(&loaded.key));
            }
            resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
            tls_provenance.set(TlsProvenance::VerifiedAcmeOrManual);
            true
        }
        (None, None) if cfg.self_signed => {
            let mut sans = vec![
                "127.0.0.1".to_string(),
                "::1".to_string(),
                "localhost".to_string(),
            ];
            if let Some(ip) = cfg.public_ip {
                sans.push(ip.to_string());
            }
            for addr in [Some(tls_bind), cfg.proxy_https].into_iter().flatten() {
                if !addr.ip().is_unspecified() {
                    sans.push(addr.ip().to_string());
                }
            }
            sans.extend(cfg.domains.clone());
            if let Some(ip) = cfg.lan_desktop {
                sans.push(ip.to_string());
            }
            let (cert_pem, key_pem) = issue_lan_server_pem(&store_dir, &sans)?;
            let loaded = load_certified_key_from_pem(cert_pem.as_bytes(), key_pem.as_bytes())?;
            if !loaded.dns_names.is_empty() {
                resolver.set_fqdn_certs(&loaded.dns_names, Arc::clone(&loaded.key));
            }
            resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
            tls_provenance.set(TlsProvenance::LanCaOrSelfSigned);
            true
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("Specify both --tls-cert and --tls-key together.".into());
        }
        (None, None) => false,
    };

    let https_listener = bind_listener_with_diag("HTTPS listener", tls_bind).await?;
    let https_bound = https_listener.local_addr().map_err(|e| e.to_string())?;

    let proxy_tls = if let Some(addr) = cfg.proxy_https.filter(|_| cfg.remote_enabled) {
        let listener = bind_listener_with_diag("--proxy-https", addr).await?;
        let bound = listener.local_addr().map_err(|e| e.to_string())?;
        tracker.update(|st| st.proxy_https_addr = Some(bound.to_string()));
        Some(listener)
    } else {
        None
    };

    let mut http_bound = None;
    if !manual_tls {
        let http_listener = bind_listener_with_diag("HTTP-01 listener", cfg.http_addr).await?;
        http_bound = Some(http_listener.local_addr().map_err(|e| e.to_string())?);

        let tokens = new_challenge_tokens();
        let redirect_cfg = (!cfg.no_http_redirect).then(|| HttpsRedirectConfig {
            https_port: cfg.external_https_port.unwrap_or(https_bound.port()),
            fallback_host: cfg
                .domains
                .first()
                .cloned()
                .or_else(|| cfg.public_ip.map(|ip| ip.to_string()))
                .unwrap_or_else(|| "localhost".into()),
        });
        let http01_router = build_http01_router(Arc::clone(&tokens), redirect_cfg);
        let mut http_shutdown = shutdown_rx.clone();
        bg_tasks.push(tokio::spawn(async move {
            let _ = axum::serve(http_listener, http01_router)
                .with_graceful_shutdown(async move {
                    let _ = http_shutdown.changed().await;
                })
                .await;
        }));

        let acme_cfg = AcmeConfig {
            directory_url: cfg.acme_directory.clone(),
            cache_dir: cfg
                .acme_cache_dir
                .clone()
                .unwrap_or_else(|| store_dir.join("web").join("acme")),
            contact_email: cfg.acme_email.clone(),
            ca_cert_pem: cfg.acme_ca_cert.clone(),
            public_ip: cfg.public_ip,
            domains: cfg.domains.clone(),
            disable_ip_cert: cfg.no_ip_cert,
            challenge_poll_timeout: Duration::from_secs(cfg.acme_timeout_secs),
            tls_provenance: Some(tls_provenance.clone()),
        };
        let (cached_ip, cached_fqdn) = preload_cached_certs(&acme_cfg, &resolver);
        if cached_ip.is_some() || cached_fqdn.is_some() {
            tls_provenance.set(TlsProvenance::VerifiedAcmeOrManual);
        }
        if cached_ip.is_none() && cfg.domains.is_empty() {
            let mut sans = vec![
                "127.0.0.1".to_string(),
                "::1".to_string(),
                "localhost".to_string(),
            ];
            if let Some(ip) = cfg.public_ip {
                sans.push(ip.to_string());
            }
            if let Ok((cert_pem, key_pem)) = issue_lan_server_pem(&store_dir, &sans) {
                if let Ok(loaded) =
                    load_certified_key_from_pem(cert_pem.as_bytes(), key_pem.as_bytes())
                {
                    resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
                }
            }
        }
        if let Some(c) = &cached_ip {
            tracker.update_cert("ip", |s| {
                s.enabled = true;
                s.not_after_unix = Some(c.not_after_unix);
                s.subjects = c.ip_addrs.iter().map(ToString::to_string).collect();
                s.last_result = Some("cached".into());
            });
        }
        if let Some(c) = &cached_fqdn {
            tracker.update_cert("fqdn", |s| {
                s.enabled = true;
                s.not_after_unix = Some(c.not_after_unix);
                s.subjects = if c.dns_names.is_empty() {
                    cfg.domains.clone()
                } else {
                    c.dns_names.clone()
                };
                s.last_result = Some("cached".into());
            });
        }
        bg_tasks.extend(spawn_acme_loops(
            acme_cfg,
            tokens,
            Arc::clone(&resolver),
            cached_ip,
            cached_fqdn,
            Arc::clone(&acme_renew),
            Arc::clone(&tracker),
            shutdown_rx.clone(),
        ));
    }

    let local_host = if https_bound.ip().is_unspecified() {
        if https_bound.is_ipv6() {
            "[::1]".into()
        } else {
            "127.0.0.1".into()
        }
    } else if https_bound.is_ipv6() {
        format!("[{}]", https_bound.ip())
    } else {
        https_bound.ip().to_string()
    };
    tracker.update(|st| {
        st.running = true;
        st.http_addr = http_bound.map(|a| a.to_string());
        st.https_addr = Some(https_bound.to_string());
        st.local_url
            .get_or_insert_with(|| format!("https://{local_host}:{}", https_bound.port()));
        st.public_url = super::listeners::public_url(&cfg, https_bound.port());
    });
    write_status_file(
        cfg.status_file.as_deref(),
        http_bound,
        Some(https_bound),
        true,
    );
    if cfg.lan_discovery {
        if let Some(h) = super::discovery::spawn_discovery_responder(
            store_dir.clone(),
            cfg.advertise_name.clone(),
            https_bound,
            shutdown_rx.clone(),
        ) {
            bg_tasks.push(h);
        }
    }
    eprintln!("backmux web: listening on https://{https_bound}");
    if cfg.open_browser {
        let host = cfg
            .domains
            .first()
            .map(String::as_str)
            .or_else(|| cfg.public_ip.map(|_| ""))
            .filter(|s| !s.is_empty());
        launch_browser_with_code(&auth, "https", https_bound, host);
    }
    loop_gate.tls_resolver = Some(Arc::clone(&resolver));
    let tls_cfg = build_server_config(resolver);
    let acceptor = TlsAcceptor::from(tls_cfg);
    let res = serve_tls_endpoints(
        https_listener,
        proxy_tls,
        cfg.remote_enabled && cfg.proxy_http.is_some(),
        acceptor,
        app,
        loop_gate,
        shutdown_rx,
    )
    .await;
    tracker.update(|st| st.running = false);
    let _ = shutdown_tx.send(true);
    for h in bg_tasks {
        let _ = h.await;
    }
    res
}
