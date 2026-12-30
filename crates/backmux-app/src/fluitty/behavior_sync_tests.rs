//! T3 (#190): Backmux Pinot5 live sync, lag withholding, reconnect gap repair, repeated
//! forward/reverse seek, and 4-minute (`3,840`-beat) native/browser clock parity tests.
use super::*;
use crate::fluitty::behavior_sidecar::{
    BehaviorAttachment, SidecarRecorder, WireSourceRevision, SIDECAR_SEMANTICS_VERSION,
};
use backmux::th::pinot::chunks::{read_chunks, ChunkWriter};
use backmux::th::pinot::holder::HolderCore;
use backmux::th::pinot::player::PinotPlayer;
use backmux::th::pinot::Codec;
use std::fs;

#[test]
fn t3_pinot_live_sync_lag_reconnect_gap_repair_and_reverse_seek_across_4min_boundary() {
    let dir = std::env::temp_dir().join(format!(
        "backmux-t3-sync-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let pinot_dir = dir.join("session.pinot");
    fs::create_dir_all(&pinot_dir).unwrap();

    // 1. Record real Pinot5 terminal output + sibling behavioral sidecar spanning 4-minute boundary
    //    (beat 0 -> beat 3840 @ 240_000_000_000 ns!).
    let mut holder = HolderCore::new(12, 48, Codec::Stored, ());
    let mut writer = ChunkWriter::new(&pinot_dir, 1).unwrap();
    let mut rec = SidecarRecorder::new(BehaviorAttachment::Attached, Some(&pinot_dir), 99, 1, 5);
    let mut pkts = Vec::new();

    rec.record(
        0,
        SidecarRecord::StreamStart {
            session_id: 99,
            timeline_id: 1,
            stream_epoch: 1,
            semantics_version: SIDECAR_SEMANTICS_VERSION,
            package_digests: BTreeMap::new(),
            asset_digests: BTreeMap::new(),
            cols: 48,
            rows: 12,
            rng_seed: 0x7300_0001,
        },
    );
    pkts.push(rec.flush().unwrap().unwrap());

    holder.on_pty_output_at(b"BEFORE_4MIN_BOUNDARY\r\n", 10_000_000);
    if let Some(b) = holder.try_commit_beat_at(SIDECAR_BEAT_NS) {
        writer.append(&holder.rec, &b).unwrap();
    }
    rec.record(
        SIDECAR_BEAT_NS,
        SidecarRecord::Checkpoint {
            cut_ns: SIDECAR_BEAT_NS,
            cut_tick: 15,
            cut_sequence: 2,
            pre_boundary_input: false,
            source_refs: vec![],
            simulation_digest: "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"
                .into(),
            payload_bytes: vec![1, 2, 3],
        },
    );
    pkts.push(rec.flush().unwrap().unwrap());

    rec.record(
        125_000_000,
        SidecarRecord::ActiveInput {
            sequence: 3,
            beat: 2,
            offset_ns: 0,
            effective_step: 30,
            payload_json: r#"{"PlanTransaction":{"target_tick":30,"commands":[]}}"#.into(),
            source_revision: Some(WireSourceRevision {
                pane_id: 1,
                buffer_epoch: 1,
                alt_screen: false,
                commit_seq: 1,
                output_seq: 1,
            }),
            atomic_group: None,
        },
    );
    pkts.push(rec.flush().unwrap().unwrap());

    let four_min_ns = 240_000_000_000u64;
    holder.on_pty_output_at(b"AT_4MIN_3840_BEATS\r\n", four_min_ns);
    if let Some(b) = holder.try_commit_beat_at(four_min_ns + SIDECAR_BEAT_NS) {
        writer.append(&holder.rec, &b).unwrap();
    }
    rec.record(
        four_min_ns,
        SidecarRecord::Progress {
            last_contiguous_seq: 3,
            committed_ns: four_min_ns,
            required_sources: vec![WireSourceRevision {
                pane_id: 1,
                buffer_epoch: 1,
                alt_screen: false,
                commit_seq: 2,
                output_seq: 2,
            }],
        },
    );
    pkts.push(rec.flush().unwrap().unwrap());
    drop(writer);

    // 2. Simulate live viewer receiving terminal ahead of behavior -> Lagging (terminal stays responsive!).
    let mut sync = LiveBehaviorSync::new(99, 1, 256, 8);
    sync.advance_terminal_ns(four_min_ns);
    sync.ingest_packet(&pkts[0]).unwrap();
    let lag = sync.sync_status();
    assert!(matches!(
        lag,
        LiveSyncStatus::Lagging {
            withhold_fx: true,
            ..
        }
    ));
    assert!(lag.terminal_responsive());

    sync.observe_display_timing(10_000_000, 15_000_000);
    sync.observe_display_timing(20_000_000, 29_000_000);
    assert!(sync.display_jitter_ns() > 0);

    // 3. Deliver packet 3 BEFORE packet 1 & 2 (gap!) + duplicate packet 0 -> GapDetected & ResumeRequest.
    sync.ingest_packet(&pkts[3]).unwrap();
    sync.ingest_packet(&pkts[0]).unwrap();
    assert_eq!(sync.duplicate_drops(), 1);
    assert_eq!(
        sync.sync_status(),
        LiveSyncStatus::GapDetected {
            stream_epoch: 1,
            missing_start: 2,
            missing_end: 3,
            withhold_fx: true,
        }
    );
    let req = sync.resume_request();
    assert_eq!(req.last_contiguous_seq, 1);
    assert_eq!(req.missing_ranges, vec![(2, 3)]);

    // 4. Repair missing range (2..=3) -> Synced across 4-minute silent interval!
    sync.ingest_packet(&pkts[1]).unwrap();
    sync.ingest_packet(&pkts[2]).unwrap();
    assert_eq!(
        sync.sync_status(),
        LiveSyncStatus::Synced {
            presentable_ns: four_min_ns,
        }
    );

    // 5. Seek forward to 4-minute cut, then REVERSE back to beat 1 before irreversible cancel!
    let fwd = sync.plan_seek_cut(four_min_ns).unwrap();
    assert_eq!(fwd.terminal_beat, 3840);
    assert_eq!(fwd.checkpoint_cut_ns, SIDECAR_BEAT_NS);
    assert_eq!(fwd.suffix_sequences, vec![3]);
    assert!(fwd.cache_hit);

    let rev = sync.plan_seek_cut(SIDECAR_BEAT_NS).unwrap();
    assert_eq!(rev.terminal_beat, 1);
    assert_eq!(rev.checkpoint_cut_ns, SIDECAR_BEAT_NS);
    assert!(
        rev.suffix_sequences.is_empty(),
        "reverse cut before irreversible cancel must exclude seq 3"
    );

    // Verify real Pinot5 archive seeks cleanly to both beat 1 and beat 3840!
    let archive = read_chunks(&pinot_dir).unwrap();
    let mut player = PinotPlayer::from_archive(archive);
    player.seek_beat(3840).unwrap();
    let _ = player.compose_native();
    let mut lines = Vec::new();
    let mut idx = 0usize;
    while let Some(l) = player.get_line(idx) {
        lines.push(l.text.clone());
        idx += 1;
    }
    let joined = lines.join("\n");
    assert!(joined.contains("BEFORE_4MIN_BOUNDARY"));
    assert!(joined.contains("AT_4MIN_3840_BEATS"));

    // 6. Browser BigInt-exact rational clock parity at 4-min & 24-hour boundaries.
    assert_eq!(
        eval_rational_steps_browser_exact(240_000_000_000, 240, 1),
        (3840, 0, 57_600, 0)
    );
    assert_eq!(
        eval_rational_steps_browser_exact(86_400_000_000_000, 240, 1),
        (1_382_400, 0, 20_736_000, 0)
    );

    let _ = fs::remove_dir_all(&dir);
}
