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
    gop::REPR_LOGICAL,
    io::FileStorage,
    reader::{Reader, SeekTier},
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
        let pos = self
            .reader
            .position(at, SeekTier::Journal)
            .map_err(failed)?;
        let selected = pos.selected_ns;
        if pos.run_id != id || !bounds.contains(&selected) {
            return Err(failure(
                "frame_unavailable",
                "This run has no frame at the requested time.",
            ));
        }
        let beat = self
            .reader
            .beat_time(selected)
            .map_err(failed)?
            .min(self.run.end);
        let state = if pos.representation == REPR_LOGICAL {
            let mut cut = self.reader.played_cut(beat, false).map_err(failed)?;
            cut.time_ns = cut.time_ns.min(self.run.end);
            self.reader
                .layout_run_by(id, self.cols, self.rows, cut)
                .map_err(failed)?
        } else {
            let screens = self.screens.as_mut().ok_or_else(|| {
                failure(
                    "recording_unavailable",
                    "Cannot open the recorded screens for this run.",
                )
            })?;
            let mut state = State::new(1, 1).map_err(failed)?;
            screens
                .seek_in(start, beat, false, &mut state)
                .map_err(failed)?;
            state
        };
        Ok((selected - start, Frame::project(state, masker)?))
    }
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
