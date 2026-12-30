//! Unified `FBEH v1` JSON wire encoder/decoder matching `fluitty_scene_api::BehaviorRecord`
//! (`#[serde(tag = "kind")]`) byte-for-byte across all 4 record kinds (`TIMING.md` §T2).
use super::{SidecarRecord, WireSourceRevision};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn hex_to_bytes32(hex: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let b = hex.as_bytes();
    if b.len() == 64 {
        for (i, slot) in out.iter_mut().enumerate() {
            let hi = (b[i * 2] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (b[i * 2 + 1] as char).to_digit(16).unwrap_or(0) as u8;
            *slot = (hi << 4) | lo;
        }
    } else {
        for (slot, &ch) in out.iter_mut().zip(b.iter()) {
            *slot = ch;
        }
    }
    out
}

fn bytes32_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

fn parse_digest_field(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let bytes: Vec<u8> = arr
                .iter()
                .filter_map(|x| x.as_u64().map(|n| n as u8))
                .collect();
            bytes32_to_hex(&bytes)
        }
        _ => String::new(),
    }
}

impl WireSourceRevision {
    pub(super) fn to_json(self) -> Value {
        json!({
            "pane_id": self.pane_id,
            "buffer_epoch": self.buffer_epoch,
            "alt_screen": self.alt_screen,
            "commit_seq": self.commit_seq,
            "output_seq": self.output_seq,
        })
    }

    pub(super) fn from_json(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        Some(Self {
            pane_id: o.get("pane_id").and_then(Value::as_u64).unwrap_or(0),
            buffer_epoch: o.get("buffer_epoch").and_then(Value::as_u64).unwrap_or(0),
            alt_screen: o
                .get("alt_screen")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            commit_seq: o.get("commit_seq").and_then(Value::as_u64).unwrap_or(0),
            output_seq: o.get("output_seq").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

impl SidecarRecord {
    pub(crate) fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        let v = match self {
            Self::StreamStart {
                session_id,
                timeline_id,
                stream_epoch,
                semantics_version,
                package_digests,
                asset_digests,
                cols,
                rows,
                rng_seed,
            } => {
                let pkgs: Vec<Value> = package_digests
                    .iter()
                    .map(|(name, hex)| {
                        json!({
                            "name": name,
                            "schema_version": 1,
                            "digest": hex_to_bytes32(hex).to_vec(),
                        })
                    })
                    .collect();
                let assets: Vec<Value> = asset_digests
                    .iter()
                    .map(|(id, hex)| {
                        json!({
                            "asset_id": id,
                            "kind": "FontGlyphCoverage",
                            "version": 1,
                            "digest": hex_to_bytes32(hex).to_vec(),
                        })
                    })
                    .collect();
                json!({
                    "kind": "StreamStart",
                    "session_id": session_id,
                    "timeline_id": timeline_id,
                    "stream_epoch": stream_epoch,
                    "engine_semantics_version": semantics_version,
                    "package_digests": pkgs,
                    "asset_digests": assets,
                    "world_dims": {
                        "cols": cols,
                        "rows": rows,
                        "playable_bounds": {
                            "row_start": 0, "row_end": rows, "col_start": 0, "col_end": cols
                        },
                        "cell_px_w": 8,
                        "cell_px_h": 16,
                        "units": "terminal-cells-and-2x4-subpixels",
                    },
                    "arithmetic_policy": {
                        "float_format": "ieee754-binary32-binary64",
                        "rounding_mode": "round-ties-to-even",
                        "fma_contraction": false,
                        "int_overflow": "checked-u128-time-saturating-counters",
                        "transcendentals": "canonical-libm-or-fixed-poly",
                        "worker_merge_order": "canonical-id-sorted",
                    },
                    "time_domains": [{
                        "domain_id": 0,
                        "name": "primary",
                        "clock": {
                            "rate_num": 240, "rate_den": 1, "paused": false,
                            "total_steps": 0, "elapsed_sim_ns": 0, "remainder": "0"
                        }
                    }],
                    "rng_algorithm": "xoshiro256ss-splitmix64-v1",
                    "rng_seed": rng_seed,
                    "rng_streams": {},
                })
            }
            Self::ActiveInput {
                sequence,
                beat,
                offset_ns,
                effective_step,
                payload_json,
                source_revision,
                atomic_group,
            } => {
                let payload: Value = serde_json::from_str(payload_json)
                    .unwrap_or_else(|_| Value::String(payload_json.clone()));
                json!({
                    "kind": "ActiveInput",
                    "sequence": sequence,
                    "beat": beat,
                    "offset_ns": offset_ns,
                    "precision": "Nanoseconds",
                    "target": "Global",
                    "effective_step": effective_step,
                    "phase_remainder": "0",
                    "payload": payload,
                    "source_revision": source_revision.map(WireSourceRevision::to_json),
                    "atomic_group": atomic_group,
                })
            }
            Self::Progress {
                last_contiguous_seq,
                committed_ns,
                required_sources,
            } => json!({
                "kind": "Progress",
                "last_contiguous_seq": last_contiguous_seq,
                "committed_ns": committed_ns,
                "required_sources": required_sources
                    .iter()
                    .copied()
                    .map(WireSourceRevision::to_json)
                    .collect::<Vec<_>>(),
            }),
            Self::Checkpoint {
                cut_ns,
                cut_tick,
                cut_sequence,
                pre_boundary_input,
                source_refs,
                simulation_digest,
                payload_bytes,
            } => json!({
                "kind": "Checkpoint",
                "cut_ns": cut_ns,
                "cut_tick": cut_tick,
                "cut_sequence": cut_sequence,
                "boundary_phase": if *pre_boundary_input { "PreBoundaryInput" } else { "PostBoundaryInput" },
                "source_refs": source_refs
                    .iter()
                    .copied()
                    .map(WireSourceRevision::to_json)
                    .collect::<Vec<_>>(),
                "clock_phase": {
                    "rate_num": 240, "rate_den": 1, "paused": false,
                    "total_steps": cut_tick, "elapsed_sim_ns": cut_ns, "remainder": "0"
                },
                "rng_state": {},
                "simulation_digest": hex_to_bytes32(simulation_digest).to_vec(),
                "snapshot_payload": payload_bytes,
            }),
        };
        serde_json::to_vec(&v).map_err(|e| e.to_string())
    }

    pub(crate) fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        let v: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        let obj = v
            .as_object()
            .ok_or_else(|| "expected JSON object".to_string())?;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing record kind".to_string())?;
        let req_u64 = |k: &str| {
            obj.get(k)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("missing u64 {k}"))
        };
        match kind {
            "StreamStart" => {
                let mut package_digests = BTreeMap::new();
                if let Some(arr) = obj.get("package_digests").and_then(Value::as_array) {
                    for p in arr {
                        if let Some(name) = p.get("name").and_then(Value::as_str) {
                            package_digests
                                .insert(name.to_string(), parse_digest_field(p.get("digest")));
                        }
                    }
                }
                let mut asset_digests = BTreeMap::new();
                if let Some(arr) = obj.get("asset_digests").and_then(Value::as_array) {
                    for a in arr {
                        if let Some(id) = a.get("asset_id").and_then(Value::as_str) {
                            asset_digests
                                .insert(id.to_string(), parse_digest_field(a.get("digest")));
                        }
                    }
                }
                let dims = obj.get("world_dims").and_then(Value::as_object);
                let cols = dims
                    .and_then(|d| d.get("cols").and_then(Value::as_u64))
                    .ok_or_else(|| "missing world_dims.cols".to_string())?
                    as u16;
                let rows = dims
                    .and_then(|d| d.get("rows").and_then(Value::as_u64))
                    .ok_or_else(|| "missing world_dims.rows".to_string())?
                    as u16;
                Ok(Self::StreamStart {
                    session_id: req_u64("session_id")?,
                    timeline_id: req_u64("timeline_id")?,
                    stream_epoch: req_u64("stream_epoch")?,
                    semantics_version: req_u64("engine_semantics_version")? as u32,
                    package_digests,
                    asset_digests,
                    cols,
                    rows,
                    rng_seed: req_u64("rng_seed")?,
                })
            }
            "ActiveInput" => Ok(Self::ActiveInput {
                sequence: req_u64("sequence")?,
                beat: req_u64("beat")?,
                offset_ns: req_u64("offset_ns")?,
                effective_step: req_u64("effective_step")?,
                payload_json: obj
                    .get("payload")
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
                source_revision: obj
                    .get("source_revision")
                    .and_then(WireSourceRevision::from_json),
                atomic_group: obj.get("atomic_group").and_then(Value::as_u64),
            }),
            "Progress" => Ok(Self::Progress {
                last_contiguous_seq: req_u64("last_contiguous_seq")?,
                committed_ns: req_u64("committed_ns")?,
                required_sources: obj
                    .get("required_sources")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(WireSourceRevision::from_json).collect())
                    .unwrap_or_default(),
            }),
            "Checkpoint" => Ok(Self::Checkpoint {
                cut_ns: req_u64("cut_ns")?,
                cut_tick: req_u64("cut_tick")?,
                cut_sequence: req_u64("cut_sequence")?,
                pre_boundary_input: obj
                    .get("boundary_phase")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "PreBoundaryInput"),
                source_refs: obj
                    .get("source_refs")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(WireSourceRevision::from_json).collect())
                    .unwrap_or_default(),
                simulation_digest: parse_digest_field(obj.get("simulation_digest")),
                payload_bytes: obj
                    .get("snapshot_payload")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_u64().map(|n| n as u8))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            other => Err(format!("unknown record kind {other}")),
        }
    }
}
