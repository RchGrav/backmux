//! Bounded registry of active and tombstoned remote/local `PNSTRM01` cords.
//!
//! Tracks each cord's live `PinotPlayer` snapshot so late-joining viewers receive
//! a true full keyframe (`LiveResync` or `[Dict, Frame]`) rather than a stale delta,
//! and unsealed `<240`-beat cords support immediate `/search`, `/export`, and `CTRL_SEEK`.

use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use th::pinot::archive::PinotArchive;
use th::pinot::block::{BeatRecord, PinotBlock};
use th::pinot::glyphs::GlyphSnapshot;
use th::pinot::holder::HolderCore;
use th::pinot::player::PinotPlayer;
use th::pinot::spool::{SpoolDir, SpoolKind};
use th::pinot::wire::{TimedFrameKind, Welcome, WireFrame};
use th::pinot::{Codec, Tick};
use tokio::sync::mpsc;

const MAX_CORDS: usize = 256;

pub(super) struct CordClientSlot {
    pub(super) tx: mpsc::Sender<Vec<u8>>,
    pub(super) needs_resync: bool,
    pub(super) is_operator: bool,
    pub(super) detached: bool,
    pub(super) want_timed: bool,
}

pub(super) struct CordEntry {
    token_hash: [u8; 32],
    pub(super) tombstoned: bool,
    pub(super) spool_dir: PathBuf,
    pub(super) confirmed_offset: u64,
    pub(super) holder_tx: Option<mpsc::UnboundedSender<Vec<u8>>>,
    pub(super) clients: HashMap<u64, CordClientSlot>,
    pub(super) next_cid: u64,
    pub(super) resize_owner: Option<u64>,
    welcome: Option<Welcome>,
    live_player: PinotPlayer,
    live_beat: u64,
    snapshot_gen: u64,
    boot_frag_id: u32,
}

impl CordEntry {
    fn new(token_hash: [u8; 32], spool_dir: PathBuf) -> Self {
        Self {
            token_hash,
            tombstoned: false,
            spool_dir,
            confirmed_offset: 0,
            holder_tx: None,
            clients: HashMap::new(),
            next_cid: 1,
            resize_owner: None,
            welcome: None,
            live_player: PinotPlayer::from_archive(PinotArchive::new(24, 80, Codec::Stored)),
            live_beat: 0,
            snapshot_gen: 1,
            boot_frag_id: 1,
        }
    }

    pub(super) fn snapshot_gen(&self) -> u64 {
        self.snapshot_gen
    }

    pub(super) fn materialized_logical(player: &PinotPlayer) -> Cow<'_, th::pinot::logical::LogicalArena> {
        if player.line_overlay.is_empty() {
            return Cow::Borrowed(&player.archive.logical);
        }
        let mut arena = player.archive.logical.clone();
        if let Some(&max_id) = player.line_overlay.keys().max() {
            if arena.lines.len() <= max_id {
                arena.lines.resize_with(max_id + 1, Default::default);
            }
        }
        for (&id, line) in &player.line_overlay {
            arena.lines[id] = line.clone();
        }
        Cow::Owned(arena)
    }

    pub(super) fn current_keyframe_pair(&self) -> (Vec<u8>, Vec<u8>) {
        let mut dict = Vec::new();
        self.live_player.glyphs.snapshot().encode(&mut dict);
        let logical_ref = Self::materialized_logical(&self.live_player);
        let safe_head = self.live_player.logical_head.min(logical_ref.lines.len() as u64);
        let frame = HolderCore::<()>::build_frame_keyframe_bytes(
            &self.live_player.spatial,
            &self.live_player.glyphs,
            &logical_ref,
            safe_head,
            self.live_player.logical_tail_bytes,
            self.live_player.mouse_mode,
        );
        (dict, frame)
    }

    pub(super) fn live_snapshot_archive(&self) -> PinotArchive {
        let rows = self.live_player.spatial.term_rows.max(1);
        let cols = self.live_player.spatial.term_cols.max(1);
        let mut arch = PinotArchive::new(rows, cols, Codec::Stored);
        arch.logical = Self::materialized_logical(&self.live_player).into_owned();
        let (_, frame_bytes) = self.current_keyframe_pair();
        if let Ok((mut rec, _)) = BeatRecord::decode(&frame_bytes, 0) {
            rec.beat_in_block = 0;
            let mut blk = PinotBlock::new(0, cols, self.live_player.spatial.h_spatial, 0);
            blk.push(rec);
            arch.blocks.push(blk);
            arch.total_beats = self.live_beat.saturating_add(1);
        }
        arch
    }

    pub(super) fn bootstrap_packets(&mut self, want_timed: bool) -> Vec<Vec<u8>> {
        let mut boot = Vec::new();
        if let Some(w) = self.welcome {
            boot.extend(WireFrame::Welcome(w).encode_packets(&mut self.boot_frag_id));
        }
        let (dict_bytes, frame_bytes) = self.current_keyframe_pair();
        if want_timed {
            let tf = WireFrame::TimedFrame {
                kind: TimedFrameKind::LiveResync,
                abs_tick: Tick::from_beat(self.live_beat).0,
                snapshot_gen: self.snapshot_gen,
                dict_bytes,
                frame_bytes,
            };
            boot.extend(tf.encode_packets(&mut self.boot_frag_id));
        } else {
            boot.extend(WireFrame::Dict(dict_bytes).encode_packets(&mut self.boot_frag_id));
            boot.extend(WireFrame::Frame(frame_bytes).encode_packets(&mut self.boot_frag_id));
        }
        boot
    }

    fn apply_frame_to_live(&mut self, raw: &[u8]) {
        if let Ok((rec, _)) = BeatRecord::decode(raw, 0) {
            let _ = self.live_player.apply_forward(&rec);
        }
    }

    pub(super) fn fanout_downstream(&mut self, decoded: &WireFrame, out_fid: &mut u32) {
        let mut timed_pkts: Option<Vec<Vec<u8>>> = None;
        let legacy_pkts: Option<Vec<Vec<u8>>>;
        let mut is_frame = false;

        match decoded {
            WireFrame::Welcome(w) => {
                self.welcome = Some(*w);
                self.live_player =
                    PinotPlayer::from_archive(PinotArchive::new(w.rows, w.cols, Codec::Stored));
                self.live_beat = 0;
                self.snapshot_gen = self.snapshot_gen.saturating_add(1);
                let pkts = decoded.encode_packets(out_fid);
                timed_pkts = Some(pkts.clone());
                legacy_pkts = Some(pkts);
            }
            WireFrame::Dict(b) => {
                if let Some((snap, _)) = GlyphSnapshot::decode(b) {
                    self.live_player.glyphs.restore_snapshot(&snap);
                }
                self.snapshot_gen = self.snapshot_gen.saturating_add(1);
                legacy_pkts = Some(decoded.encode_packets(out_fid));
            }
            WireFrame::Frame(b) => {
                is_frame = true;
                self.live_beat = self.live_beat.saturating_add(1);
                self.apply_frame_to_live(b);
                let tf = WireFrame::TimedFrame {
                    kind: TimedFrameKind::Live,
                    abs_tick: Tick::from_beat(self.live_beat).0,
                    snapshot_gen: self.snapshot_gen,
                    dict_bytes: Vec::new(),
                    frame_bytes: b.clone(),
                };
                timed_pkts = Some(tf.encode_packets(out_fid));
                legacy_pkts = Some(decoded.encode_packets(out_fid));
            }
            WireFrame::TimedFrame {
                kind,
                abs_tick,
                snapshot_gen,
                dict_bytes,
                frame_bytes,
            } => {
                if *kind != TimedFrameKind::SeekPreview {
                    is_frame = *kind == TimedFrameKind::Live;
                    self.live_beat = Tick(*abs_tick).beat();
                    self.snapshot_gen = (*snapshot_gen).max(self.snapshot_gen);
                    if !dict_bytes.is_empty() {
                        if let Some((snap, _)) = GlyphSnapshot::decode(dict_bytes) {
                            self.live_player.glyphs.restore_snapshot(&snap);
                        }
                    }
                    self.apply_frame_to_live(frame_bytes);
                }
                timed_pkts = Some(decoded.encode_packets(out_fid));
                if !dict_bytes.is_empty() {
                    let mut lp = WireFrame::Dict(dict_bytes.clone()).encode_packets(out_fid);
                    lp.extend(WireFrame::Frame(frame_bytes.clone()).encode_packets(out_fid));
                    legacy_pkts = Some(lp);
                } else {
                    legacy_pkts = Some(WireFrame::Frame(frame_bytes.clone()).encode_packets(out_fid));
                }
            }
            WireFrame::Event(_) => {
                let pkts = decoded.encode_packets(out_fid);
                timed_pkts = Some(pkts.clone());
                legacy_pkts = Some(pkts);
            }
            _ => return,
        }

        for slot in self.clients.values_mut() {
            if slot.needs_resync {
                continue;
            }
            let pkts = if slot.want_timed {
                timed_pkts.as_deref()
            } else if is_frame && slot.detached {
                None
            } else {
                legacy_pkts.as_deref()
            };
            let Some(pkts) = pkts else { continue };
            for p in pkts {
                if slot.tx.try_send(p.clone()).is_err() {
                    slot.needs_resync = true;
                    break;
                }
            }
        }
    }

    /// Forward persisted `SpoolChunk` strictly to non-browser (`!want_timed`) controller links.
    pub(super) fn fanout_spool(&mut self, frame: &WireFrame, out_fid: &mut u32) {
        let pkts = frame.encode_packets(out_fid);
        for slot in self.clients.values_mut() {
            if slot.needs_resync || slot.want_timed {
                continue;
            }
            for p in &pkts {
                if slot.tx.try_send(p.clone()).is_err() {
                    slot.needs_resync = true;
                    break;
                }
            }
        }
    }
}

/// Bounded registry of active and tombstoned remote/local `PNSTRM01` cords.
pub struct CordRegistry {
    base_dir: PathBuf,
    pub(super) entries: Mutex<HashMap<String, CordEntry>>,
}

impl CordRegistry {
    pub fn new(store_dir: &FsPath) -> Arc<Self> {
        Arc::new(Self {
            base_dir: store_dir.join("cords"),
            entries: Mutex::new(HashMap::new()),
        })
    }

    pub fn base_dir(&self) -> &FsPath {
        &self.base_dir
    }

    pub fn valid_session_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 64
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }

    pub fn register(&self, session_id: &str, token: Option<&str>) -> Result<(String, PathBuf), String> {
        if !Self::valid_session_id(session_id) {
            return Err("Invalid session_id (use 1..=64 ASCII alphanumeric, '_', or '-').".into());
        }
        let tok = match token.filter(|t| !t.trim().is_empty()) {
            Some(t) => t.trim().to_string(),
            None => {
                let mut raw = [0u8; 24];
                rand::thread_rng().fill_bytes(&mut raw);
                raw.iter().map(|b| format!("{b:02x}")).collect()
            }
        };
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if !map.contains_key(session_id) && map.len() >= MAX_CORDS {
            return Err(format!("Cord registry full (max {MAX_CORDS} sessions)."));
        }
        let spool_dir = self.base_dir.join(session_id);
        map.insert(session_id.to_string(), CordEntry::new(sha256_bytes(tok.as_bytes()), spool_dir.clone()));
        Ok((tok, spool_dir))
    }

    pub fn verify_token(&self, session_id: &str, candidate: &str) -> bool {
        let digest = sha256_bytes(candidate.trim().as_bytes());
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id).is_some_and(|e| ct_eq(&e.token_hash, &digest))
    }

    pub fn is_tombstoned(&self, session_id: &str) -> bool {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id).is_some_and(|e| e.tombstoned)
    }

    pub fn has_resize_owner(&self, session_id: &str) -> bool {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id).is_some_and(|e| e.resize_owner.is_some())
    }

    pub fn tombstone(&self, session_id: &str) -> Result<bool, String> {
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map
            .get_mut(session_id)
            .ok_or_else(|| format!("Unknown cord session '{session_id}'."))?;
        entry.tombstoned = true;
        Ok(if let Some(tx) = &entry.holder_tx {
            let _ = tx.send(WireFrame::CtrlTombstoneReap(1).encode());
            true
        } else {
            false
        })
    }

    pub fn list(&self) -> Vec<Value> {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<Value> = map
            .iter()
            .map(|(id, e)| {
                let chunks = if e.spool_dir.join("meta.bin").is_file() {
                    SpoolDir::open_or_create(&e.spool_dir, 24, 80, Codec::Zstd)
                        .map(|s| s.chunk_count())
                        .unwrap_or(0)
                } else {
                    0
                };
                json!({
                    "session_id": id,
                    "connected": e.holder_tx.is_some(),
                    "tombstoned": e.tombstoned,
                    "confirmed_offset": e.confirmed_offset,
                    "spool_chunks": chunks,
                })
            })
            .collect();
        out.sort_by(|a, b| a["session_id"].as_str().cmp(&b["session_id"].as_str()));
        out
    }

    pub(crate) fn spool_dir_for(&self, session_id: &str) -> Option<PathBuf> {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id).map(|e| e.spool_dir.clone())
    }

    /// Assemble a searchable/exportable archive from `SpoolDir` when sealed/spooled,
    /// falling back to (or preferring when newer) the live in-memory `PinotPlayer` snapshot
    /// for `<240`-beat unsealed cords before their first `SpoolChunk`.
    pub fn snapshot_archive(&self, session_id: &str) -> Option<PinotArchive> {
        let (spool_dir, live_arch, live_beat) = {
            let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let e = map.get(session_id)?;
            (e.spool_dir.clone(), e.live_snapshot_archive(), e.live_beat)
        };
        if spool_dir.join("meta.bin").is_file() {
            if let Ok(sp) = SpoolDir::open_or_create(&spool_dir, 24, 80, Codec::Zstd) {
                if let Ok(arch) = sp.assemble_archive() {
                    let has_data = !arch.blocks.is_empty() || !arch.logical.lines.is_empty();
                    if has_data && arch.total_beats > live_beat {
                        return Some(arch);
                    }
                    if has_data && live_arch.blocks.is_empty() {
                        return Some(arch);
                    }
                }
            }
        }
        (!live_arch.blocks.is_empty() || !live_arch.logical.lines.is_empty()).then_some(live_arch)
    }

    pub(crate) fn record_spool_chunk(&self, session_id: &str, offset: u64, kind: u8, data: &[u8]) -> Option<u64> {
        let sk = SpoolKind::from_u8(kind)?;
        SpoolDir::validate_chunk(sk, data).ok()?;
        let spool_dir = self.spool_dir_for(session_id)?;
        let mut sp = SpoolDir::open_or_create(&spool_dir, 24, 80, Codec::Zstd).ok()?;
        let confirmed = sp.store_contiguous(offset, sk, data).ok()?;
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = map.get_mut(session_id) {
            if confirmed > e.confirmed_offset {
                e.confirmed_offset = confirmed;
            }
            return Some(e.confirmed_offset);
        }
        Some(confirmed)
    }
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    let d = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}
