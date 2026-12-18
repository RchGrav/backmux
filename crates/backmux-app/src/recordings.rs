//! Adapt the native terminal encoders and the Record Manager to the
//! application API. The recording reader and credential projection live
//! in `backmux`. The encoders never open the recording.
use backmux::api::{Config, ProcessRef, RecordedRuns, RenderFormat, ScreenHandle};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, OsStr},
    io::{self, BufWriter, Write},
    os::unix::ffi::OsStrExt,
    ptr, slice,
    sync::Arc,
};

extern "C" {
    fn bm_render_recording(
        state: *const c_void,
        png: bool,
        bytes: *mut *mut u8,
        len: *mut usize,
    ) -> c_int;
    fn backmux_format_rfc3339_utc_from_ns(unix_ns: i64, out: *mut c_char, n: usize);
}

pub fn render(screen: &ScreenHandle, format: RenderFormat) -> Option<Arc<[u8]>> {
    let (mut bytes, mut len) = (ptr::null_mut(), 0);
    // The encoder borrows the active buffer for this call and returns its
    // own allocation. Rust copies the bytes into a shared result.
    unsafe {
        if bm_render_recording(
            ptr::from_ref(screen).cast(),
            matches!(format, RenderFormat::Png),
            &mut bytes,
            &mut len,
        ) != 0
        {
            return None;
        }
        let result = Arc::from(slice::from_raw_parts(bytes, len));
        libc::free(bytes.cast());
        Some(result)
    }
}

fn list(runs: &mut RecordedRuns, json: bool) -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    if json {
        write!(out, "[")?;
    } else {
        writeln!(out, " RUN  STARTED (UTC)                        DURATION")?;
    }
    for id in 1..=runs.count() {
        let run = runs
            .get(id)
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let (start, end) = (run.reference.start_ns, run.end_ns);
        if json {
            let sep = if id == 1 { "" } else { "," };
            write!(
                out,
                r#"{sep}{{"run":{id},"start_ns":{start},"end_ns":{end}}}"#
            )?;
        } else {
            let mut buf = [0; 64];
            if let Ok(ns) = i64::try_from(start) {
                unsafe { backmux_format_rfc3339_utc_from_ns(ns, buf.as_mut_ptr(), buf.len()) };
            }
            let stamp = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
            let seconds = (end - start) as f64 / 1e9;
            writeln!(out, "{id:4}  {stamp:34} {seconds:.3}s")?;
        }
    }
    if json {
        writeln!(out, "]")?;
    }
    out.flush()
}

/// The caller lends a resolved recording directory and a process record ID
/// for this call. Return zero on success or a positive errno on failure.
#[no_mangle]
unsafe extern "C" fn bm_recording_runs(dir: *const c_char, id: *const c_char, json: bool) -> c_int {
    if dir.is_null() || id.is_null() {
        return libc::EINVAL;
    }
    let config = Config {
        store_dir: OsStr::from_bytes(CStr::from_ptr(dir).to_bytes()).into(),
        ..Default::default()
    };
    let Ok(process) = ProcessRef::try_from(CStr::from_ptr(id).to_string_lossy().into_owned())
    else {
        return libc::EINVAL;
    };
    let mut runs = match RecordedRuns::open(&config, process) {
        Ok(index) => index,
        Err(reply) if reply.body["error"]["code"] == "not_found" => return libc::ENOENT,
        Err(reply) if reply.body["error"]["code"] == "unsupported_recording" => {
            return libc::EPROTONOSUPPORT
        }
        Err(_) => return libc::EINVAL,
    };
    list(&mut runs, json)
        .err()
        .map_or(0, |e| e.raw_os_error().unwrap_or(libc::EIO))
}
