//! Reconstruct the recorded operation, including changes at the same instant.
//! Only masked text and geometry cross the structured action boundary.
use super::display::Frame;
use super::{
    failure, invalid,
    source::{Archive, Run},
    stale, ActionResult,
};
use crate::api::{native::Runner, OccurrenceRef, Reply};
use serde_json::{json, Value};
use th::search::Hit;

impl Run {
    pub(super) fn validate_hit(&self, h: Hit) -> ActionResult<()> {
        if h.logical || !(self.reference.start_ns..=self.end).contains(&h.at)
            || !(self.reference.start_ns..=self.end).contains(&h.time)
        {
            return Err(stale());
        }
        let reader = self.archive.reader()?;
        let (window, _) = reader
            .run_window(self.reference.run, Some(self.end))
            .map_err(|_| stale())?;
        if !window.contains(h.time) || !window.contains(h.at) {
            return Err(stale());
        }
        Ok(())
    }
}

impl Runner<'_> {
    pub(crate) fn reconstruct(&self, x: &Value) -> ActionResult<Reply> {
        let reference = x["occurrence"]
            .as_str()
            .unwrap_or_default()
            .parse::<OccurrenceRef>()
            .map_err(|e| invalid(&e.to_string()))?;
        let run = Archive::open(self.config, reference.recording.process.clone())?
            .run(Some(reference.recording.run))?;
        if run.reference != reference.recording {
            return Err(stale());
        }
        if reference.hit.logical || reference.hit.time > run.end || reference.hit.at > run.end {
            return Err(stale());
        }
        let cols = x["cols"].as_u64().unwrap_or(80) as u32;
        let rows = x["rows"].as_u64().unwrap_or(24) as u32;
        if !(1..=512).contains(&cols) || !(1..=256).contains(&rows) {
            return Err(invalid("Use 1 to 512 columns and 1 to 256 rows."));
        }
        let landing = reference
            .hit
            .reconstruct_in(&run.archive, run.reference.run, cols, rows)
            .map_err(|err| {
                if err == th::Error::NotFound {
                    return stale();
                }
                failure(
                    "reconstruction_failed",
                    "Cannot reconstruct the recorded operation.",
                )
            })?;
        let frame = Frame::project(landing.state, self.masker)?;
        let (width, height) = frame.state.dims();
        let buffer = frame.state.active_buffer();
        let cursor = frame.cursor()?;
        Ok(Reply::ok(json!({
            "occurrence":reference,"recording":run.reference,
            "at_ns":reference.hit.at.to_string(),"playback_ns":landing.playback_ns.to_string(),
            "operation":reference.hit.op.to_string(),"time_ns":reference.hit.time.to_string(),
            "logical":reference.hit.logical,"line":reference.hit.line.to_string(),
            "cols":width,"rows":height,"alternate":buffer!=0,
            "cursor":cursor,"lines":frame.lines
        })))
    }
}
