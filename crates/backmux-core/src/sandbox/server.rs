//! Host-side sandbox proxy server: `proxy.sock`, live reload `ctl.sock`,
//! `-p` host TCP -> per-port Unix socket forwarders, and `life_fd` lifecycle.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::sandbox::allowlist::AllowList;
use crate::sandbox::http::{handle_client, init_blocked_log, send_error, ProxyContext};
use crate::sandbox::policy_watch::PolicyStore;
use crate::sandbox::relay::relay_port_with_idle_timeout;
use crate::sandbox::unix_sock::{
    bind_unix_0600, cleanup_short_sock_target, close_and_cleanup_unix_listener,
    connect_unix_nofollow,
};

const MAX_ACTIVE_CONNS: usize = 64;
const MAX_PORT_CONNS: usize = 64;
const ACCEPT_ERR_BACKOFF: Duration = Duration::from_millis(50);

/// After an accept error: true to accept again at once (a client that hung
/// up before its accept, or a signal). Out of descriptors or memory, no event
/// reports one freed: wait 50 ms, less if the life pipe closes, then false.
fn retry_accept(e: &io::Error, life_fd: libc::c_int) -> bool {
    if e.kind() == io::ErrorKind::Interrupted || matches!(e.raw_os_error(), Some(libc::ECONNABORTED | libc::EPROTO)) {
        return true;
    }
    let mut pfd = libc::pollfd { fd: life_fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: pfd is one valid pollfd; poll ignores a negative fd and just waits.
    unsafe { libc::poll(&mut pfd, 1, ACCEPT_ERR_BACKOFF.as_millis() as libc::c_int) };
    false
}

#[derive(Debug, Clone)]
pub struct PortForward {
    pub host_ip: String,
    pub host_port: u16,
    pub sandbox_port: u16,
}

pub struct ProxyServerConfig {
    pub sandbox_dir: PathBuf,
    pub network_name: String,
    pub allow_hosts: Vec<String>,
    pub ports: Vec<PortForward>,
    pub allow_loopback: bool,
    pub bind_tcp_proxy: bool,
    pub ready_fd: i32,
    pub life_fd: i32,
}

struct BoundListeners {
    proxy: UnixListener,
    tcp_proxy: Option<(TcpListener, u16)>,
    ctl: UnixListener,
    ports: Vec<(TcpListener, PathBuf)>,
}

struct ConnGuard {
    counter: Arc<AtomicUsize>,
}

impl ConnGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        counter: Arc::clone(counter),
                    })
                }
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn create_dir_0700(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn notify_ready(ready_fd: i32, msg: &[u8]) {
    if ready_fd >= 0 {
        // SAFETY: ready_fd is an owned pipe fd passed from the launcher.
        unsafe {
            let _ = libc::write(ready_fd, msg.as_ptr().cast(), msg.len());
            let _ = libc::close(ready_fd);
        }
    }
}

fn handle_ctl_client(mut stream: UnixStream, policy: &PolicyStore) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let trimmed = first.trim();
    if trimmed == "STATUS" {
        if let Some((name, count)) = policy.status() {
            let _ = writeln!(stream, "OK {name} {count}");
        } else {
            let _ = writeln!(stream, "ERR lock poisoned");
        }
        return;
    }
    if let Some(net_name) = trimmed.strip_prefix("RELOAD ") {
        let net_name = net_name.trim().to_string();
        if net_name.is_empty() {
            let _ = writeln!(stream, "ERR empty network name");
            return;
        }
        let mut hosts = Vec::new();
        for _ in 0..65536 {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    let _ = writeln!(stream, "ERR unexpected EOF");
                    return;
                }
                Ok(_) => {
                    let l = line.trim();
                    if l == "END" {
                        break;
                    }
                    if !l.is_empty() {
                        hosts.push(l.to_string());
                    }
                }
                Err(_) => return,
            }
        }
        let new_list = AllowList::new(net_name, &hosts);
        if policy.reload(new_list).is_some() {
            let _ = writeln!(stream, "OK");
        } else {
            let _ = writeln!(stream, "ERR lock poisoned");
        }
        return;
    }
    let _ = writeln!(stream, "ERR unknown command");
}

fn relay_port_forward(host_tcp: TcpStream, port_sock_path: PathBuf) {
    let Ok(sb_unix) = connect_unix_nofollow(&port_sock_path) else {
        return;
    };
    relay_port_with_idle_timeout(host_tcp, sb_unix);
}

fn cleanup_sandbox_dir(dir: &Path) {
    cleanup_short_sock_target(&dir.join("bridge").join("proxy.sock"));
    cleanup_short_sock_target(&dir.join("ctl.sock"));
    let _ = fs::remove_dir_all(dir);
}

/// Runs the host-side sandbox proxy until `life_fd` reaches EOF (or error).
pub fn run_proxy_server(cfg: ProxyServerConfig) -> Result<(), String> {
    let bridge_dir = cfg.sandbox_dir.join("bridge");
    let mut owned_lock: Option<fs::File> = None;
    let setup_res: Result<BoundListeners, String> = (|| {
        create_dir_0700(&cfg.sandbox_dir)
            .map_err(|e| format!("cannot create sandbox dir {}: {e}", cfg.sandbox_dir.display()))?;
        let lock_file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .mode(0o600)
            .open(cfg.sandbox_dir.join("lock"))
            .map_err(|e| format!("cannot open sandbox lock: {e}"))?;
        // SAFETY: valid fd; exclusive non-blocking flock held for server lifetime.
        if unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("sandbox dir lock already held".to_string());
        }
        owned_lock = Some(lock_file);
        create_dir_0700(&bridge_dir)
            .map_err(|e| format!("cannot create sandbox bridge dir: {e}"))?;

        let proxy_sock = bridge_dir.join("proxy.sock");
        let ctl_sock = cfg.sandbox_dir.join("ctl.sock");
        let proxy_listener = bind_unix_0600(&proxy_sock)
            .map_err(|e| format!("cannot bind proxy socket: {e}"))?;
        let tcp_proxy = if cfg.bind_tcp_proxy {
            let tcp = TcpListener::bind("127.0.0.1:0")
                .map_err(|e| format!("cannot bind loopback TCP proxy: {e}"))?;
            tcp.set_nonblocking(true)
                .map_err(|e| format!("cannot set TCP proxy nonblocking: {e}"))?;
            let port = tcp
                .local_addr()
                .map_err(|e| format!("cannot read TCP proxy port: {e}"))?
                .port();
            Some((tcp, port))
        } else {
            None
        };
        let ctl_listener = bind_unix_0600(&ctl_sock)
            .map_err(|e| format!("cannot bind control socket: {e}"))?;

        let mut port_listeners = Vec::with_capacity(cfg.ports.len());
        for (idx, p) in cfg.ports.iter().enumerate() {
            let ip: IpAddr = p
                .host_ip
                .parse()
                .map_err(|_| format!("invalid publish host IP '{}'", p.host_ip))?;
            let sa = SocketAddr::new(ip, p.host_port);
            let tcp = TcpListener::bind(sa)
                .map_err(|e| format!("cannot bind publish port {sa}: {e}"))?;
            tcp.set_nonblocking(true)
                .map_err(|e| format!("cannot set publish listener nonblocking: {e}"))?;
            let port_sock = bridge_dir.join(format!("port_{idx}.sock"));
            port_listeners.push((tcp, port_sock));
        }
        Ok(BoundListeners {
            proxy: proxy_listener,
            tcp_proxy,
            ctl: ctl_listener,
            ports: port_listeners,
        })
    })();

    let BoundListeners {
        proxy: proxy_listener,
        tcp_proxy,
        ctl: ctl_listener,
        ports: port_listeners,
    } = match setup_res {
        Ok(v) => v,
        Err(msg) => {
            if let Some(lock_file) = owned_lock {
                cleanup_sandbox_dir(&cfg.sandbox_dir);
                drop(lock_file);
            }
            let err_frame = format!("E{msg}");
            notify_ready(cfg.ready_fd, err_frame.as_bytes());
            return Err(msg);
        }
    };

    let policy = Arc::new(PolicyStore::new(AllowList::new(
        cfg.network_name,
        &cfg.allow_hosts,
    )));
    let active_conns = Arc::new(AtomicUsize::new(0));
    let active_port_conns = Arc::new(AtomicUsize::new(0));
    let ctx = Arc::new(ProxyContext {
        policy: Arc::clone(&policy),
        allow_loopback: cfg.allow_loopback,
        blocked_log: init_blocked_log(&cfg.sandbox_dir),
    });

    if let Some((_, port)) = &tcp_proxy {
        let ready = format!("R{port}");
        notify_ready(cfg.ready_fd, ready.as_bytes());
    } else {
        notify_ready(cfg.ready_fd, b"R");
    }

    let proxy_sock_path = bridge_dir.join("proxy.sock");
    let mut fds: Vec<libc::pollfd> = Vec::with_capacity(4 + port_listeners.len());
    fds.push(libc::pollfd {
        fd: proxy_listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    fds.push(libc::pollfd {
        fd: ctl_listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    let tcp_proxy_idx = tcp_proxy.as_ref().map(|(tcp, _)| {
        let idx = fds.len();
        fds.push(libc::pollfd {
            fd: tcp.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        idx
    });
    let life_idx = if cfg.life_fd >= 0 {
        let idx = fds.len();
        fds.push(libc::pollfd {
            fd: cfg.life_fd,
            events: libc::POLLIN,
            revents: 0,
        });
        Some(idx)
    } else {
        None
    };
    let port_base = fds.len();
    for (tcp, _) in &port_listeners {
        fds.push(libc::pollfd {
            fd: tcp.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
    }

    loop {
        for pfd in &mut fds {
            pfd.revents = 0;
        }
        // SAFETY: fds points to a valid slice of libc::pollfd.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        if let Some(li) = life_idx {
            let rev = fds[li].revents;
            if rev & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                break;
            }
            if rev & libc::POLLIN != 0 {
                let mut b = [0u8; 16];
                // SAFETY: cfg.life_fd is a valid pipe read fd.
                let n = unsafe { libc::read(cfg.life_fd, b.as_mut_ptr().cast(), b.len()) };
                if n <= 0 {
                    break;
                }
            }
        }

        if fds[0].revents & libc::POLLIN != 0 {
            loop {
                match proxy_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let Some(guard) = ConnGuard::try_acquire(&active_conns, MAX_ACTIVE_CONNS) else {
                            send_error(
                                &mut stream,
                                503,
                                "Service Unavailable",
                                None,
                                "Proxy connection limit\n",
                            );
                            continue;
                        };
                        let c = Arc::clone(&ctx);
                        if thread::Builder::new()
                            .name("bm-proxy-conn".to_string())
                            .spawn(move || {
                                let _guard = guard;
                                handle_client(stream, c);
                            })
                            .is_err()
                        {
                            // guard dropped automatically on spawn error
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => if retry_accept(&e, cfg.life_fd) { continue } else { break },
                }
            }
        }

        if fds[1].revents & libc::POLLIN != 0 {
            loop {
                match ctl_listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        handle_ctl_client(stream, &policy);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => if retry_accept(&e, cfg.life_fd) { continue } else { break },
                }
            }
        }

        if let (Some(ti), Some((tcp, _))) = (tcp_proxy_idx, &tcp_proxy) {
            if fds[ti].revents & libc::POLLIN != 0 {
                loop {
                    match tcp.accept() {
                        Ok((stream, _)) => {
                            let Some(guard) = ConnGuard::try_acquire(&active_conns, MAX_ACTIVE_CONNS) else {
                                drop(stream);
                                continue;
                            };
                            let sp = proxy_sock_path.clone();
                            let _ = thread::Builder::new()
                                .name("bm-tcp-proxy".to_string())
                                .spawn(move || {
                                    let _guard = guard;
                                    relay_port_forward(stream, sp);
                                });
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => if retry_accept(&e, cfg.life_fd) { continue } else { break },
                    }
                }
            }
        }

        for (idx, (tcp, port_sock)) in port_listeners.iter().enumerate() {
            if fds[port_base + idx].revents & libc::POLLIN != 0 {
                loop {
                    match tcp.accept() {
                        Ok((stream, _)) => {
                            let Some(guard) = ConnGuard::try_acquire(&active_port_conns, MAX_PORT_CONNS) else {
                                drop(stream);
                                continue;
                            };
                            let sp = port_sock.clone();
                            let _ = thread::Builder::new()
                                .name("bm-port-fwd".to_string())
                                .spawn(move || {
                                    let _guard = guard;
                                    relay_port_forward(stream, sp);
                                });
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => if retry_accept(&e, cfg.life_fd) { continue } else { break },
                    }
                }
            }
        }
    }

    drop(port_listeners);
    drop(tcp_proxy);
    close_and_cleanup_unix_listener(ctl_listener);
    close_and_cleanup_unix_listener(proxy_listener);
    cleanup_sandbox_dir(&cfg.sandbox_dir);
    drop(owned_lock);
    if cfg.life_fd >= 0 {
        // SAFETY: owned fd.
        unsafe {
            let _ = libc::close(cfg.life_fd);
        }
    }
    Ok(())
}

/// Sends a live `RELOAD` command to a running sandbox proxy's `ctl.sock`.
pub fn reload_proxy(
    ctl_sock_path: &Path,
    network_name: &str,
    allow_hosts: &[String],
) -> Result<(), String> {
    let mut stream = connect_unix_nofollow(ctl_sock_path)
        .map_err(|e| format!("cannot connect to sandbox proxy control socket: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut payload = format!("RELOAD {network_name}\n");
    for h in allow_hosts {
        payload.push_str(h);
        payload.push('\n');
    }
    payload.push_str("END\n");
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed to send reload command: {e}"))?;
    let _ = stream.flush();

    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| format!("failed to read reload reply: {e}"))?;
    let line = resp.trim();
    if line == "OK" {
        Ok(())
    } else {
        Err(format!("sandbox proxy reload failed: {line}"))
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "server_accept_tests.rs"]
mod accept_tests;
