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
