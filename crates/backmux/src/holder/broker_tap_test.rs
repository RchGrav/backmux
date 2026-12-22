use super::*;
#[cfg(test)]
#[test]
fn congested_timed_viewer_catches_up_without_dropping_a_partial_frame() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let mut client = TapClient {
        stream,
        rx: vec![],
        tx: vec![1; MAX_CLIENT_TX_BYTES],
        reasm: WireReassembler::new(),
        client_caps: Some(caps::WANT_TIMED_FRAMES),
        scroll_up: 0,
        drag: MouseDragState::default(),
        frag_id: 1,
        detached: false,
        closed: false,
        resync: false,
    };
    let mut core = HolderCore::new(8, 40, Codec::Stored, ());
    let frame = core.timed_live_frame(1, vec![1]);
    for _ in 0..3 {
        client.queue_frame(&frame);
    }
    assert!(!client.closed);
    assert_eq!(client.tx, vec![1; MAX_CLIENT_TX_BYTES]);
    core.on_pty_output(b"caught up");
    core.try_commit_beat_at(BEAT_NS).unwrap();
    let expected = core.timed_resync_frame(TimedFrameKind::LiveResync).encode();
    let n = expected.len();
    let receive = std::thread::spawn(move || {
        let mut bytes = vec![0; MAX_CLIENT_TX_BYTES + n];
        peer.read_exact(&mut bytes).unwrap();
        bytes
    });
    client.flush_tx(&core);
    drop(client);
    let bytes = receive.join().unwrap();
    assert!(bytes[..MAX_CLIENT_TX_BYTES].iter().all(|&b| b == 1));
    assert_eq!(bytes[MAX_CLIENT_TX_BYTES..], expected);
}
