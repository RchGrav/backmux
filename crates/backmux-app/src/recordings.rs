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

/// Read raw VT bytes from borrowed `in_fd`, clean through `PinotVt` (+ Vault
/// masking when `store_dir` is non-NULL), and write UTF-8 text to borrowed `out_fd`.
#[no_mangle]
unsafe extern "C" fn bm_clean_log_fd(
    in_fd: c_int,
    out_fd: c_int,
    store_dir: *const c_char,
    rows: u16,
    cols: u16,
    is_pty: bool,
) -> c_int {
    use std::io::Read;
    use std::mem::ManuallyDrop;
    use std::os::fd::FromRawFd;
    use std::path::Path;
    if in_fd < 0 || out_fd < 0 {
        return libc::EINVAL;
    }
    let store_path = if store_dir.is_null() {
        None
    } else {
        Some(Path::new(OsStr::from_bytes(CStr::from_ptr(store_dir).to_bytes())))
    };
    let mut reader = ManuallyDrop::new(std::fs::File::from_raw_fd(in_fd));
    let mut raw = Vec::new();
    if let Err(e) = reader.read_to_end(&mut raw) {
        return e.raw_os_error().unwrap_or(libc::EIO);
    }
    let cleaned = backmux::export::clean_and_mask_vt_bytes(store_path, &raw, rows, cols, is_pty);
    let mut writer = ManuallyDrop::new(std::fs::File::from_raw_fd(out_fd));
    if let Err(e) = writer.write_all(cleaned.as_bytes()).and_then(|()| writer.flush()) {
        return e.raw_os_error().unwrap_or(libc::EIO);
    }
    0
}

/// Run `manager runs|export` for a remote `<target>@<machine>` or remote `--clip` chapters.
#[no_mangle]
unsafe extern "C" fn bm_manager_remote_recording(
    store_dir: *const c_char,
    home_dir: *const c_char,
    target: *const c_char,
    argc: c_int,
    argv: *const *const c_char,
    json: bool,
) -> c_int {
    use std::path::Path;
    if store_dir.is_null() || target.is_null() || argc <= 0 || argv.is_null() {
        return 1;
    }
    let store = Path::new(OsStr::from_bytes(CStr::from_ptr(store_dir).to_bytes()));
    let home = if home_dir.is_null() {
        None
    } else {
        let bytes = CStr::from_ptr(home_dir).to_bytes();
        (!bytes.is_empty()).then(|| Path::new(OsStr::from_bytes(bytes)))
    };
    let target_s = CStr::from_ptr(target).to_string_lossy();
    let mut args = Vec::with_capacity(argc as usize);
    for i in 0..argc as usize {
        let ptr = *argv.add(i);
        if ptr.is_null() {
            return 1;
        }
        args.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
    }
    backmux::export::run_remote_manager_recording(store, home, &target_s, &args, json)
}
