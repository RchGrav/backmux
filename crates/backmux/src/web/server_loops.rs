//! Plain HTTP and TLS accept loops with PROXY protocol parsing, `ClientAddr`
//! injection, and universal off-LAN verified-TLS enforcement.
use super::auth_config::{canonical_ip, check_offlan_tls_gate, TlsProvenanceCell};
use super::proxy_proto::{
    is_trusted_proxy, read_proxy_protocol, resolve_client_ip_headers, ClientAddr, RequestProvenance,
};
use axum::http::StatusCode;
use hyper::body::Incoming;
use hyper::{Request as HyperRequest, Response as HyperResponse};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoBuilder;
use hyper_util::service::TowerToHyperService;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

/// SHA-256 digest of the active TLS leaf certificate's SubjectPublicKeyInfo.
#[derive(Clone, Copy, Debug)]
pub struct TlsServerSpki(pub [u8; 32]);

impl TlsServerSpki {
    pub fn hex(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Shared gate configuration checked on every HTTP/WebSocket request.
#[derive(Clone)]
pub struct LoopGate {
    pub listener_is_loopback: bool,
    pub proxy_protocol: bool,
    pub trusted_proxies: Arc<[IpAddr]>,
    pub tls_provenance: TlsProvenanceCell,
    pub tls_resolver: Option<Arc<super::tls_resolver::DynamicCertResolver>>,
}

// HTTP/2 carries the target in :authority. Give all Host-based checks the
// same authority and reject ambiguous requests before forwarding to Axum.
fn normalize_authority<B>(req: &mut HyperRequest<B>) -> Result<(), &'static str> {
    use hyper::header::{HeaderValue, HOST};
    if req.version() != hyper::Version::HTTP_2 {
        return Ok(());
    }
    let Some(authority) = req.uri().authority() else {
        return Err("Missing HTTP/2 authority.");
    };
    let host = HeaderValue::from_str(authority.as_str()).map_err(|_| "Invalid HTTP/2 authority.")?;
    if req.headers().get_all(HOST).iter().any(|h| !h.as_bytes().eq_ignore_ascii_case(host.as_bytes())) {
        return Err("Conflicting Host and HTTP/2 authority.");
    }
    req.headers_mut().insert(HOST, host);
    Ok(())
}

fn check_request_gate(
    req: &mut HyperRequest<Incoming>,
    peer_addr: SocketAddr,
    client_addr: SocketAddr,
    gate: &LoopGate,
) -> Result<(), &'static str> {
    normalize_authority(req)?;
    let via_trusted_proxy = is_trusted_proxy(client_addr.ip(), &gate.trusted_proxies);
    let effective_ip = resolve_client_ip_headers(client_addr, &gate.trusted_proxies, req.headers())?;
    let proxy_enabled = gate.proxy_protocol || !gate.trusted_proxies.is_empty();
    req.extensions_mut()
        .insert(ClientAddr(SocketAddr::new(effective_ip, client_addr.port())));
    req.extensions_mut().insert(RequestProvenance {
        peer_ip: canonical_ip(peer_addr.ip()),
        client_ip: effective_ip,
        listener_is_loopback: gate.listener_is_loopback && !proxy_enabled,
        proxy_enabled,
    });
    check_offlan_tls_gate(Some(effective_ip), gate.tls_provenance.get(), via_trusted_proxy)
}

fn forbidden_response(msg: &'static str) -> HyperResponse<axum::body::Body> {
    HyperResponse::builder()
        .status(StatusCode::FORBIDDEN)
        .header("content-type", "text/plain; charset=utf-8")
        .body(axum::body::Body::from(msg))
        .expect("static response")
}

pub async fn serve_plain_loop(
    listener: TcpListener,
    app: axum::Router,
    gate: LoopGate,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (mut stream, peer) = accepted.map_err(|e| e.to_string())?;
                let svc_app = app.clone();
                let conn_gate = gate.clone();
                tokio::spawn(async move {
                    let client_addr = if conn_gate.proxy_protocol {
                        if conn_gate.trusted_proxies.is_empty()
                            || !is_trusted_proxy(peer.ip(), &conn_gate.trusted_proxies)
                        {
                            return;
                        }
                        match read_proxy_protocol(&mut stream, peer).await {
                            Ok(addr) => addr,
                            Err(_) => return,
                        }
                    } else {
                        peer
                    };
                    let io = TokioIo::new(stream);
                    let service = TowerToHyperService::new(svc_app);
                    let hyper_svc = hyper::service::service_fn(move |mut req: HyperRequest<Incoming>| {
                        let denied = check_request_gate(&mut req, peer, client_addr, &conn_gate).err();
                        let s = service.clone();
                        async move {
                            if let Some(msg) = denied {
                                return Ok::<_, std::convert::Infallible>(forbidden_response(msg));
                            }
                            hyper::service::Service::call(&s, req).await
                        }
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

pub(super) async fn serve_tls_endpoints(
    https_listener: TcpListener,
    proxy_tls: Option<TcpListener>,
    separate_http_proxy: bool,
    acceptor: TlsAcceptor,
    app: axum::Router,
    mut gate: LoopGate,
    shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    // A dedicated proxy listener owns the proxy protocol and its trust list.
    // Direct HTTPS clients must never have to send proxy metadata.
    let proxy_gate = gate.clone();
    if separate_http_proxy || proxy_tls.is_some() {
        gate.proxy_protocol = false;
        gate.trusted_proxies = Arc::from([]);
    }
    let Some(listener) = proxy_tls else {
        return serve_tls_loop(https_listener, acceptor, app, gate, shutdown).await;
    };
    let direct = serve_tls_loop(https_listener, acceptor.clone(), app.clone(), gate, shutdown.clone());
    let proxy = serve_tls_loop(listener, acceptor, app, proxy_gate, shutdown);
    tokio::select! {
        result = direct => result,
        result = proxy => result,
    }
}

pub async fn serve_tls_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    app: axum::Router,
    gate: LoopGate,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (mut tcp, peer) = accepted.map_err(|e| e.to_string())?;
                let acc = acceptor.clone();
                let svc_app = app.clone();
                let conn_gate = gate.clone();
                tokio::spawn(async move {
                    let client_addr = if conn_gate.proxy_protocol {
                        if conn_gate.trusted_proxies.is_empty()
                            || !is_trusted_proxy(peer.ip(), &conn_gate.trusted_proxies)
                        {
                            return;
                        }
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
                    let spki = conn_gate.tls_resolver.as_ref().and_then(|r| {
                        let sni = tls_stream.get_ref().1.server_name();
                        let ck = r.resolve_sni(sni)?;
                        let leaf = ck.cert.first()?;
                        crate::peer_mesh::transport_wss::extract_der_spki_sha256(leaf.as_ref())
                            .ok()
                            .map(TlsServerSpki)
                    });
                    let io = TokioIo::new(tls_stream);
                    let service = TowerToHyperService::new(svc_app);
                    let hyper_svc = hyper::service::service_fn(move |mut req: HyperRequest<Incoming>| {
                        let denied = check_request_gate(&mut req, peer, client_addr, &conn_gate).err();
                        if let Some(s) = spki {
                            req.extensions_mut().insert(s);
                        }
                        let s = service.clone();
                        async move {
                            if let Some(msg) = denied {
                                return Ok::<_, std::convert::Infallible>(forbidden_response(msg));
                            }
                            hyper::service::Service::call(&s, req).await
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::auth::check_same_origin;
    use hyper::{header::{HOST, ORIGIN}, Version};

    #[test]
    fn h2_login_checks_the_actual_authority_including_the_port() {
        let mut req = HyperRequest::builder()
            .version(Version::HTTP_2)
            .uri("https://10.20.30.247:8443/api/auth/session")
            .header(ORIGIN, "https://10.20.30.247:8443")
            .body(()).unwrap();
        normalize_authority(&mut req).unwrap();
        assert!(check_same_origin(req.headers()));
        for origin in ["https://10.20.30.247:8444", "https://example.org"] {
            req.headers_mut().insert(ORIGIN, origin.parse().unwrap());
            assert!(!check_same_origin(req.headers()));
        }
        req.headers_mut().insert(HOST, "example.org".parse().unwrap());
        assert!(normalize_authority(&mut req).is_err());
    }
}
