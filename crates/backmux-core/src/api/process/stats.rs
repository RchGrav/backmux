use super::{error, ProcessState, Reply, Runner};
use crate::{events::Notification, vault::mask::mask_json_value};
use serde_json::json;
use std::{
    io,
    time::{Duration, Instant},
};

pub struct ResourceSample {
    pub cpu_percent: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub pids: Option<usize>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

/// Both samples refer to one open process snapshot.
pub trait ResourceSampler {
    fn tree(self: Box<Self>) -> Result<super::ProcessRows, super::TreeFailure>;
    fn begin(&mut self);
    fn finish(self: Box<Self>) -> ResourceSample;
}

impl Runner<'_> {
    pub(in crate::api) fn process_stats(&self, target: &str) -> Result<Option<Reply>, Reply> {
        let Some(source) = self.local_processes(target) else {
            return Ok(None);
        };
        self.authorize_process("stats", target)?;
        let (record, mut sampler) =
            match self.lookup(source, target, |dir| source.sampler(dir, target)) {
                Ok(pair) => pair,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(error(e)),
            };
        let process = record.observed;
        if self.config.caller_sandbox.sandboxed {
            self.authorize_process("stats", process.id.id())?;
        }
        sampler.begin();
        if process.state == ProcessState::Running {
            // CPU use is a delta over the CLI's single-frame sampling interval.
            let failed = |_| {
                Reply::fail(
                    "watch_failed",
                    "Cannot wait for the second resource sample.",
                    "process.stats",
                )
            };
            let wake = Notification::new().map_err(failed)?;
            if let Some(op) = self.operation {
                let sender = wake.sender();
                op.on_cancel(move || sender.wake());
            }
            wake.wait_until(Some(Instant::now() + Duration::from_millis(250)))
                .map_err(failed)?;
            if self.operation.is_some_and(|op| op.cancelled()) {
                return Err(Reply::fail(
                    "cancelled",
                    "Resource sampling was cancelled.",
                    "process.stats",
                ));
            }
        }
        let result = sampler.finish();
        let mut row = json!({"ID":process.id,"Name":process.name.as_deref().unwrap_or("-"),
            "CPUPerc":result.cpu,"MemUsage":result.memory,"PIDs":result.pids});
        if let Some(mask) = self.masker {
            mask_json_value(&mut row, mask);
        }
        let stdout = format!("{row}\n");
        Ok(Some(Reply::ok(
            json!({"stats":row,"cpu_percent":result.cpu_percent,
            "rss_bytes":result.rss_bytes,"execution":process.execution,
            "stdout":stdout,"stderr":"","cli_status":0}),
        )))
    }
}
