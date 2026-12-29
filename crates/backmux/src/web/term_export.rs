//! Terminal search and export HTTP handlers for the Backmux web server:
//!   - `GET /api/terminal/{target}/search` (real `SearchHit.{source, beat_or_row, line}`)
//!   - `GET /api/terminal/{target}/export` (unified `export.rs` incl. real MP4 download)
use super::api::WebState;
use super::auth::Role;
use crate::export::{export_bytes, export_capabilities, resolve_target, ExportKind, ResolvedTarget};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use th::pinot::archive::PinotArchive;
use th::pinot::block::{BeatRecord, PinotBlock};
use th::pinot::search_pinot::{cat_archive, search_archive};
use th::pinot::wire::{caps, decode_history_slice, encode_handshake, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::Codec;

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

pub async fn search_terminal_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Query(q): Query<SearchQuery>,
) -> Response {
    if state.auth.session_role(&headers).is_none() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Sign in required."}))).into_response();
    }
    let store = state.store_dir.clone();
    let cords = Arc::clone(&state.cords);
    let query = q.q;
    let res = tokio::task::spawn_blocking(move || {
        if cords.spool_dir_for(&target).is_some() {
            let arch = cords
                .snapshot_archive(&target)
                .ok_or_else(|| format!("No recorded data yet for cord '{target}'."))?;
            return search_archive_hits(&arch, &query);
        }
        let resolved = resolve_target(&store, &target)?;
        match resolved {
            ResolvedTarget::PinotSpool { .. } | ResolvedTarget::PinotFile { .. } => {
                let arch = crate::export::load_pinot_archive(&resolved)?;
                search_archive_hits(&arch, &query)
            }
            ResolvedTarget::Process { pinot_sock, log_path, .. } => {
                snapshot_local_pinot_or_log(&pinot_sock, &log_path, &query)
            }
        }
    })
    .await;
    match res {
        Ok(Ok(hits)) => (StatusCode::OK, Json(json!({ "ok": true, "hits": hits }))).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "hits": [], "error": e }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

fn search_archive_hits(arch: &PinotArchive, query: &str) -> Result<Vec<Value>, String> {
    let found = search_archive(arch, query).map_err(|e| format!("Search failed: {e:?}"))?;
    Ok(found
        .into_iter()
        .take(50)
        .map(|h| json!({ "source": h.source, "beat_or_row": h.beat_or_row, "line": h.line }))
        .collect())
}

fn snapshot_local_pinot_or_log(
    pinot_sock: &std::path::Path,
    log_path: &std::path::Path,
    query: &str,
) -> Result<Vec<Value>, String> {
    if pinot_sock.exists() {
        if let Ok(hits) = search_live_pinot_sock(pinot_sock, query) {
            return Ok(hits);
        }
    }
    let raw = std::fs::read(log_path).map_err(|e| format!("Log not available for search: {e}"))?;
    let text = th::pinot::clean_log::clean_vt_bytes(&raw, 50, 200, false);
    let mut dedup = th::search::SlidingDedup::<usize>::new(3);
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_end();
        if !trimmed.is_empty() {
            dedup.push(idx, trimmed.to_owned(), None);
        }
    }
    let needle = query.to_lowercase();
    let hits: Vec<Value> = dedup
        .into_items()
        .into_iter()
        .filter(|(_, line)| line.to_lowercase().contains(&needle))
        .take(50)
        .map(|(idx, line)| json!({ "source": "logical", "beat_or_row": idx as u64, "line": line }))
        .collect();
    Ok(hits)
}

fn search_live_pinot_sock(pinot_sock: &std::path::Path, query: &str) -> Result<Vec<Value>, String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;
    use std::time::Duration;

    let mut sock = StdUnixStream::connect(pinot_sock).map_err(|e| e.to_string())?;
    let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
    sock.write_all(&encode_handshake(caps::WANT_TIMED_FRAMES)).map_err(|e| e.to_string())?;

    let mut rx = Vec::new();
    let mut reasm = WireReassembler::new();
    let mut buf = [0u8; 16 * 1024];
    let mut arch = PinotArchive::new(24, 80, Codec::Stored);
    let mut got_frame = false;
    let mut requested_hist = false;
    let mut got_hist = false;

    for _ in 0..64 {
        if got_frame && got_hist {
            break;
        }
        let n = sock.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        rx.extend_from_slice(&buf[..n]);
        while let Ok(Some(f)) = reasm.decode_next(&mut rx) {
            match f {
                WireFrame::Welcome(w) => {
                    arch.initial_rows = w.rows.max(1);
                    arch.initial_cols = w.cols.max(1);
                    arch.active_thalt = w.active_thalt;
                }
                WireFrame::TimedFrame { kind: TimedFrameKind::LiveResync, frame_bytes, .. } => {
                    if let Ok((mut rec, _)) = BeatRecord::decode(&frame_bytes, 0) {
                        rec.beat_in_block = 0;
                        let mut blk = PinotBlock::new(0, arch.initial_cols, arch.initial_rows, 0);
                        blk.push(rec);
                        arch.blocks.push(blk);
                        arch.total_beats = 1;
                    }
                    got_frame = true;
                    if !requested_hist {
                        let req = WireFrame::CtrlHistory { thalt_slot: arch.active_thalt, before_line: 0, count: 4096 };
                        let _ = sock.write_all(&req.encode());
                        requested_hist = true;
                    }
                }
                WireFrame::History(hbytes) => {
                    if let Ok((_slot, _start, osc8, lines)) = decode_history_slice(&hbytes) {
                        arch.logical.osc8 = osc8;
                        arch.logical.lines = lines;
                    }
                    got_hist = true;
                }
                _ => {}
            }
        }
    }
    search_archive_hits(&arch, query)
}

#[derive(Deserialize)]
pub struct ExportQuery {
    #[serde(default)]
    format: Option<String>,
}

pub async fn export_terminal_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Query(q): Query<ExportQuery>,
) -> Response {
    let Some(role) = state.auth.session_role(&headers) else {
        return (StatusCode::UNAUTHORIZED, "Sign in required.").into_response();
    };
    let is_operator = role == Role::Operator;
    if q.format.as_deref() == Some("capabilities") {
        if let Some(spool_dir) = state.cords.spool_dir_for(&target) {
            if !spool_dir.join("meta.bin").is_file() {
                let has_live = state.cords.snapshot_archive(&target).is_some();
                let player_ok = cfg!(feature = "player");
                return (
                    StatusCode::OK,
                    Json(json!({
                        "target": target,
                        "pinot": is_operator && has_live,
                        "archive": is_operator && has_live,
                        "log": false,
                        "text": has_live,
                        "html": is_operator && player_ok && has_live,
                        "video": false,
                    })),
                )
                    .into_response();
            }
        }
        let store = state.store_dir.clone();
        let res = tokio::task::spawn_blocking(move || {
            if crate::export::split_remote_target(&target).is_some() {
                return crate::export::export_remote_capabilities(&store, &target, is_operator);
            }
            let t = resolve_target(&store, &target)?;
            Ok::<_, String>(export_capabilities(&t, is_operator))
        }).await;
        return match res {
            Ok(Ok(caps_json)) => (StatusCode::OK, Json(caps_json)).into_response(),
            Ok(Err(e)) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
        };
    }
    let kind = match q.format.as_deref() {
        None => ExportKind::Archive,
        Some(raw) => match ExportKind::parse(raw) {
            Some(k) => k,
            None => return (StatusCode::BAD_REQUEST, format!("Unknown export format '{raw}'.")).into_response(),
        },
    };
    if matches!(kind, ExportKind::Pinot | ExportKind::Html | ExportKind::Archive | ExportKind::Video | ExportKind::Raw) && !is_operator {
        return (StatusCode::FORBIDDEN, "Operator role required for archive/raw/HTML/video export.").into_response();
    }
    if matches!(kind, ExportKind::Html | ExportKind::Video) && !cfg!(feature = "player") {
        return (StatusCode::BAD_REQUEST, "Player export is not enabled in this build (FEAT_PLAYER=0).").into_response();
    }
    if let Some(spool_dir) = state.cords.spool_dir_for(&target) {
        if !spool_dir.join("meta.bin").is_file() {
            if let Some(arch) = state.cords.snapshot_archive(&target) {
                let res = export_live_cord_bytes(&target, &arch, kind);
                return match res {
                    Ok((id, ext, bytes)) => {
                        let disp = format!("attachment; filename=\"{id}.{ext}\"");
                        (
                            StatusCode::OK,
                            [
                                (header::CONTENT_TYPE, kind.content_type().to_owned()),
                                (header::CONTENT_DISPOSITION, disp),
                                (header::CACHE_CONTROL, "no-store".to_owned()),
                            ],
                            bytes,
                        )
                            .into_response()
                    }
                    Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
                };
            }
        }
    }
    let store = state.store_dir.clone();
    let res = tokio::task::spawn_blocking(move || export_bytes(&store, &target, kind)).await;
    match res {
        Ok(Ok((id, ext, bytes))) => {
            let disp = format!("attachment; filename=\"{id}.{ext}\"");
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, kind.content_type().to_owned()),
                    (header::CONTENT_DISPOSITION, disp),
                    (header::CACHE_CONTROL, "no-store".to_owned()),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

fn export_live_cord_bytes(
    id: &str,
    arch: &PinotArchive,
    kind: ExportKind,
) -> Result<(String, &'static str, Vec<u8>), String> {
    match kind {
        ExportKind::Pinot | ExportKind::Archive => {
            let mut zarch = arch.clone();
            if zarch.codec == Codec::Stored { zarch.codec = Codec::Zstd; }
            Ok((id.to_owned(), "pinot", zarch.encode().map_err(|e| format!("Encode failed: {e:?}"))?))
        }
        ExportKind::Text => Ok((
            id.to_owned(),
            "txt",
            cat_archive(arch).map_err(|e| format!("{e:?}"))?.into_bytes(),
        )),
        ExportKind::Html => {
            let html = th::pinot::export::export_html(arch, id)
                .map_err(|e| format!("HTML export failed: {e:?}"))?;
            Ok((id.to_owned(), "html", html.into_bytes()))
        }
        ExportKind::Log => Ok((
            id.to_owned(),
            "log",
            cat_archive(arch).map_err(|e| format!("{e:?}"))?.into_bytes(),
        )),
        ExportKind::Raw => Err("Live cord has no raw VT byte capture; use --format pinot or log.".into()),
        ExportKind::Video => Err("Video export requires sealed spool data.".into()),
    }
}
