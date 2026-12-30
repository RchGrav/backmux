//! Optional behavior transport beside the terminal stream. Only operators can
//! read recording bytes, just as for Pinot archive export.
use super::api::WebState;
use super::auth::Role;
use crate::events::DirWatcher;
use crate::export::{resolve_target, ResolvedTarget};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path as FsPath, PathBuf};
use std::sync::OnceLock;
use tokio::sync::Semaphore;

use crate::behavior_index as index;
use std::ops::Range;

fn status(error: index::Error) -> StatusCode {
    match error {
        index::Error::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
        index::Error::Lagging | index::Error::Conflict => StatusCode::CONFLICT,
        index::Error::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
    }
}

/// Count bytes at the underlying file, including index read-ahead. Both the
/// index and renderer must use this reader for the HTTP response measurement.
pub struct TrackReader<'a> {
    file: &'a mut File,
    bytes: u64,
}

impl<'a> TrackReader<'a> {
    pub fn new(file: &'a mut File) -> Self {
        Self { file, bytes: 0 }
    }

    pub fn metadata(&self) -> std::io::Result<std::fs::Metadata> {
        self.file.metadata()
    }
}

impl Read for TrackReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buffer)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

impl Seek for TrackReader<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

#[derive(Clone, Copy)]
pub enum Projection {
    Frame(u64),
    Directory(Option<u64>),
}

type Renderer =
    fn(&mut TrackReader<'_>, Range<u64>, Range<u64>, Projection, u64) -> Option<Vec<u8>>;
static RENDERER: OnceLock<Renderer> = OnceLock::new();

pub fn install_behavior_renderer(renderer: Renderer) -> Result<(), Renderer> {
    RENDERER.set(renderer)
}

// Bound concurrent replay work and input memory on the blocking pool. Never
// queue an unbounded backlog of stale seeks behind the visible frame.
// Up to 32 browser panes may wait for an append without holding a reader.
static REQUESTS: Semaphore = Semaphore::const_new(32);
static READERS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Directory {
    Start,
    Cut,
    Live,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BehaviorQuery {
    pub(super) directory: Option<Directory>,
    pub(super) cut_ns: Option<u64>,
    pub(super) target_ns: Option<u64>,
    pub(super) after_bytes: Option<u64>,
    pub(super) session: Option<u64>,
    pub(super) epoch: Option<u64>,
    pub(super) through_bytes: Option<u64>,
    #[serde(default)]
    pub(super) wait: u8,
}

pub(super) async fn behavior_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Query(query): Query<BehaviorQuery>,
) -> Result<Response, StatusCode> {
    let role = state
        .auth
        .session_role(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if role != Role::Operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let renderer = *RENDERER.get().ok_or(StatusCode::FORBIDDEN)?;
    let selected = query.target_ns.is_some() || query.cut_ns.is_some();
    if (query.directory.is_some() && query.target_ns.is_some())
        || (query.directory == Some(Directory::Cut)) != query.cut_ns.is_some()
        || (query.directory == Some(Directory::Start) && query.after_bytes.is_some())
        || (selected && query.after_bytes.is_some())
        || (query.through_bytes.is_some() && !selected)
        || query.session.is_some() != query.epoch.is_some()
        || (query.session.is_some() && !selected)
        || query.wait > 1
        || (query.wait == 1 && query.after_bytes.is_none())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _request = REQUESTS
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let auth = state.auth.clone();
    let (path, mut watch) = tokio::task::spawn_blocking(move || {
        let path = track_path(&state, &target).ok_or(StatusCode::NOT_FOUND)?;
        let watch = if query.wait == 1 {
            Some(subscribe(&path)?)
        } else {
            None
        };
        Ok::<_, StatusCode>((path, watch))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    loop {
        let permit = READERS
            .acquire()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let (track, request_headers) = (path.clone(), headers.clone());
        let response = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            read_track(track, query, &request_headers, renderer)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
        let Some(watch) = watch
            .as_mut()
            .filter(|_| response.status() == StatusCode::NO_CONTENT)
        else {
            return Ok(response);
        };
        let mut guard = watch
            .readable_mut()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        guard.get_inner_mut().0.drain();
        guard.clear_ready();
        if auth.session_role(&headers) != Some(Role::Operator) {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
}

// Register before inspecting the file length. The directory covers atomic
// replacements, and the file itself covers in-place appends on macOS.
fn subscribe(
    path: &FsPath,
) -> Result<tokio::io::unix::AsyncFd<super::events::WatcherFd>, StatusCode> {
    let parent = path.parent().ok_or(StatusCode::NOT_FOUND)?;
    let mut watcher = DirWatcher::database(parent).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    watcher.sync_files(&[path]);
    super::events::register_watcher(watcher).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

fn run_start(path: &FsPath) -> Option<u64> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("runs"))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let reader = th::reader::Reader::open(th::io::FileStorage::new(file)).ok()?;
    let last = reader.committed_run_count().ok()?;
    Some(reader.run(last).ok()?.start_ns)
}

fn track_path(state: &WebState, target: &str) -> Option<PathBuf> {
    let path = if let Some(dir) = state.cords.spool_dir_for(target) {
        dir.with_extension("fbeh")
    } else {
        match resolve_target(&state.store_dir, target).ok()? {
            ResolvedTarget::PinotFile { path, .. } => path.with_extension("fbeh"),
            ResolvedTarget::PinotSpool { dir, .. } => dir.with_extension("fbeh"),
            ResolvedTarget::Process { data_dir, id, .. } => data_dir.join(format!("{id}.fbeh")),
        }
    };
    // Name resolution can follow an ID from a process record. Refuse a path
    // outside this store even if that record or a parent directory is stale.
    let parent = path.parent()?.canonicalize().ok()?;
    let name = path.file_name()?;
    parent
        .starts_with(state.store_dir.canonicalize().ok()?)
        .then(|| parent.join(name))
}

fn read_track(
    path: PathBuf,
    query: BehaviorQuery,
    headers: &HeaderMap,
    renderer: Renderer,
) -> Result<Response, StatusCode> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let meta = file.metadata().map_err(|_| StatusCode::NOT_FOUND)?;
    if !meta.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    // An append-only stream keeps its identity while its byte count grows.
    // A replacement or truncation requires a new initial snapshot.
    let tag = format!("\"{:x}-{:x}\"", meta.dev(), meta.ino());
    let start = query.after_bytes.unwrap_or(0);
    // Replay the exact bytes indexed by the browser. Later appends can contain
    // more input at the same nanosecond, changing the selected suffix.
    let end = query.through_bytes.unwrap_or(meta.len());
    if headers
        .get(header::IF_MATCH)
        .is_some_and(|h| h != tag.as_str())
        || start > end
        || end > meta.len()
    {
        return Err(StatusCode::CONFLICT);
    }
    if query.after_bytes == Some(meta.len()) {
        return Ok((
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response());
    }
    let mut file = TrackReader::new(&mut file);
    let (mime, body) = match (query.directory, query.target_ns) {
        (Some(Directory::Start), _) => {
            let header = index::start_packet(&mut file, end).map_err(status)?;
            (
                "application/octet-stream",
                index::read_ranges(&mut file, 0..0, header).map_err(status)?,
            )
        }
        (None, None) => (
            "application/octet-stream",
            index::page(&mut file, start, end).map_err(status)?,
        ),
        _ => 'project: {
            let stream = query.session.zip(query.epoch);
            if end < 8 {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            let target = query.target_ns.or(query.cut_ns).unwrap_or(u64::MAX);
            let (header, span, checkpoint) =
                match index::ranges(&mut file, &meta, end, target, stream) {
                    Err(index::Error::Lagging) => {
                        break 'project ("application/json", br#"{"lagging":true}"#.to_vec())
                    }
                    result => result.map_err(status)?,
                };
            if header.end - header.start + (span.end - span.start) > 64 << 20 {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let projection = query
                .target_ns
                .map_or(Projection::Directory(query.cut_ns), Projection::Frame);
            (
                "application/json",
                renderer(&mut file, header, span, projection, checkpoint)
                    .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?,
            )
        }
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
            (header::ETAG, &tag),
        ],
        body,
    )
        .into_response();
    response
        .headers_mut()
        .insert("x-backmux-behavior-read-bytes", file.bytes.into());
    if query.target_ns.is_none() {
        response
            .headers_mut()
            .insert("x-backmux-behavior-length", end.into());
    }
    if query.target_ns.is_none() && query.cut_ns.is_none() && query.after_bytes.is_none() {
        if let Some(ns) = run_start(&path) {
            response
                .headers_mut()
                .insert("x-backmux-pinot-start-ns", ns.into());
        }
    }
    Ok(response)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn live_behavior_watch_wakes_on_in_place_append() {
    use std::io::Write;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.fbeh");
    std::fs::write(&path, b"FBEH").unwrap();
    let mut watch = subscribe(&path).unwrap();
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"-suffix")
        .unwrap();
    let mut guard = tokio::time::timeout(Duration::from_secs(3), watch.readable_mut())
        .await
        .expect("an appending writer must wake the live subscriber")
        .unwrap();
    assert!(guard.get_inner_mut().0.drain());
}
