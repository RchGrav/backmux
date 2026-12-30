//! Runtime server configuration and CLI argument parsing for `backmux web`.
use instant_acme::LetsEncrypt;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// Runtime configuration parsed from `backmux web` / `backmux todo web`.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub execution: Option<crate::api::ExecutionRef>,
    pub http_addr: SocketAddr,
    pub https_addr: SocketAddr,
    pub http_only: Option<SocketAddr>,
    pub local_http: Option<SocketAddr>,
    pub proxy_http: Option<SocketAddr>,
    pub proxy_https: Option<SocketAddr>,
    pub remote_enabled: bool,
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
    pub(crate) lan_desktop: Option<std::net::Ipv4Addr>,
    pub self_signed: bool,
    pub lan_discovery: bool,
    pub advertise_name: Option<String>,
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
            execution: None,
            http_addr: "0.0.0.0:80".parse().unwrap(),
            https_addr: "0.0.0.0:443".parse().unwrap(),
            http_only: None,
            local_http: None,
            proxy_http: None,
            proxy_https: None,
            remote_enabled: false,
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
            lan_desktop: None,
            self_signed: false,
            lan_discovery: true,
            advertise_name: None,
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
                cfg.http_addr = next(&mut i)?
                    .parse()
                    .map_err(|e| format!("Invalid --http-addr: {e}"))?;
            }
            "--https-addr" => {
                cfg.https_addr = next(&mut i)?
                    .parse()
                    .map_err(|e| format!("Invalid --https-addr: {e}"))?;
            }
            "--http-only" | "--no-tls" => {
                let raw = next(&mut i)?;
                cfg.http_only = Some(
                    raw.parse()
                        .map_err(|e| format!("Invalid --http-only: {e}"))?,
                );
            }
            "--local-http" => {
                let raw = next(&mut i)?;
                cfg.local_http = Some(
                    raw.parse()
                        .map_err(|e| format!("Invalid --local-http: {e}"))?,
                );
            }
            "--proxy-http" => {
                let raw = next(&mut i)?;
                cfg.proxy_http = Some(
                    raw.parse()
                        .map_err(|e| format!("Invalid --proxy-http: {e}"))?,
                );
            }
            "--proxy-https" => {
                let raw = next(&mut i)?;
                cfg.proxy_https = Some(
                    raw.parse()
                        .map_err(|e| format!("Invalid --proxy-https: {e}"))?,
                );
            }
            "--remote-enabled" => cfg.remote_enabled = true,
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
            "--no-lan-discovery" => cfg.lan_discovery = false,
            "--advertise-name" => cfg.advertise_name = Some(next(&mut i)?),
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
                return Err(format!(
                    "Unknown web option '{other}'. Run 'backmux help web' for usage."
                ));
            }
        }
        i += 1;
    }
    Ok(cfg)
}
