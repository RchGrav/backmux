//! Pure-Rust RFC 6455 client WebSocket (`ws://` and `rustls` `wss://`).
//!
//! No Tokio or extra crates: uses `std::net::TcpStream`, `rustls` (under
//! `feature = "holder-tls"`), `rand`, and `th::pinot::web_http::ws_accept_key`.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;
use th::pinot::web_http::ws_accept_key;
use th::pinot::MAX_WIRE_PAYLOAD;

/// Parsed `ws://` or `wss://` URL components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WsUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl WsUrl {
    pub fn parse(raw: &str) -> io::Result<Self> {
        let (tls, rest) = if let Some(r) = raw.strip_prefix("wss://") {
            (true, r)
        } else if let Some(r) = raw.strip_prefix("ws://") {
            (false, r)
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WebSocket URL must start with ws:// or wss://",
            ));
        };
        let (authority, pq) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = if let Some(after) = authority.strip_prefix('[') {
            let end = after.find(']').ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "unterminated IPv6 literal")
            })?;
            let h = after[..end].to_string();
            let p = match after[end + 1..].strip_prefix(':') {
                Some(ps) => ps
                    .parse::<u16>()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?,
                None => if tls { 443 } else { 80 },
            };
            (h, p)
        } else if let Some((h, ps)) = authority.rsplit_once(':') {
            let p = ps
                .parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?;
            (h.to_string(), p)
        } else {
            (authority.to_string(), if tls { 443 } else { 80 })
        };
        if host.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty WebSocket host"));
        }
        Ok(Self {
            tls,
            host,
            port,
            path_and_query: pq.to_string(),
        })
    }

    pub fn host_header(&self) -> String {
        let default = if self.tls { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Transport stream supporting plain TCP (`ws://`) and `rustls` TLS (`wss://`).
pub enum WsStream {
    Plain(TcpStream),
    #[cfg(feature = "holder-tls")]
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for WsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for WsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.flush(),
        }
    }
}

use std::os::fd::AsRawFd;

impl WsStream {
    fn raw_fd(&self) -> i32 {
        match self {
            Self::Plain(s) => s.as_raw_fd(),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.sock.as_raw_fd(),
        }
    }

    fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_read_timeout(dur),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.sock.set_read_timeout(dur),
        }
    }

    fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_nonblocking(nb),
            #[cfg(feature = "holder-tls")]
            Self::Tls(s) => s.sock.set_nonblocking(nb),
        }
    }
}

/// Connected client-side RFC 6455 WebSocket carrying binary `PNSTRM01` frames.
pub struct WsConn {
    stream: WsStream,
    rx: Vec<u8>,
    frag: Vec<u8>,
}

/// Error distinguishing permanent HTTP auth rejection (`401`/`403`) from transient drops.
#[derive(Debug)]
pub enum WsConnectError {
    AuthRejected(u16),
    Io(io::Error),
}

impl From<io::Error> for WsConnectError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl WsConn {
    pub fn connect(url: &str, token: &str, ca_cert: Option<&Path>) -> Result<Self, WsConnectError> {
        let parsed = WsUrl::parse(url)?;
        let addr_str = format!("{}:{}", parsed.host, parsed.port);
        let addr = addr_str
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "cannot resolve host"))?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
        let _ = tcp.set_nodelay(true);
        tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(10)))?;

        let mut stream = if parsed.tls {
            connect_tls(tcp, &parsed.host, ca_cert)?
        } else {
            WsStream::Plain(tcp)
        };

        let mut key_raw = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut key_raw);
        let ws_key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key_raw);
        let expected_accept = ws_accept_key(&ws_key);

        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\
             Authorization: Bearer {}\r\nOrigin: {}://{}\r\n\r\n",
            parsed.path_and_query,
            parsed.host_header(),
            ws_key,
            token.trim(),
            if parsed.tls { "https" } else { "http" },
            parsed.host_header(),
        );
        stream.write_all(req.as_bytes())?;
        stream.flush()?;

        let mut head = Vec::new();
        let mut tmp = [0u8; 2048];
        let split = loop {
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WS handshake EOF").into());
            }
            head.extend_from_slice(&tmp[..n]);
            if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            if head.len() > 16384 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "WS header too large").into());
            }
        };

        let hdr_text = String::from_utf8_lossy(&head[..split]);
        let status_line = hdr_text.lines().next().unwrap_or("");
        if status_line.contains(" 401") {
            return Err(WsConnectError::AuthRejected(401));
        }
        if status_line.contains(" 403") {
            return Err(WsConnectError::AuthRejected(403));
        }
        if !status_line.contains(" 101") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected WS upgrade status: {status_line}"),
            )
            .into());
        }
        let got_accept = hdr_text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("sec-websocket-accept").then(|| v.trim())
        });
        if got_accept != Some(expected_accept.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Sec-WebSocket-Accept header",
            )
            .into());
        }

        let rx = head[split..].to_vec();
        Ok(Self {
            stream,
            rx,
            frag: Vec::new(),
        })
    }

    pub fn raw_fd(&self) -> i32 {
        self.stream.raw_fd()
    }

    pub fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
        self.stream.set_nonblocking(nb)
    }

    pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(dur)
    }

    pub fn send_binary(&mut self, payload: &[u8]) -> io::Result<()> {
        self.send_frame(0x2, payload)
    }

    pub fn send_close(&mut self) {
        let _ = self.send_frame(0x8, &[]);
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut mask = [0u8; 4];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut mask);
        let mut hdr = Vec::with_capacity(14 + payload.len());
        hdr.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            hdr.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            hdr.push(0x80 | 126);
            hdr.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            hdr.push(0x80 | 127);
            hdr.extend_from_slice(&(len as u64).to_be_bytes());
        }
        hdr.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            hdr.push(b ^ mask[i & 3]);
        }
        self.stream.write_all(&hdr)?;
        self.stream.flush()
    }

    /// Try to read and decode the next binary message. Returns `Ok(None)` on
    /// `WouldBlock`, `Err(UnexpectedEof)` on clean close or disconnect.
    pub fn try_recv_binary(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(msg) = self.decode_one()? {
                return Ok(Some(msg));
            }
            let mut tmp = [0u8; 8192];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WS closed")),
                Ok(n) => self.rx.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn decode_one(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if self.rx.len() < 2 {
                return Ok(None);
            }
            let fin = (self.rx[0] & 0x80) != 0;
            let op = self.rx[0] & 0x0f;
            let masked = (self.rx[1] & 0x80) != 0;
            let mut len = u64::from(self.rx[1] & 0x7f);
            let mut pos = 2usize;
            if len == 126 {
                if self.rx.len() < 4 {
                    return Ok(None);
                }
                len = u64::from(u16::from_be_bytes([self.rx[2], self.rx[3]]));
                pos = 4;
            } else if len == 127 {
                if self.rx.len() < 10 {
                    return Ok(None);
                }
                len = u64::from_be_bytes(self.rx[2..10].try_into().unwrap());
                pos = 10;
            }
            let len = usize::try_from(len)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "WS frame too large"))?;
            if len > MAX_WIRE_PAYLOAD + 64 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "WS payload > 1 MiB"));
            }
            let mask_len = if masked { 4 } else { 0 };
            if self.rx.len() < pos + mask_len + len {
                return Ok(None);
            }
            let mask = if masked {
                [self.rx[pos], self.rx[pos + 1], self.rx[pos + 2], self.rx[pos + 3]]
            } else {
                [0u8; 4]
            };
            pos += mask_len;
            let mut data = self.rx[pos..pos + len].to_vec();
            if masked {
                for (i, b) in data.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
            self.rx.drain(..pos + len);
            match op {
                0x8 => {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WS close frame"));
                }
                0x9 => {
                    let _ = self.send_frame(0xA, &data);
                }
                0xA => {}
                0x0 => {
                    self.frag.extend_from_slice(&data);
                    if self.frag.len() > MAX_WIRE_PAYLOAD + 64 {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "WS frag > 1 MiB"));
                    }
                    if fin {
                        return Ok(Some(std::mem::take(&mut self.frag)));
                    }
                }
                0x2 => {
                    if fin {
                        return Ok(Some(data));
                    }
                    self.frag = data;
                }
                _ => {}
            }
        }
    }
}

#[cfg(feature = "holder-tls")]
fn connect_tls(tcp: TcpStream, host: &str, ca_cert: Option<&Path>) -> io::Result<WsStream> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, ServerName};
    use std::sync::Arc;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    let mut loaded = false;
    if let Some(pem_path) = ca_cert {
        for cert in CertificateDer::pem_file_iter(pem_path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("CA cert: {e}")))?
        {
            let cert = cert.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            roots
                .add(cert)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            loaded = true;
        }
    } else {
        for candidate in [
            "/etc/ssl/cert.pem",
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
        ] {
            let p = Path::new(candidate);
            if !p.exists() {
                continue;
            }
            if let Ok(iter) = CertificateDer::pem_file_iter(p) {
                for cert in iter.flatten() {
                    if roots.add(cert).is_ok() {
                        loaded = true;
                    }
                }
                if loaded {
                    break;
                }
            }
        }
    }
    if !loaded {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no TLS CA certificates loaded (pass --ca-cert <pem>)",
        ));
    }
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid TLS server name"))?;
    let conn = rustls::ClientConnection::new(Arc::new(cfg), server_name)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(WsStream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp))))
}

#[cfg(not(feature = "holder-tls"))]
fn connect_tls(_tcp: TcpStream, _host: &str, _ca_cert: Option<&Path>) -> io::Result<WsStream> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "wss:// requires compiling with feature 'holder-tls'",
    ))
}

