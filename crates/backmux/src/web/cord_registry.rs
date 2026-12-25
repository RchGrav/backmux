//! Bounded registry of active and tombstoned remote/local `PNSTRM01` cords.
//!
//! Tracks each cord's live `PinotPlayer` snapshot and timed `open_blocks` so
//! late-joining viewers receive true full keyframes (`LiveResync` or `[Dict, Frame]`),
//! unsealed `<240`-beat cords support seek/search/export, and surviving operators
//! receive `DnEvent::ResizeOwner(true)` on ownership transfer.

use super::cord_history::{materialized_logical, merge_archives, OpenBlock};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use th::pinot::archive::PinotArchive;
use th::pinot::block::BeatRecord;
use th::pinot::glyphs::GlyphSnapshot;
use th::pinot::holder::HolderCore;
use th::pinot::player::PinotPlayer;
use th::pinot::spool::{SpoolDir, SpoolKind};
use th::pinot::wire::{DnEvent, TimedFrameKind, Welcome, WireFrame};
use th::pinot::{Codec, Tick, BLOCK_BEATS};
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
    open_blocks: BTreeMap<u32, OpenBlock>,
    resync_anchor: Option<(u64, BeatRecord)>,
    spool_has_blocks: bool,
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
            open_blocks: BTreeMap::new(),
            resync_anchor: None,
            spool_has_blocks: false,
        }
    }

    pub(super) fn snapshot_gen(&self) -> u64 {
        self.snapshot_gen
    }

    pub(super) fn current_keyframe_pair(&self) -> (Vec<u8>, Vec<u8>) {
        let mut dict = Vec::new();
        self.live_player.glyphs.snapshot().encode(&mut dict);
        let logical_ref = materialized_logical(&self.live_player);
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

    fn record_open(&mut self, beat: u64, pre_w: u16, pre_h: u16, pre_head: u64, rec: &BeatRecord) {
        let bidx = (beat / u64::from(BLOCK_BEATS)) as u32;
        let bib = (beat % u64::from(BLOCK_BEATS)) as u16;
        let Ok(mut archived) = self.live_player.retain_current(rec) else { return };
        archived.beat_in_block = bib;
        self.open_blocks
            .entry(bidx)
            .or_insert_with(|| OpenBlock::new(pre_w, pre_h, pre_head))
            .records
            .insert(bib, archived);
    }

    pub(super) fn fanout_downstream(&mut self, decoded: &WireFrame, out_fid: &mut u32) {
        let mut timed_pkts: Option<Vec<Vec<u8>>> = None;
        let legacy_pkts: Option<Vec<Vec<u8>>>;
        let mut is_frame = false;

        match decoded {
            WireFrame::Welcome(w) => {
                if self.welcome.is_none() {
                    self.open_blocks.clear();
                    self.resync_anchor = None;
                    self.live_beat = 0;
                }
                self.welcome = Some(*w);
                self.live_player.spatial.resize_spatial(w.cols, w.h_spatial, w.rows, 0);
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
                let (pre_w, pre_h, pre_head) = (
                    self.live_player.spatial.term_cols.max(1),
                    self.live_player.spatial.h_spatial,
                    self.live_player.logical_head,
                );
                if let Ok((rec, _)) = BeatRecord::decode(b, 0) {
                    let _ = self.live_player.apply_forward(&rec);
                    self.record_open(self.live_beat, pre_w, pre_h, pre_head, &rec);
                }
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
            WireFrame::TimedFrame { kind, abs_tick, snapshot_gen, dict_bytes, frame_bytes } => {
                let beat = Tick(*abs_tick).beat();
                let bib = (beat % u64::from(BLOCK_BEATS)) as u16;
                if *kind != TimedFrameKind::SeekPreview {
                    is_frame = *kind == TimedFrameKind::Live;
                    let (pre_w, pre_h, pre_head) = (
                        self.live_player.spatial.term_cols.max(1),
                        self.live_player.spatial.h_spatial,
                        self.live_player.logical_head,
                    );
                    self.live_beat = self.live_beat.max(beat);
                    self.snapshot_gen = (*snapshot_gen).max(self.snapshot_gen);
                    if !dict_bytes.is_empty() {
                        if let Some((snap, _)) = GlyphSnapshot::decode(dict_bytes) {
                            self.live_player.glyphs.restore_snapshot(&snap);
                        }
                    }
                    if let Ok((rec, _)) = BeatRecord::decode(frame_bytes, bib) {
                        if *kind == TimedFrameKind::LiveResync {
                            let _ = self.live_player.apply_forward(&rec);
                            self.resync_anchor = Some((beat, rec));
                        } else {
                            if !rec.is_keyframe() && self.open_blocks.is_empty() && !self.spool_has_blocks {
                                if let Some((ab, arec)) = self.resync_anchor.take() {
                                    self.record_open(ab, pre_w, pre_h, 0, &arec);
                                }
                            }
                            let _ = self.live_player.apply_forward(&rec);
                            self.record_open(beat, pre_w, pre_h, pre_head, &rec);
                        }
                    }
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
            WireFrame::History(hbytes) => {
                if let Ok((_slot, start_line, osc8, lines)) = th::pinot::wire::decode_history_slice(hbytes) {
                    if osc8.len() > self.live_player.archive.logical.osc8.len() {
                        self.live_player.archive.logical.osc8 = osc8;
                    }
                    for (i, line) in lines.into_iter().enumerate() {
                        let id = start_line as usize + i;
                        self.live_player.line_overlay.entry(id).or_insert(line);
                    }
                }
                let pkts = decoded.encode_packets(out_fid);
                timed_pkts = Some(pkts.clone());
                legacy_pkts = Some(pkts);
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

    pub(super) fn promote_next_resize_owner(&mut self) {
        let next = self.clients.iter().filter(|(_, s)| s.is_operator).map(|(id, _)| *id).min();
        self.resize_owner = next;
        if let Some(nid) = next {
            if let Some(slot) = self.clients.get_mut(&nid) {
                let _ = slot.tx.try_send(WireFrame::Event(DnEvent::ResizeOwner(true)).encode());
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
        Arc::new(Self { base_dir: store_dir.join("cords"), entries: Mutex::new(HashMap::new()) })
    }

    pub fn base_dir(&self) -> &FsPath { &self.base_dir }

    pub fn valid_session_id(id: &str) -> bool {
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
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
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).get(session_id).is_some_and(|e| ct_eq(&e.token_hash, &digest))
    }

    pub fn is_tombstoned(&self, session_id: &str) -> bool {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).get(session_id).is_some_and(|e| e.tombstoned)
    }

    pub fn has_resize_owner(&self, session_id: &str) -> bool {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).get(session_id).is_some_and(|e| e.resize_owner.is_some())
    }

    pub fn tombstone(&self, session_id: &str) -> Result<bool, String> {
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.get_mut(session_id).ok_or_else(|| format!("Unknown cord session '{session_id}'."))?;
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
                    SpoolDir::open_or_create(&e.spool_dir, 24, 80, Codec::Zstd).map(|s| s.chunk_count()).unwrap_or(0)
                } else { 0 };
                json!({ "session_id": id, "connected": e.holder_tx.is_some(), "tombstoned": e.tombstoned, "confirmed_offset": e.confirmed_offset, "spool_chunks": chunks })
            })
            .collect();
        out.sort_by(|a, b| a["session_id"].as_str().cmp(&b["session_id"].as_str()));
        out
    }

    pub(crate) fn spool_dir_for(&self, session_id: &str) -> Option<PathBuf> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).get(session_id).map(|e| e.spool_dir.clone())
    }

    /// Combine sealed `SpoolDir` blocks with timed `open_blocks` and live logical lines (`#43`).
    pub fn snapshot_archive(&self, session_id: &str) -> Option<PinotArchive> {
        let spool_dir = self.spool_dir_for(session_id)?;
        let sp_arch = if spool_dir.join("meta.bin").is_file() {
            SpoolDir::open_or_create(&spool_dir, 24, 80, Codec::Zstd)
                .ok()
                .and_then(|sp| sp.assemble_archive().ok())
        } else {
            None
        };
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let e = map.get(session_id)?;
        let fallback_kf = {
            let (_, fb) = e.current_keyframe_pair();
            BeatRecord::decode(&fb, 0).ok().map(|(r, _)| (e.live_beat, r))
        };
        merge_archives(
            sp_arch,
            e.live_player.spatial.term_rows,
            e.live_player.spatial.term_cols,
            &e.open_blocks,
            e.resync_anchor.as_ref(),
            &e.live_player,
            fallback_kf,
        )
    }

    /// Build a `DN_HISTORY` slice (`(has_lines, encoded_history_bytes)`) from the merged spool + live arena.
    pub(crate) fn history_slice(&self, session_id: &str, before_line: u64, count: u16) -> Option<(bool, Vec<u8>)> {
        let arch = self.snapshot_archive(session_id)?;
        let total = arch.logical.lines.len();
        let end = if before_line == 0 { total } else { (before_line as usize).min(total) };
        let take = usize::from(count.clamp(1, 4096)).min(end);
        let start = end.saturating_sub(take);
        let slice = &arch.logical.lines[start..end];
        let has_non_empty = slice.iter().any(|l| !l.text.is_empty() || l.hard_newline);
        let bytes = th::pinot::wire::encode_history_slice(
            arch.active_thalt,
            start as u64,
            &arch.logical.osc8,
            slice,
        );
        Some((has_non_empty, bytes))
    }

    /// Build the full recorded catch-up packet stream (`Welcome` + historical `TimedFrame`s + `LiveResync`)
    /// so attaching clients transfer existing history and fast-forward at `1024×` + `1/16s` `IdleSkip`.
    pub(crate) fn catchup_packets(&self, session_id: &str) -> Option<Vec<Vec<u8>>> {
        let arch = self.snapshot_archive(session_id);
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let e = map.get_mut(session_id)?;
        let Some(arch) = arch else {
            return Some(e.bootstrap_packets(true));
        };
        let welcome = e.welcome.unwrap_or(Welcome {
            rows: e.live_player.spatial.term_rows.max(1),
            cols: e.live_player.spatial.term_cols.max(1),
            term_modes: u16::from(e.live_player.mouse_mode),
            h_spatial: e.live_player.spatial.h_spatial,
            logical_lines: e.live_player.logical_head,
            epoch: e.live_player.glyphs.epoch,
            active_thalt: e.live_player.active_thalt,
        });
        let (dict_bytes, frame_bytes) = e.current_keyframe_pair();
        let resync = WireFrame::TimedFrame {
            kind: TimedFrameKind::LiveResync,
            abs_tick: Tick::from_beat(e.live_beat).0,
            snapshot_gen: e.snapshot_gen,
            dict_bytes,
            frame_bytes,
        };
        let frames = th::pinot::catchup::build_catchup_wire_frames(&arch, welcome, e.snapshot_gen, resync);
        let mut pkts = Vec::with_capacity(frames.len());
        for wf in frames {
            pkts.extend(wf.encode_packets(&mut e.boot_frag_id));
        }
        Some(pkts)
    }

    pub(crate) fn record_spool_chunk(&self, session_id: &str, offset: u64, kind: u8, data: &[u8]) -> Option<u64> {
        let sk = SpoolKind::from_u8(kind)?;
        SpoolDir::validate_chunk(sk, data).ok()?;
        let has_blk = sk == SpoolKind::BlockPnk2
            || (sk == SpoolKind::SealGroup && data.first().is_some_and(|f| (f & 1) != 0));
        let spool_dir = self.spool_dir_for(session_id)?;
        let mut sp = SpoolDir::open_or_create(&spool_dir, 24, 80, Codec::Zstd).ok()?;
        let confirmed = sp.store_contiguous(offset, sk, data).ok()?;
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = map.get_mut(session_id) {
            if has_blk { e.spool_has_blocks = true; }
            if confirmed > e.confirmed_offset { e.confirmed_offset = confirmed; }
            return Some(e.confirmed_offset);
        }
        Some(confirmed)
    }

    #[cfg(test)]
    pub(crate) fn ingest_for_test(&self, session_id: &str, frame: &WireFrame) {
        let mut fid = 1u32;
        if let Some(e) = self.entries.lock().unwrap_or_else(|p| p.into_inner()).get_mut(session_id) {
            e.fanout_downstream(frame, &mut fid);
        }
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
    for i in 0..32 { diff |= a[i] ^ b[i]; }
    diff == 0
}
