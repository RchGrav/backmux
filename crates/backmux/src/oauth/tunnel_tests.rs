//! Tests of the tunnel's completion callback and shutdown order.
use super::*;
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

struct CountCompletions(AtomicUsize);

impl TunnelSink for CountCompletions {
    fn on_open(&self, _conn_id: u32, _port: u16) {}
    fn on_data(&self, _conn_id: u32, _data: &[u8]) {}
    fn on_close(&self, _conn_id: u32) {}
    fn on_complete(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn listener(sink: &Arc<CountCompletions>) -> TunnelListener {
    let bound = TcpListener::bind("127.0.0.1:0").unwrap();
    TunnelListener::from_listener(
        bound,
        Arc::clone(sink) as Arc<dyn TunnelSink>,
        Duration::from_secs(10),
    )
    .unwrap()
}

#[test]
fn completion_is_reported_once() {
    let sink = Arc::new(CountCompletions(AtomicUsize::new(0)));
    let tunnel = listener(&sink);
    tunnel.state.mark_completed();
    tunnel.state.mark_completed();
    assert_eq!(sink.0.load(Ordering::SeqCst), 1);
    tunnel.shutdown();
}

/// A connection thread that finishes after shutdown must not call the sink:
/// its owner frees it once shutdown returns (shim_oauth_destroy).
#[test]
fn no_completion_after_shutdown() {
    let sink = Arc::new(CountCompletions(AtomicUsize::new(0)));
    let tunnel = listener(&sink);
    tunnel.shutdown();
    tunnel.state.mark_completed();
    assert_eq!(sink.0.load(Ordering::SeqCst), 0);
}

#[test]
fn shutdown_wakes_accept_loop_promptly() {
    let sink = Arc::new(CountCompletions(AtomicUsize::new(0)));
    let tunnel = listener(&sink);
    thread::sleep(Duration::from_millis(20));
    let start = Instant::now();
    tunnel.shutdown();
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "shutdown took {:?}, expected immediate wakeup",
        start.elapsed()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn idle_tunnel_accept_thread_does_not_poll() {
    let sink = Arc::new(CountCompletions(AtomicUsize::new(0)));
    let tunnel = listener(&sink);
    let target_comm = format!("bm-oauth-{}", tunnel.port());

    let find_tid_and_vcs = || -> Option<(String, u64, char)> {
        let entries = std::fs::read_dir("/proc/self/task").ok()?;
        for entry in entries {
            let Ok(entry) = entry else { continue; };
            let tid = entry.file_name().to_string_lossy().into_owned();
            let Ok(comm) = std::fs::read_to_string(format!("/proc/self/task/{tid}/comm")) else {
                continue;
            };
            if comm.trim() != target_comm {
                continue;
            }
            let Ok(stat) = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")) else {
                continue;
            };
            let Some(state) = stat
                .rsplit(')')
                .next()
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.chars().next())
            else {
                continue;
            };
            let Ok(status) = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")) else {
                continue;
            };
            let Some(vcs) = status
                .lines()
                .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
                .and_then(|s| s.trim().parse::<u64>().ok())
            else {
                continue;
            };
            return Some((tid, vcs, state));
        }
        None
    };

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut initial_vcs = None;
    while Instant::now() < deadline {
        if let Some((_, vcs, 'S')) = find_tid_and_vcs() {
            initial_vcs = Some(vcs);
            break;
        }
        thread::yield_now();
    }
    let vcs0 = initial_vcs.expect("accept thread did not reach sleeping state");
    thread::sleep(Duration::from_millis(250));
    let (_, vcs1, _) = find_tid_and_vcs().expect("accept thread missing");
    assert_eq!(
        vcs1 - vcs0,
        0,
        "idle tunnel accept thread woke up {} times during 250 ms",
        vcs1 - vcs0
    );
    tunnel.shutdown();
}
