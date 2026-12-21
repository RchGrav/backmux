//! Single-binary HTTPS + HTTP/2 + WebSocket server with ACME, manual TLS, and HTTP-only modes.
use super::acme::{preload_cached_certs, spawn_acme_loops, AcmeConfig};
use super::acme_http01::{build_http01_router, new_challenge_tokens, HttpsRedirectConfig};
use super::api::{build_app_router, WebState};
use super::auth::AuthStore;
use super::browser::launch_browser_with_code;
use super::events::{spawn_watchers, EventHub};
use super::proxy_proto::{read_proxy_protocol, ClientAddr};
use super::state::{CertSlotStatus, StatusTracker, WebMode, WebStatusFile};
use super::tls_resolver::{
    build_server_config, ensure_ring_provider, generate_self_signed_pem,
    load_certified_key_from_pem, DynamicCertResolver,
};
use hyper::Request as HyperRequest;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoBuilder;
use hyper_util::service::TowerToHyperService;
use instant_acme::LetsEncrypt;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{watch, Notify};
use tokio_rustls::TlsAcceptor;

/// Runtime configuration parsed from `backmux web` / `backmux todo web`.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub http_addr: SocketAddr,
    pub https_addr: SocketAddr,
    pub http_only: Option<SocketAddr>,
    pub external_https_port: Option<u16>,
    pub no_http_redirect: bool,
    pub acme_directory: String,
    pub acme_ca_cert: Option<PathBuf>,
    pub acme_email: Option<String>,
    pub acme_cache_dir: Option<PathBuf>,
    pub domains: Vec<String>,
    pub public_ip: Option<IpAddr>,
    pub no_ip_cert: bool,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub self_signed: bool,
    pub proxy_protocol: bool,
    pub trusted_proxies: Vec<IpAddr>,
    pub project_root: Option<PathBuf>,
    pub operator_token_secret: Option<String>,
    pub viewer_token_secret: Option<String>,
    pub print_token: bool,
    pub open_browser: bool,
    pub status_file: Option<PathBuf>,
    pub acme_timeout_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            http_addr: "0.0.0.0:80".parse().unwrap(),
            https_addr: "0.0.0.0:443".parse().unwrap(),
            http_only: None,
            external_https_port: None,
            no_http_redirect: false,
            acme_directory: LetsEncrypt::Staging.url().to_string(),
            acme_ca_cert: None,
            acme_email: None,
            acme_cache_dir: None,
            domains: Vec::new(),
            public_ip: None,
            no_ip_cert: false,
            tls_cert: None,
            tls_key: None,
            self_signed: false,
            proxy_protocol: false,
            trusted_proxies: Vec::new(),
            project_root: None,
            operator_token_secret: None,
            viewer_token_secret: None,
            print_token: false,
            open_browser: false,
            status_file: None,
            acme_timeout_secs: 120,
        }
    }
}

pub fn parse_args(args: &[String]) -> Result<ServerConfig, String> {
    let mut cfg = ServerConfig::default();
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
            "--http-addr" => {
                cfg.http_addr = next(&mut i)?.parse().map_err(|e| format!("Invalid --http-addr: {e}"))?;
            }
            "--https-addr" => {
                cfg.https_addr = next(&mut i)?.parse().map_err(|e| format!("Invalid --https-addr: {e}"))?;
            }
            "--http-only" | "--no-tls" => {
                let raw = next(&mut i)?;
                cfg.http_only = Some(raw.parse().map_err(|e| format!("Invalid --http-only: {e}"))?);
            }
            "--external-https-port" => {
                cfg.external_https_port = Some(
                    next(&mut i)?
                        .parse()
                        .map_err(|e| format!("Invalid --external-https-port: {e}"))?,
                );
            }
            "--no-http-redirect" => cfg.no_http_redirect = true,
            "--acme-production" => cfg.acme_directory = LetsEncrypt::Production.url().to_string(),
            "--acme-staging" => cfg.acme_directory = LetsEncrypt::Staging.url().to_string(),
            "--acme-dir" => cfg.acme_directory = next(&mut i)?,
            "--acme-ca-cert" => cfg.acme_ca_cert = Some(PathBuf::from(next(&mut i)?)),
            "--acme-email" => cfg.acme_email = Some(next(&mut i)?),
            "--acme-cache-dir" => cfg.acme_cache_dir = Some(PathBuf::from(next(&mut i)?)),
            "--acme-timeout-secs" => {
                cfg.acme_timeout_secs = next(&mut i)?
                    .parse()
                    .map_err(|e| format!("Invalid --acme-timeout-secs: {e}"))?;
            }
            "--domain" => cfg.domains.push(next(&mut i)?),
            "--public-ip" => {
                cfg.public_ip = Some(
                    next(&mut i)?
                        .parse()
                        .map_err(|e| format!("Invalid --public-ip: {e}"))?,
                );
            }
            "--no-ip-cert" => cfg.no_ip_cert = true,
            "--tls-cert" => cfg.tls_cert = Some(PathBuf::from(next(&mut i)?)),
            "--tls-key" => cfg.tls_key = Some(PathBuf::from(next(&mut i)?)),
            "--self-signed" => cfg.self_signed = true,
            "--proxy-protocol" => cfg.proxy_protocol = true,
            "--trusted-proxy" => {
                cfg.trusted_proxies.push(
                    next(&mut i)?
                        .parse()
                        .map_err(|e| format!("Invalid --trusted-proxy: {e}"))?,
                );
            }
            "--project" | "--cwd" => cfg.project_root = Some(PathBuf::from(next(&mut i)?)),
            "--operator-token-secret" => cfg.operator_token_secret = Some(next(&mut i)?),
            "--viewer-token-secret" => cfg.viewer_token_secret = Some(next(&mut i)?),
            "--print-token" => cfg.print_token = true,
            "--open" => cfg.open_browser = true,
            "--status-file" => cfg.status_file = Some(PathBuf::from(next(&mut i)?)),
            other => {
                return Err(format!("Unknown web option '{other}'. Run 'backmux help web' for usage."));
            }
        }
        i += 1;
    }
    Ok(cfg)
}

pub fn run_cli(args: &[String], store_dir: PathBuf) -> Result<i32, String> {
    let cfg = parse_args(args)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Failed to start Tokio runtime: {e}"))?;
    rt.block_on(run_server(cfg, store_dir))?;
    Ok(0)
}

pub async fn run_server(cfg: ServerConfig, store_dir: PathBuf) -> Result<(), String> {
    ensure_ring_provider();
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

    let tls_active = cfg.http_only.is_none();
    let mode = if !tls_active {
        WebMode::HttpOnly
    } else if cfg.proxy_protocol || !cfg.trusted_proxies.is_empty() {
        WebMode::ReverseProxy
    } else {
        WebMode::Edge
    };
    let tracker = StatusTracker::new(
        &store_dir,
        WebStatusFile {
            pid: Some(std::process::id()),
            running: false,
            mode,
            tls: tls_active,
            domains: cfg.domains.clone(),
            public_ip: cfg.public_ip.map(|ip| ip.to_string()),
            acme_production: cfg.acme_directory == LetsEncrypt::Production.url(),
            acme_directory: cfg.acme_directory.clone(),
            operator_token_path: auth.operator_token_path.as_ref().map(|p| p.display().to_string()),
            viewer_token_path: auth.viewer_token_path.as_ref().map(|p| p.display().to_string()),
            ip_cert: CertSlotStatus {
                enabled: tls_active && !cfg.no_ip_cert && cfg.public_ip.is_some(),
                subjects: cfg.public_ip.map(|ip| vec![ip.to_string()]).unwrap_or_default(),
                ..Default::default()
            },
            fqdn_cert: CertSlotStatus {
                enabled: tls_active && !cfg.domains.is_empty(),
                subjects: cfg.domains.clone(),
                ..Default::default()
            },
            ..Default::default()
        },
    );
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
    );
    let app = build_app_router(state);

    if let Some(plain_addr) = cfg.http_only {
        let listener = TcpListener::bind(plain_addr)
            .await
            .map_err(|e| format!("Failed to bind --http-only {plain_addr}: {e}"))?;
        let bound = listener.local_addr().map_err(|e| e.to_string())?;
        let host = if bound.ip().is_unspecified() {
            if bound.is_ipv6() { "[::1]".into() } else { "127.0.0.1".into() }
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
        write_status_file(cfg.status_file.as_deref(), None, Some(bound), false);
        eprintln!("backmux web: listening on http://{bound} (--http-only / TLS terminated upstream)");
        if cfg.open_browser {
            launch_browser_with_code(&auth, "http", bound, cfg.domains.first().map(String::as_str));
        }
        let res = serve_plain_loop(listener, app, cfg.proxy_protocol, shutdown_rx).await;
        tracker.update(|st| st.running = false);
        let _ = shutdown_tx.send(true);
        for h in bg_tasks {
            let _ = h.await;
        }
        return res;
    }

    let resolver = Arc::new(DynamicCertResolver::new());
    let manual_tls = match (&cfg.tls_cert, &cfg.tls_key) {
        (Some(crt), Some(key)) => {
            let cert_pem = std::fs::read(crt).map_err(|e| format!("Failed to read {}: {e}", crt.display()))?;
            let key_pem = std::fs::read(key).map_err(|e| format!("Failed to read {}: {e}", key.display()))?;
            let loaded = load_certified_key_from_pem(&cert_pem, &key_pem)?;
            if !loaded.dns_names.is_empty() {
                resolver.set_fqdn_certs(&loaded.dns_names, Arc::clone(&loaded.key));
            }
            if !cfg.domains.is_empty() {
                resolver.set_fqdn_certs(&cfg.domains, Arc::clone(&loaded.key));
            }
            resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
            true
        }
        (None, None) if cfg.self_signed => {
            let mut sans = vec!["127.0.0.1".to_string(), "::1".to_string(), "localhost".to_string()];
            if let Some(ip) = cfg.public_ip {
                sans.push(ip.to_string());
            }
            sans.extend(cfg.domains.clone());
            let (cert_pem, key_pem) = generate_self_signed_pem(&sans)?;
            let loaded = load_certified_key_from_pem(cert_pem.as_bytes(), key_pem.as_bytes())?;
            if !loaded.dns_names.is_empty() {
                resolver.set_fqdn_certs(&loaded.dns_names, Arc::clone(&loaded.key));
            }
            resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
            true
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("Specify both --tls-cert and --tls-key together.".into());
        }
        (None, None) => false,
    };

    let https_listener = TcpListener::bind(cfg.https_addr)
        .await
        .map_err(|e| format!("Failed to bind HTTPS listener {}: {e}", cfg.https_addr))?;
    let https_bound = https_listener.local_addr().map_err(|e| e.to_string())?;

    let mut http_bound = None;
    if !manual_tls {
        let http_listener = TcpListener::bind(cfg.http_addr)
            .await
            .map_err(|e| format!("Failed to bind HTTP-01 listener {}: {e}", cfg.http_addr))?;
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
            cache_dir: cfg.acme_cache_dir.clone().unwrap_or_else(|| store_dir.join("web").join("acme")),
            contact_email: cfg.acme_email.clone(),
            ca_cert_pem: cfg.acme_ca_cert.clone(),
            public_ip: cfg.public_ip,
            domains: cfg.domains.clone(),
            disable_ip_cert: cfg.no_ip_cert,
            challenge_poll_timeout: Duration::from_secs(cfg.acme_timeout_secs),
        };
        let (cached_ip, cached_fqdn) = preload_cached_certs(&acme_cfg, &resolver);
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
                s.subjects = if c.dns_names.is_empty() { cfg.domains.clone() } else { c.dns_names.clone() };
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
        if https_bound.is_ipv6() { "[::1]".into() } else { "127.0.0.1".into() }
    } else if https_bound.is_ipv6() {
        format!("[{}]", https_bound.ip())
    } else {
        https_bound.ip().to_string()
    };
    tracker.update(|st| {
        st.running = true;
        st.http_addr = http_bound.map(|a| a.to_string());
        st.https_addr = Some(https_bound.to_string());
        st.local_url = Some(format!("https://{local_host}:{}", https_bound.port()));
        st.public_url = cfg
            .domains
            .first()
            .map(|d| format!("https://{d}"))
            .or_else(|| cfg.public_ip.map(|ip| format!("https://{ip}")));
    });
    write_status_file(cfg.status_file.as_deref(), http_bound, Some(https_bound), true);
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
    let tls_cfg = build_server_config(resolver);
    let acceptor = TlsAcceptor::from(tls_cfg);
    let res = serve_tls_loop(https_listener, acceptor, app, cfg.proxy_protocol, shutdown_rx).await;
    tracker.update(|st| st.running = false);
    let _ = shutdown_tx.send(true);
    for h in bg_tasks {
        let _ = h.await;
    }
    res
}

fn write_status_file(
    path: Option<&std::path::Path>,
    http_addr: Option<SocketAddr>,
    https_addr: Option<SocketAddr>,
    tls: bool,
) {
    let Some(path) = path else { return };
    let val = serde_json::json!({
        "http_addr": http_addr.map(|a| a.to_string()),
        "https_addr": https_addr.map(|a| a.to_string()),
        "tls": tls,
        "pid": std::process::id(),
    });
    let _ = super::acme::write_atomic_private(path, val.to_string().as_bytes());
}

async fn serve_plain_loop(
    listener: TcpListener,
    app: axum::Router,
    proxy_protocol: bool,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (mut stream, peer) = accepted.map_err(|e| e.to_string())?;
                let svc_app = app.clone();
                tokio::spawn(async move {
                    let client_ip = if proxy_protocol {
                        match read_proxy_protocol(&mut stream, peer).await {
                            Ok(addr) => addr,
                            Err(_) => return,
                        }
                    } else {
                        peer
                    };
                    let io = TokioIo::new(stream);
                    let service = TowerToHyperService::new(svc_app);
                    let hyper_svc = hyper::service::service_fn(move |mut req: HyperRequest<hyper::body::Incoming>| {
                        req.extensions_mut().insert(ClientAddr(client_ip));
                        let s = service.clone();
                        async move { hyper::service::Service::call(&s, req).await }
                    });
                    let _ = AutoBuilder::new(TokioExecutor::new())
                        .serve_connection_with_upgrades(io, hyper_svc)
                        .await;
                });
            }
        }
    }
    Ok(())
}

async fn serve_tls_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    app: axum::Router,
    proxy_protocol: bool,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (mut tcp, peer) = accepted.map_err(|e| e.to_string())?;
                let acc = acceptor.clone();
                let svc_app = app.clone();
                tokio::spawn(async move {
                    let client_ip = if proxy_protocol {
                        match read_proxy_protocol(&mut tcp, peer).await {
                            Ok(addr) => addr,
                            Err(_) => return,
                        }
                    } else {
                        peer
                    };
                    let Ok(tls_stream) = acc.accept(tcp).await else {
                        return;
                    };
                    let io = TokioIo::new(tls_stream);
                    let service = TowerToHyperService::new(svc_app);
                    let hyper_svc = hyper::service::service_fn(move |mut req: HyperRequest<hyper::body::Incoming>| {
                        req.extensions_mut().insert(ClientAddr(client_ip));
                        let s = service.clone();
                        async move { hyper::service::Service::call(&s, req).await }
                    });
                    let _ = AutoBuilder::new(TokioExecutor::new())
                        .serve_connection_with_upgrades(io, hyper_svc)
                        .await;
                });
            }
        }
    }
    Ok(())
}
