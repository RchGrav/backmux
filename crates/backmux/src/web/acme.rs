//! Independent ACME (RFC 8555 / RFC 8738 / RFC 9773) issuance and renewal loops.
use super::acme_http01::{ChallengeTokenGuard, ChallengeTokens};
use super::state::StatusTracker;
use super::tls_resolver::{load_certified_key_from_pem, DynamicCertResolver, LoadedCert};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use time::OffsetDateTime;
use tokio::sync::{watch, Notify};

const SHORTLIVED_PROFILE: &str = "shortlived";
const IP_RENEW_BEFORE: Duration = Duration::from_secs(96 * 3600); // 4 days (~160h lifetime)
const IP_CHECK_INTERVAL: Duration = Duration::from_secs(12 * 3600);
const FQDN_RENEW_BEFORE: Duration = Duration::from_secs(30 * 24 * 3600); // 30 days (90d lifetime)
const FQDN_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const BACKOFF_INITIAL: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(3600);

/// Configuration for independent IP (shortlived) and FQDN certificate management.
#[derive(Clone)]
pub struct AcmeConfig {
    pub directory_url: String,
    pub cache_dir: PathBuf,
    pub contact_email: Option<String>,
    pub ca_cert_pem: Option<PathBuf>,
    pub public_ip: Option<IpAddr>,
    pub domains: Vec<String>,
    pub disable_ip_cert: bool,
    pub challenge_poll_timeout: Duration,
    pub tls_provenance: Option<super::auth_config::TlsProvenanceCell>,
}

impl Default for AcmeConfig {
    fn default() -> Self {
        Self {
            directory_url: LetsEncrypt::Staging.url().to_string(),
            cache_dir: PathBuf::from("acme"),
            contact_email: None,
            ca_cert_pem: None,
            public_ip: None,
            domains: Vec::new(),
            disable_ip_cert: false,
            challenge_poll_timeout: Duration::from_secs(120),
            tls_provenance: None,
        }
    }
}

/// Write a secret or certificate file atomically with mode `0600` on Unix.
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    static TMP_SEQ: crate::AtomicU64 = crate::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{}.tmp.{}.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id(),
        seq
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("Failed to create {}: {e}", tmp.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to write {}: {e}", tmp.display())
        })?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Failed to rename {} to {}: {e}", tmp.display(), path.display())
    })
}

fn dir_hash(directory_url: &str) -> String {
    let mut h = Sha256::new();
    h.update(directory_url.as_bytes());
    h.finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn account_path(cfg: &AcmeConfig) -> PathBuf {
    cfg.cache_dir
        .join(format!("account-{}.json", dir_hash(&cfg.directory_url)))
}

fn slot_paths(cfg: &AcmeConfig, slot: &str) -> (PathBuf, PathBuf) {
    let tag = dir_hash(&cfg.directory_url);
    (
        cfg.cache_dir.join(format!("{slot}-{tag}.crt.pem")),
        cfg.cache_dir.join(format!("{slot}-{tag}.key.pem")),
    )
}

fn load_cached_cert(cfg: &AcmeConfig, slot: &str) -> Option<LoadedCert> {
    let (crt, key) = slot_paths(cfg, slot);
    let cert_pem = std::fs::read(&crt).ok()?;
    let key_pem = std::fs::read(&key).ok()?;
    match load_certified_key_from_pem(&cert_pem, &key_pem) {
        Ok(loaded) if loaded.is_valid_at(SystemTime::now()) => Some(loaded),
        Ok(_) => {
            eprintln!("backmux web: cached {slot} certificate is expired; will renew");
            None
        }
        Err(e) => {
            eprintln!("backmux web: ignoring unreadable cached {slot} certificate: {e}");
            None
        }
    }
}

/// Immediately populate the TLS resolver from any valid cached certificates on disk.
pub fn preload_cached_certs(cfg: &AcmeConfig, resolver: &DynamicCertResolver) -> (Option<LoadedCert>, Option<LoadedCert>) {
    let ip_cert = if !cfg.disable_ip_cert {
        if let Some(target_ip) = cfg.public_ip {
            load_cached_cert(cfg, "ip").filter(|c| c.ip_addrs.contains(&target_ip))
        } else {
            None
        }
    } else {
        None
    };
    if let Some(c) = &ip_cert {
        resolver.set_ip_fallback(Some(Arc::clone(&c.key)));
        eprintln!(
            "backmux web: loaded cached IP certificate (expires in {}h)",
            c.remaining_validity(SystemTime::now()).as_secs() / 3600
        );
    }

    let fqdn_cert = if !cfg.domains.is_empty() {
        load_cached_cert(cfg, "fqdn").filter(|c| {
            cfg.domains
                .iter()
                .all(|d| c.dns_names.contains(&DynamicCertResolver::normalize_sni(d)))
        })
    } else {
        None
    };
    if let Some(c) = &fqdn_cert {
        let names = if c.dns_names.is_empty() {
            cfg.domains.clone()
        } else {
            c.dns_names.clone()
        };
        resolver.set_fqdn_certs(&names, Arc::clone(&c.key));
        eprintln!(
            "backmux web: loaded cached FQDN certificate for {} (expires in {}d)",
            names.join(", "),
            c.remaining_validity(SystemTime::now()).as_secs() / 86_400
        );
    }
    (ip_cert, fqdn_cert)
}

async fn load_or_create_account(cfg: &AcmeConfig) -> Result<Account, String> {
    let builder = match &cfg.ca_cert_pem {
        Some(pem) => Account::builder_with_root(pem),
        None => Account::builder(),
    }
    .map_err(|e| format!("Failed to initialize ACME HTTP client: {e}"))?;

    let path = account_path(cfg);
    if let Ok(raw) = tokio::fs::read(&path).await {
        match serde_json::from_slice::<AccountCredentials>(&raw) {
            Ok(creds) => {
                return builder
                    .from_credentials(creds)
                    .await
                    .map_err(|e| format!("Failed to restore ACME account from {}: {e}", path.display()));
            }
            Err(e) => {
                eprintln!(
                    "backmux web: ignoring invalid ACME account cache {}: {e}",
                    path.display()
                );
            }
        }
    }

    let contact_str = cfg.contact_email.as_deref().map(|email| {
        if email.starts_with("mailto:") {
            email.to_string()
        } else {
            format!("mailto:{email}")
        }
    });
    let contact_slice: Vec<&str> = contact_str.as_deref().into_iter().collect();
    let new_account = NewAccount {
        contact: &contact_slice,
        terms_of_service_agreed: true,
        only_return_existing: false,
    };
    let builder = match &cfg.ca_cert_pem {
        Some(pem) => Account::builder_with_root(pem),
        None => Account::builder(),
    }
    .map_err(|e| format!("Failed to initialize ACME HTTP client: {e}"))?;

    let (account, creds) = builder
        .create(&new_account, cfg.directory_url.clone(), None)
        .await
        .map_err(|e| format!("Failed to create ACME account at {}: {e}", cfg.directory_url))?;
    let json = serde_json::to_vec_pretty(&creds)
        .map_err(|e| format!("Failed to serialize ACME account credentials: {e}"))?;
    write_atomic_private(&path, &json)?;
    eprintln!("backmux web: created and saved ACME account at {}", path.display());
    Ok(account)
}

async fn issue_order(
    account: &Account,
    identifiers: &[Identifier],
    profile: Option<&str>,
    replaces: Option<&instant_acme::CertificateIdentifier<'static>>,
    tokens: &ChallengeTokens,
    poll_timeout: Duration,
) -> Result<(String, String), String> {
    let mut order = if let Some(rep) = replaces {
        let mut req = NewOrder::new(identifiers).replaces(rep.clone());
        if let Some(p) = profile {
            req = req.profile(p);
        }
        match account.new_order(&req).await {
            Ok(o) => o,
            Err(_) => {
                let mut fallback = NewOrder::new(identifiers);
                if let Some(p) = profile {
                    fallback = fallback.profile(p);
                }
                account
                    .new_order(&fallback)
                    .await
                    .map_err(|e| format!("ACME new_order failed: {e}"))?
            }
        }
    } else {
        let mut req = NewOrder::new(identifiers);
        if let Some(p) = profile {
            req = req.profile(p);
        }
        account
            .new_order(&req)
            .await
            .map_err(|e| format!("ACME new_order failed: {e}"))?
    };

    let mut guards = Vec::new();
    let mut authorizations = order.authorizations();
    while let Some(res) = authorizations.next().await {
        let mut authz = res.map_err(|e| format!("ACME authorization fetch failed: {e}"))?;
        match authz.status {
            AuthorizationStatus::Valid => continue,
            AuthorizationStatus::Pending => {}
            other => {
                return Err(format!("Unexpected ACME authorization status: {other:?}"));
            }
        }
        let mut challenge = authz
            .challenge(ChallengeType::Http01)
            .ok_or_else(|| "ACME server did not offer an http-01 challenge.".to_string())?;
        let token = challenge.token.clone();
        let key_auth = challenge.key_authorization().as_str().to_string();
        guards.push(ChallengeTokenGuard::insert(Arc::clone(tokens), token, key_auth));
        challenge
            .set_ready()
            .await
            .map_err(|e| format!("HTTP-01 challenge failed. Check public TCP 80. {e}"))?;
    }

    let policy = RetryPolicy::new()
        .initial_delay(Duration::from_millis(250))
        .backoff(1.8)
        .timeout(poll_timeout);
    let status = order
        .poll_ready(&policy)
        .await
        .map_err(|e| format!("HTTP-01 validation failed. Check DNS and public TCP 80. {e}"))?;
    drop(guards);
    if status != OrderStatus::Ready {
        return Err(format!("HTTP-01 validation failed. Check DNS and public TCP 80 (status: {status:?})."));
    }

    let key_pem = order
        .finalize()
        .await
        .map_err(|e| format!("ACME order finalization failed: {e}"))?;
    let cert_pem = order
        .poll_certificate(&policy)
        .await
        .map_err(|e| format!("ACME certificate download failed: {e}"))?;
    Ok((cert_pem, key_pem))
}

async fn next_sleep_for_cert(
    account: &Account,
    slot: &'static str,
    cert: Option<&LoadedCert>,
    renew_before: Duration,
    max_check: Duration,
    tracker: &StatusTracker,
) -> Duration {
    let Some(cert) = cert else {
        return Duration::ZERO;
    };
    let remaining = cert.remaining_validity(SystemTime::now());
    if remaining <= renew_before {
        return Duration::ZERO;
    }
    let fallback_wait = remaining.saturating_sub(renew_before).min(max_check);
    if let Some(cert_id) = &cert.cert_id {
        if let Ok((info, _retry_after)) = account.renewal_info(cert_id).await {
            let start = info.suggested_window.start.unix_timestamp();
            let end = info.suggested_window.end.unix_timestamp();
            tracker.update_cert(slot, |s| {
                s.ari_window_start_unix = Some(start);
                s.ari_window_end_unix = Some(end);
            });
            let now = OffsetDateTime::now_utc();
            if now >= info.suggested_window.start {
                return Duration::ZERO;
            }
            if let Ok(until_start) = (info.suggested_window.start - now).try_into() {
                let d: Duration = until_start;
                return d.min(max_check);
            }
        }
    }
    fallback_wait
}

/// Wait until `delay` elapses, manual renewal is notified, or shutdown fires.
/// Returns `(keep_running, manual_renew)`.
async fn wait_or_shutdown(
    delay: Duration,
    renew_notify: &Notify,
    shutdown: &mut watch::Receiver<bool>,
) -> (bool, bool) {
    if delay.is_zero() {
        return (!*shutdown.borrow(), false);
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => (!*shutdown.borrow(), false),
        _ = renew_notify.notified() => (!*shutdown.borrow(), true),
        res = shutdown.changed() => (res.is_ok() && !*shutdown.borrow(), false),
    }
}

/// Spawn the independent IP (`shortlived`, RFC 8738) and FQDN ACME renewal tasks.
#[allow(clippy::too_many_arguments)]
pub fn spawn_acme_loops(
    cfg: AcmeConfig,
    tokens: ChallengeTokens,
    resolver: Arc<DynamicCertResolver>,
    initial_ip: Option<LoadedCert>,
    initial_fqdn: Option<LoadedCert>,
    renew_notify: Arc<Notify>,
    tracker: Arc<StatusTracker>,
    shutdown: watch::Receiver<bool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    // Concurrent DNS and IP orders share one registration and one account file.
    let registration = Arc::new(tokio::sync::OnceCell::new());
    let mut handles = Vec::new();
    if !cfg.disable_ip_cert {
        if let Some(ip) = cfg.public_ip {
            let cfg_ip = cfg.clone();
            let tokens_ip = Arc::clone(&tokens);
            let resolver_ip = Arc::clone(&resolver);
            let shutdown_ip = shutdown.clone();
            handles.push(tokio::spawn(run_loop(
                "ip",
                cfg_ip,
                Arc::clone(&registration),
                vec![Identifier::Ip(ip)],
                Some(SHORTLIVED_PROFILE),
                IP_RENEW_BEFORE,
                IP_CHECK_INTERVAL,
                tokens_ip,
                resolver_ip,
                initial_ip,
                Arc::clone(&renew_notify),
                Arc::clone(&tracker),
                shutdown_ip,
            )));
        }
    }
    if !cfg.domains.is_empty() {
        let ids: Vec<Identifier> = cfg
            .domains
            .iter()
            .map(|d| Identifier::Dns(DynamicCertResolver::normalize_sni(d)))
            .collect();
        handles.push(tokio::spawn(run_loop(
            "fqdn",
            cfg,
            registration,
            ids,
            None,
            FQDN_RENEW_BEFORE,
            FQDN_CHECK_INTERVAL,
            tokens,
            resolver,
            initial_fqdn,
            renew_notify,
            tracker,
            shutdown,
        )));
    }
    handles
}

#[allow(clippy::too_many_arguments)]
async fn run_loop(
    slot: &'static str,
    cfg: AcmeConfig,
    registration: Arc<tokio::sync::OnceCell<Account>>,
    identifiers: Vec<Identifier>,
    profile: Option<&'static str>,
    renew_before: Duration,
    check_interval: Duration,
    tokens: ChallengeTokens,
    resolver: Arc<DynamicCertResolver>,
    mut current: Option<LoadedCert>,
    renew_notify: Arc<Notify>,
    tracker: Arc<StatusTracker>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backoff = BACKOFF_INITIAL;
    let mut force_renew = false;
    let mut account: Option<Account> = None;
    loop {
        if *shutdown.borrow() {
            break;
        }
        if account.is_none() {
            match registration.get_or_try_init(|| load_or_create_account(&cfg)).await {
                Ok(acc) => {
                    account = Some(acc.clone());
                    backoff = BACKOFF_INITIAL;
                }
                Err(e) => {
                    eprintln!("backmux web: ACME {slot} account setup failed ({e}); retrying in {}s", backoff.as_secs());
                    tracker.update_cert(slot, |s| {
                        s.last_attempt_unix = Some(super::state::now_unix());
                        s.last_result = Some(format!("account error: {e}"));
                        s.last_error = s.last_result.clone();
                        s.next_check_unix = Some(super::state::now_unix() + backoff.as_secs() as i64);
                    });
                    let (cont, woken) = wait_or_shutdown(backoff, &renew_notify, &mut shutdown).await;
                    if !cont {
                        break;
                    }
                    force_renew = woken;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    continue;
                }
            }
        }
        let acc = account.as_ref().unwrap();
        if !force_renew {
            let wait = next_sleep_for_cert(acc, slot, current.as_ref(), renew_before, check_interval, &tracker).await;
            if !wait.is_zero() {
                tracker.update_cert(slot, |s| {
                    s.next_check_unix = Some(super::state::now_unix() + wait.as_secs() as i64);
                });
                let (cont, woken) = wait_or_shutdown(wait, &renew_notify, &mut shutdown).await;
                if !cont {
                    break;
                }
                if woken {
                    force_renew = true;
                }
                continue;
            }
        }
        force_renew = false;
        tracker.update_cert(slot, |s| {
            s.next_check_unix = None;
            s.last_attempt_unix = Some(super::state::now_unix());
            s.last_result = Some(if current.is_some() { "renewing" } else { "issuing" }.into());
        });
        let replaces = current.as_ref().and_then(|c| c.cert_id.as_ref());
        match issue_order(acc, &identifiers, profile, replaces, &tokens, cfg.challenge_poll_timeout).await {
            Ok((cert_pem, key_pem)) => {
                let parsed = load_certified_key_from_pem(cert_pem.as_bytes(), key_pem.as_bytes())
                    .and_then(|cert| super::access::verify_order(cert, slot, &cfg));
                match parsed {
                    Ok(loaded) => {
                        let (crt_path, key_path) = slot_paths(&cfg, slot);
                        let cache_error = write_atomic_private(&crt_path, cert_pem.as_bytes())
                            .and_then(|()| write_atomic_private(&key_path, key_pem.as_bytes())).err();
                        if let Some(e) = &cache_error {
                            eprintln!("backmux web: failed to persist {slot} certificate: {e}");
                        }
                        let subjects = if slot == "ip" {
                            resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
                            eprintln!("backmux web: installed shortlived IP certificate (expires in {}h)", loaded.remaining_validity(SystemTime::now()).as_secs() / 3600);
                            loaded.ip_addrs.iter().map(ToString::to_string).collect()
                        } else {
                            let names = loaded.dns_names.clone();
                            resolver.set_fqdn_certs(&names, Arc::clone(&loaded.key));
                            eprintln!("backmux web: installed FQDN certificate for {} (expires in {}d)", names.join(", "), loaded.remaining_validity(SystemTime::now()).as_secs() / 86_400);
                            names
                        };
                        if let Some(cell) = &cfg.tls_provenance {
                            cell.set(super::auth_config::TlsProvenance::VerifiedAcmeOrManual);
                        }
                        tracker.update_cert(slot, |s| {
                            s.enabled = true;
                            s.subjects = subjects;
                            s.not_after_unix = Some(loaded.not_after_unix);
                            s.last_attempt_unix = Some(super::state::now_unix());
                            s.ari_window_start_unix = None;
                            s.ari_window_end_unix = None;
                            s.last_error = cache_error;
                            s.last_result = Some("ok".into());
                        });
                        current = Some(loaded);
                        backoff = BACKOFF_INITIAL;
                    }
                    Err(e) => {
                        eprintln!("backmux web: issued {slot} certificate failed to parse: {e}");
                        tracker.update_cert(slot, |s| {
                            s.last_attempt_unix = Some(super::state::now_unix());
                            s.last_result = Some(format!("parse error: {e}"));
                            s.last_error = s.last_result.clone();
                            s.next_check_unix = Some(super::state::now_unix() + backoff.as_secs() as i64);
                        });
                        let (cont, woken) = wait_or_shutdown(backoff, &renew_notify, &mut shutdown).await;
                        if !cont {
                            break;
                        }
                        force_renew = woken;
                        backoff = (backoff * 2).min(BACKOFF_MAX);
                    }
                }
            }
            Err(e) => {
                if slot == "ip" {
                    eprintln!("backmux web: warning: IP certificate issuance failed (ensure public port 80 reaches this host, or pass --no-ip-cert): {e}; retrying in {}s", backoff.as_secs());
                } else {
                    eprintln!("backmux web: warning: FQDN certificate issuance failed: {e}; keeping existing cert and retrying in {}s", backoff.as_secs());
                }
                tracker.update_cert(slot, |s| {
                    s.last_attempt_unix = Some(super::state::now_unix());
                    s.last_result = Some(e.clone());
                    s.last_error = s.last_result.clone();
                    s.next_check_unix = Some(super::state::now_unix() + backoff.as_secs() as i64);
                });
                let (cont, woken) = wait_or_shutdown(backoff, &renew_notify, &mut shutdown).await;
                if !cont {
                    break;
                }
                force_renew = woken;
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}
