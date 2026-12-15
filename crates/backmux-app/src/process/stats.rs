use super::Snapshot;
use backmux_core::api::{ResourceSample, ResourceSampler};
use libc::{c_char, c_void};
use std::ffi::CStr;

#[repr(C)]
#[derive(Default)]
struct Stats {
    cpu_percent: f64,
    rss_bytes: u64,
    pids: usize,
    cpu: [c_char; 32],
    memory: [c_char; 32],
}

extern "C" {
    fn bm_stats_begin(snapshot: *mut c_void);
    fn bm_stats_finish(snapshot: *mut c_void, result: *mut Stats);
}

impl ResourceSampler for Snapshot {
    fn tree(
        self: Box<Self>,
    ) -> Result<backmux_core::api::ProcessRows, backmux_core::api::TreeFailure> {
        unsafe { super::tree::tree(self.0) }
    }

    fn begin(&mut self) {
        unsafe { bm_stats_begin(self.0) }
    }

    fn finish(self: Box<Self>) -> ResourceSample {
        let mut result = Stats::default();
        unsafe { bm_stats_finish(self.0, &mut result) };
        // Both labels are written into the caller's fixed buffers by snprintf.
        let label = |buf: &[c_char]| {
            (buf[0] != 0).then(|| {
                unsafe { CStr::from_ptr(buf.as_ptr()) }
                    .to_string_lossy()
                    .into_owned()
            })
        };
        let cpu = label(&result.cpu);
        let memory = label(&result.memory);
        ResourceSample {
            cpu_percent: cpu.as_ref().map(|_| result.cpu_percent),
            rss_bytes: memory.as_ref().map(|_| result.rss_bytes),
            pids: (result.pids > 0).then_some(result.pids),
            cpu,
            memory,
        }
    }
}
