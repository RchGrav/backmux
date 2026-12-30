//! One replay world and one checkpoint interval per active reader. Native
//! playback and the HTTP projection share the same bounded file access.
use super::behavior_sidecar::{
    decode_sidecar_chunks, sidecar_path_for_pinot, SidecarRecord, SIDECAR_SEMANTICS_VERSION,
};
use super::replay::BehaviorPlayer;
use backmux::behavior_index as index;
use std::fs::{File, Metadata};
use std::io::{Read, Seek};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

struct Window {
    meta: Metadata,
    header: Range<u64>,
    span: Range<u64>,
    player: BehaviorPlayer,
    #[cfg(feature = "web")]
    frame: Option<(u64, Vec<u8>)>,
    #[cfg(feature = "web")]
    prepared: Option<(u64, (u64, usize))>,
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino(), a.created().ok()) == (b.dev(), b.ino(), b.created().ok())
}

impl Window {
    fn load(
        prior: Option<Self>,
        file: &mut (impl Read + Seek),
        meta: Metadata,
        header: Range<u64>,
        span: Range<u64>,
        checkpoint: Option<u64>,
    ) -> Option<Self> {
        if header.end - header.start + (span.end - span.start) > 64 << 20 {
            return None;
        }
        if let Some(mut w) = prior.filter(|w| {
            w.header == header
                && w.span.start == span.start
                && w.span.end <= span.end
                && same_file(&w.meta, &meta)
                && (meta.len() > w.meta.len()
                    || (meta.len() == w.meta.len()
                        && meta.modified().ok() == w.meta.modified().ok()))
        }) {
            if w.span.end < span.end {
                let delta = index::read_ranges(file, 0..0, w.span.end..span.end).ok()?;
                w.player.append(&delta)?;
                w.span.end = span.end;
                #[cfg(feature = "web")]
                {
                    w.frame = None;
                    w.prepared = None;
                }
            }
            w.meta = meta;
            return Some(w);
        }
        let bytes = index::read_ranges(file, header.clone(), span.clone()).ok()?;
        let records = decode_sidecar_chunks(&bytes).ok()?;
        let player = BehaviorPlayer::open_range(records, checkpoint)?;
        Some(Self {
            meta,
            header,
            span,
            player,
            #[cfg(feature = "web")]
            frame: None,
            #[cfg(feature = "web")]
            prepared: None,
        })
    }
}

pub(super) struct Archive {
    path: PathBuf,
    file: File,
    stream: (u64, u64),
    pub origin_ns: u64,
    window: Option<Window>,
}

impl Archive {
    pub fn open(pinot: &Path) -> Option<Self> {
        let path = sidecar_path_for_pinot(pinot);
        let mut file = File::open(&path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let header = index::header(&mut file, meta.len()).ok()?;
        let bytes = index::read_ranges(&mut file, 0..0, header).ok()?;
        let records = decode_sidecar_chunks(&bytes).ok()?;
        let first = records.first()?;
        let SidecarRecord::StreamStart {
            session_id,
            stream_epoch,
            timeline_id,
            semantics_version,
            package_digests,
            ..
        } = &first.record
        else {
            return None;
        };
        if *semantics_version != SIDECAR_SEMANTICS_VERSION
            || !package_digests.is_empty()
            || *session_id != first.key.session_id
            || *stream_epoch != first.key.stream_epoch
        {
            return None;
        }
        Some(Self {
            path,
            file,
            stream: (*session_id, *stream_epoch),
            origin_ns: *timeline_id,
            window: None,
        })
    }

    pub fn seek(&mut self, target: u64) -> Option<(u64, usize)> {
        let prior = self.window.take();
        let meta = self.file.metadata().ok()?;
        // An open native player is anchored to the original run's origin.
        if !same_file(&meta, &self.path.metadata().ok()?) {
            return None;
        }
        let (header, span, sequence) =
            index::ranges(&mut self.file, &meta, meta.len(), target, Some(self.stream)).ok()?;
        let mut window = Window::load(prior, &mut self.file, meta, header, span, Some(sequence))?;
        if window.player.origin_ns != self.origin_ns {
            return None;
        }
        let cut = window.player.seek(target)?;
        self.window = Some(window);
        Some(cut)
    }

    pub fn player(&self) -> Option<&BehaviorPlayer> {
        Some(&self.window.as_ref()?.player)
    }
}

#[cfg(feature = "web")]
pub(crate) fn render_archive(
    file: &mut backmux::web::TrackReader<'_>,
    header: Range<u64>,
    span: Range<u64>,
    request: backmux::web::Projection,
    checkpoint: u64,
) -> Option<Vec<u8>> {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    // Take ownership before doing any I/O or simulation. Keep at most four
    // idle engines, independently of the number of recordings on disk.
    static PLAYERS: Mutex<VecDeque<Window>> = Mutex::new(VecDeque::new());
    let meta = file.metadata().ok()?;
    let prior = {
        let mut cache = PLAYERS.lock().ok()?;
        cache
            .iter()
            .position(|w| same_file(&w.meta, &meta))
            .and_then(|i| cache.remove(i))
    };
    use backmux::web::Projection;
    let mut w = Window::load(prior, file, meta, header, span, Some(checkpoint))?;
    let target = match request {
        Projection::Frame(t) | Projection::Directory(Some(t)) => t,
        Projection::Directory(None) => w.player.horizon(),
    };
    let cut = match w.prepared {
        Some((ns, cut)) if ns == target => cut,
        _ => {
            let cut = w.player.seek(target)?;
            w.prepared = Some((target, cut));
            cut
        }
    };
    let frame = match request {
        Projection::Directory(_) => w.player.directory(target, cut)?,
        Projection::Frame(_) => match &w.frame {
            Some((ns, bytes)) if *ns == target => bytes.clone(),
            _ => {
                let bytes = super::replay::project(&w.player, target, cut)?;
                w.frame = Some((target, bytes.clone()));
                bytes
            }
        },
    };
    let mut cache = PLAYERS.lock().ok()?;
    cache.retain(|prior| !same_file(&prior.meta, &w.meta));
    if cache.len() == 4 {
        cache.pop_front();
    }
    cache.push_back(w);
    Some(frame)
}
