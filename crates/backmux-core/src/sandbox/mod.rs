//! Host-side sandbox HTTP/HTTPS allow-list proxy and `-p` port forwarder.
//!
//! Runs on the host side outside `CLONE_NEWNET`, listening on a private Unix
//! domain socket bind-mounted into the sandbox. Enforces the active network's
//! host allow-list, defends against SSRF / DNS rebinding, verifies `CONNECT`
//! port 443 and TLS `ClientHello` SNI, supports live allow-list reloads with
//! immediate tunnel cut via a host-only control socket, and forwards `-p`
//! published host TCP ports into the sandbox over per-port Unix sockets.

pub mod allowlist;
pub mod http;
pub mod relay;
pub mod server;
pub mod tls_sni;
pub mod unix_sock;
