//! Elapsed-time playback and discovery share the same descriptors, bounds
//! and commit recovery. Occurrence reconstruction uses its exact edit order.
use super::{
    display::{Frame, RenderFormat},
    failure, invalid,
    source::{Archive, Index, Run},
    ActionResult,
};
use crate::api::{native::Runner, Config, ProcessRef, Reply, RunRef};
use crate::vault::mask::SecretMasker;
use serde_json::{json, Value};
use std::sync::Arc;
use th::{
    io::FileStorage,
    reader::Reader,
    search::Source,
    rec::viewport::Viewport,
    state::State,
};

pub struct RecordedRuns(Index);

/// A recorded exit is an archive fact. An open run alone cannot establish
/// whether the original terminal process is still alive.
pub struct RecordedRun {
    pub reference: RunRef,
    pub end_ns: u64,
    pub open: bool,
    pub exit_kind: u8,
    pub exit_value: i32,
}

impl RecordedRuns {
    pub fn open(config: &Config, process: ProcessRef) -> Result<Self, Reply> {
        Archive::open(config, process)?.index().map(Self)
    }

    pub fn count(&self) -> u64 {
        self.0.count
    }

    pub fn get(&mut self, id: u64) -> Result<RecordedRun, Reply> {
        let (run, record) = self.0.details(id)?;
        Ok(RecordedRun {
            reference: run.reference,
            end_ns: run.end,
            open: run.running,
            exit_kind: record.exit_kind,
            exit_value: record.exit_value,
        })
    }
}

pub(super) struct Player {
    pub run: Run,
    reader: Reader<FileStorage>,
    screens: Option<Viewport>,
    pinot: Option<th::ffi_rec::PinotViewport>,
    cols: u32,
    rows: u32,
}

impl Player {
    pub fn open(archive: Archive, number: u64, cols: u32, rows: u32) -> ActionResult<Self> {
        if !(1..=512).contains(&cols) || !(1..=256).contains(&rows) {
            return Err(invalid("Use 1 to 512 columns and 1 to 256 rows."));
        }
        let mut index = archive.index()?;
        let run = index.run(Some(number))?;
        let pinot = run.archive.pinot(run.reference.start_ns)
            .and_then(|session| session.filter(|(origin, _)| *origin == run.reference.start_ns)
                .map(|(origin, archive)| th::ffi_rec::PinotViewport::from_archive(archive, 0, origin))
                .transpose())
            .map_err(|_| failure("recording_unavailable", "Cannot open the recorded screens for this run."))?;
        let screens = index.screens.map(|recording| {
            let mut view = Viewport::new(recording);
            view.select_run(th::run::RunWindow {
                id: number,
                start_ns: run.reference.start_ns,
                end_ns: run.end,
            });
            view
        });
        Ok(Self {
            run,
            reader: index.reader,
            pinot,
            screens,
            cols,
            rows,
        })
    }

    pub fn frame(&mut self, at: u64, masker: Option<&SecretMasker>) -> ActionResult<(u64, Frame)> {
        let start = self.run.reference.start_ns;
        let id = self.run.reference.run;
        let bounds = start..=self.run.end;
        if !bounds.contains(&at) {
            return Err(invalid("The elapsed time is outside the recorded run."));
        }
        let failed = |_| {
            failure(
                "reconstruction_failed",
                "Cannot reconstruct the recorded frame.",
            )
        };
        let selected = at;
        if self.reader.span_at_or_before(at).map_err(failed)?.run_id != id {
            return Err(failure(
                "frame_unavailable",
                "This run has no frame at the requested time.",
            ));
        }
        if let Some(view) = &mut self.pinot {
            let mut state = State::new(1, 1).map_err(failed)?;
            view.seek(at, false).map_err(failed)?;
            view.fill(&mut state, Some((self.rows, self.cols))).map_err(failed)?;
            return Ok((selected - start, Frame::project(state, masker)?));
        }
        let beat = self
            .reader
            .beat_time(selected)
            .map_err(failed)?
            .min(self.run.end);
        let state = {
            let screens = self.screens.as_mut().ok_or_else(|| {
                failure(
                    "recording_unavailable",
                    "Cannot open the recorded screens for this run.",
                )
            })?;
            let mut state = State::new(1, 1).map_err(failed)?;
            screens
                .seek_view(start, beat, self.rows, self.cols, &mut state)
                .map_err(failed)?;
            state
        };
        Ok((selected - start, Frame::project(state, masker)?))
    }
}

#[cfg(feature = "ai")]
pub struct ReplayFrame {
    pub target: String,
    pub run: u64,
    pub frame_time_ns: u64,
    pub elapsed_ns: u64,
    pub clamped: bool,
    pub cols: u32,
    pub rows: u32,
    pub lines: Vec<String>,
    pub text: String,
    pub image_len: usize,
}

/// Resolve an absolute event timestamp to the matching recorded run and render
/// the frame at or immediately preceding `event_ns`.
#[cfg(feature = "ai")]
pub(crate) fn render_target_at(
    runner: &Runner<'_>,
    target: &str,
    event_ns: u64,
    cols: u32,
    rows: u32,
    format: Option<RenderFormat>,
) -> ActionResult<ReplayFrame> {
    let archive = runner.recording_archive(target)?;
    let mut idx = archive.clone().index()?;
    let total = idx.count;
    if total == 0 {
        return Err(failure(
            "frame_unavailable",
            "No recorded runs exist for this target.",
        ));
    }
    let mut chosen: Option<(u64, u64, u64)> = None;
    for num in 1..=total {
        let (run, _) = idx.details(num)?;
        let start = run.reference.start_ns;
        let end = run.end;
        if (start..=end).contains(&event_ns) {
            chosen = Some((num, start, end));
            break;
        }
        if start <= event_ns {
            chosen = Some((num, start, end));
        }
    }
    let (run_num, start, end) = chosen.ok_or_else(|| {
        failure(
            "frame_unavailable",
            "No recorded frame precedes this event timestamp.",
        )
    })?;
    let clamped = event_ns > end;
    let seek_ns = event_ns.clamp(start, end);
    let mut player = Player::open(archive, run_num, cols, rows)?;
    let (elapsed_ns, frame) = player.frame(seek_ns, runner.masker)?;
    let (fcols, frows) = frame.state.dims();
    let (text, image_len) = match format {
        None => (String::new(), 0),
        Some(RenderFormat::Ruler) => (
            String::from_utf8_lossy(&frame.render(RenderFormat::Ruler)?).into_owned(),
            0,
        ),
        Some(RenderFormat::Png) => {
            let bytes = frame.render(RenderFormat::Png)?;
            (String::new(), bytes.len())
        }
    };
    Ok(ReplayFrame {
        target: player.run.reference.process.id().to_string(),
        run: run_num,
        frame_time_ns: start.saturating_add(elapsed_ns),
        elapsed_ns,
        clamped,
        cols: fcols,
        rows: frows,
        text: if text.is_empty() {
            frame.lines.join("\n") + "\n"
        } else {
            text
        },
        lines: frame.lines,
        image_len,
    })
}

impl Runner<'_> {
    pub(crate) fn recorded_runs(&self, x: &Value) -> ActionResult<Reply> {
        let archive = self.recording_archive(x["target"].as_str().unwrap_or_default())?;
        let mut index = RecordedRuns(archive.index()?);
        let offset = x["offset"].as_u64().unwrap_or_default();
        let total = index.count();
        let count = total
            .saturating_sub(offset)
            .min(x["limit"].as_u64().unwrap_or(u64::MAX));
        if count > 20_000 {
            return Err(failure(
                "output_limit",
                "Provide a limit and offset for this recording.",
            ));
        }
        let mut runs = Vec::with_capacity(count as usize);
        for i in 0..count {
            let run = index.get(offset + i + 1)?;
            let r = &run.reference;
            // Keep the original integer fields for existing clients. A run
            // reference and decimal times also survive a JavaScript round trip.
            runs.push(
                json!({"run":r.run,"start_ns":r.start_ns,"end_ns":run.end_ns,
                "recording":r,"through_ns":run.end_ns.to_string(),
                "duration_ns":(run.end_ns-r.start_ns).to_string(),
                "open":run.open,"exit_code":(run.exit_kind==1).then_some(run.exit_value),
                "signal":(run.exit_kind==2).then_some(run.exit_value)}),
            );
        }
        Ok(Reply::ok(json!({"runs":runs,"total":total,
            "next":(offset.saturating_add(count)<total).then(||offset+count)})))
    }

    pub(crate) fn recorded_frame(&self, x: &Value) -> ActionResult<Reply> {
        let archive = self.recording_archive(x["target"].as_str().unwrap_or_default())?;
        let mut player = Player::open(archive, x["run"].as_u64().unwrap_or(0), 80, 24)?;
        let at = player.run.at_ms(x["at_ms"].as_u64().unwrap_or(0))?;
        let (elapsed, frame) = player.frame(at, self.masker)?;
        let (cols, rows) = frame.state.dims();
        let format = x["format"].as_str().unwrap_or("json");
        let mut data = json!({"target":player.run.reference.process, "run":player.run.reference.run,
            "at_ms":elapsed/1_000_000,"rows":rows,"cols":cols,"format":format});
        let mut image: Option<Arc<[u8]>> = None;
        match format {
            "json" => data["lines"] = json!(frame.lines),
            "text" => data["text"] = json!(frame.lines.join("\n") + "\n"),
            "ruler" => {
                data["text"] = json!(String::from_utf8_lossy(&frame.render(RenderFormat::Ruler)?))
            }
            "png" => image = Some(frame.render(RenderFormat::Png)?),
            _ => return Err(invalid("Select JSON, text, ruler or PNG.")),
        }
        let mut reply = Reply::ok(data);
        reply.image = image;
        Ok(reply)
    }
}
