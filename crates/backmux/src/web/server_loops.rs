//! Plain HTTP and TLS accept loops with PROXY protocol parsing, `ClientAddr`
//! injection, and universal off-LAN verified-TLS enforcement.
use super::auth_config::{check_offlan_tls_gate, TlsProvenanceCell};
use super::proxy_proto::{read_proxy_protocol, resolve_client_ip, ClientAddr};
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

/// Shared gate configuration checked on every HTTP/WebSocket request.
#[derive(Clone)]
pub struct LoopGate {
    pub proxy_protocol: bool,
    pub trusted_proxies: Arc<[IpAddr]>,
    pub tls_provenance: TlsProvenanceCell,
}

fn check_request_gate(
    req: &mut HyperRequest<Incoming>,
    client_addr: SocketAddr,
    gate: &LoopGate,
) -> Result<(), &'static str> {
    let xff = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok());
    let via_trusted_proxy = gate.trusted_proxies.contains(&client_addr.ip());
    let effective_ip = resolve_client_ip(client_addr, &gate.trusted_proxies, xff);
    req.extensions_mut()
        .insert(ClientAddr(SocketAddr::new(effective_ip, client_addr.port())));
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
                        let denied = check_request_gate(&mut req, client_addr, &conn_gate).err();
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
                    let hyper_svc = hyper::service::service_fn(move |mut req: HyperRequest<Incoming>| {
                        let denied = check_request_gate(&mut req, client_addr, &conn_gate).err();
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
