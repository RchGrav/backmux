//! One image capture per compositor. The clipboard is always this machine's;
//! the image goes to the machine where the destination program runs.
//! Closing the worker's pipe endpoint signals completion, including on unwind.
mod deliver;
mod ssh;

use deliver::Carrier;
use std::ffi::{c_char, c_int, CStr, OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

const MAX: usize = 32 << 20;
const KEEP: Duration = Duration::from_secs(24 * 3600);
const PS: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";
const READ: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$i = [System.Windows.Forms.Clipboard]::GetImage()
if ($null -eq $i) { exit 3 }
$m = New-Object System.IO.MemoryStream
$i.Save($m, [System.Drawing.Imaging.ImageFormat]::Png)
if ($m.Length -gt 33554432) { exit 3 }
$m.WriteTo([Console]::OpenStandardOutput())
"#;

fn valid(data: &[u8]) -> bool {
    if data.len() > MAX {
        return false;
    }
    let Ok(mut r) = png::Decoder::new(data).read_info() else {
        return false;
    };
    let n = r.output_buffer_size();
    n <= 128 << 20 && r.next_frame(&mut vec![0; n]).is_ok() && r.finish().is_ok()
}

fn capture(cmd: &mut Command) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()?
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() > MAX {
        let _ = child.kill();
    }
    (child.wait().ok()?.success() && result.is_ok() && valid(&bytes)).then_some(bytes)
}

fn linux() -> Option<Vec<u8>> {
    // The deadline bounds an event wait even when a clipboard owner hangs.
    if Path::new(PS).exists() {
        let mut sockets = Vec::new();
        if let Ok(entries) = fs::read_dir("/run/WSL") {
            for e in entries.flatten() {
                if e.file_name().as_encoded_bytes().ends_with(b"_interop")
                    && e.file_type().is_ok_and(|t| t.is_socket())
                {
                    sockets.push(e.path());
                }
            }
        }
        let inherited = std::env::var_os("WSL_INTEROP").map(PathBuf::from);
        sockets.sort_by_key(|p| Some(p) != inherited.as_ref());
        for socket in sockets {
            if let Some(bytes) = capture(Command::new("timeout").env("WSL_INTEROP", socket).args([
                "-k",
                "1",
                "5",
                PS,
                "-NoProfile",
                "-NonInteractive",
                "-Sta",
                "-Command",
                READ,
            ])) {
                return Some(bytes);
            }
        }
    }
    capture(Command::new("timeout").args([
        "-k",
        "1",
        "4",
        "wl-paste",
        "--no-newline",
        "--type",
        "image/png",
    ]))
    .or_else(|| {
        capture(Command::new("timeout").args([
            "-k",
            "1",
            "4",
            "xclip",
            "-selection",
            "clipboard",
            "-out",
            "-target",
            "image/png",
        ]))
    })
}

fn read_image() -> Option<Vec<u8>> {
    if cfg!(target_os = "macos") {
        capture(Command::new("/usr/bin/osascript").args([
            "-e",
            "set p to (the clipboard as «class PNGf»)",
            "-e",
            "write p to (open for access POSIX file \"/dev/stdout\" with write permission)",
        ]))
    } else {
        linux()
    }
}

fn prepare(dir: &Path) -> io::Result<()> {
    if let Err(e) = DirBuilder::new().mode(0o700).create(dir) {
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != 0o700 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    for file in fs::read_dir(dir)?.flatten() {
        let path = file.path();
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("paste-") && s.ends_with(".png"))
            && file.file_type().is_ok_and(|t| t.is_file())
            && file
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= KEEP))
        {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

fn folder() -> PathBuf {
    PathBuf::from(format!("/tmp/backmux-clipboard-{}", unsafe {
        libc::geteuid()
    }))
}

fn name() -> String {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("paste-{}-{stamp}.png", std::process::id())
}

// Unclaimed images (changed foreground, closed console, write error) are
// removed immediately. Delivered paths must outlive the paste event.
struct Image(PathBuf);
impl Drop for Image {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn stage(dir: &Path, bytes: &[u8]) -> io::Result<Image> {
    let path = dir.join(name());
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    let image = Image(path);
    file.write_all(bytes)?;
    Ok(image)
}

/// What a finished capture has for the destination.
enum Outcome {
    Here(Image),
    /// A path on another machine. One that is not claimed stays there until
    /// a later paste removes images a day old.
    There(String),
    NoImage,
    Failed,
}

fn work(carrier: &Carrier) -> Outcome {
    let Some(bytes) = read_image() else {
        return Outcome::NoImage;
    };
    if let Carrier::Here = carrier {
        let dir = folder();
        return prepare(&dir)
            .and_then(|()| stage(&dir, &bytes))
            .map_or(Outcome::Failed, Outcome::Here);
    }
    deliver::send(carrier, &name(), &bytes).map_or(Outcome::Failed, Outcome::There)
}

pub struct Paste {
    wake: io::PipeReader,
    target: Vec<u8>,
    receiver: Receiver<Outcome>,
}

fn start(target: Vec<u8>, work: impl FnOnce() -> Outcome + Send + 'static) -> io::Result<Paste> {
    let (wake, done) = io::pipe()?;
    let (sender, receiver) = mpsc::sync_channel(1); // one outcome per job
    std::thread::Builder::new()
        .name("image-paste".into())
        .spawn(move || {
            let _ = sender.send(work());
            drop(done);
        })?;
    Ok(Paste {
        wake,
        target,
        receiver,
    })
}

unsafe fn words(mut argv: *const *const c_char) -> Vec<OsString> {
    let mut out = Vec::new();
    while !argv.is_null() && !(*argv).is_null() {
        out.push(OsStr::from_bytes(CStr::from_ptr(*argv).to_bytes()).to_owned());
        argv = argv.add(1);
    }
    out
}

/// kind is enum bm_image_carrier (include/backmux/app.h).
#[no_mangle]
pub unsafe extern "C" fn bm_image_start(
    target: *const c_char,
    kind: c_int,
    argv: *const *const c_char,
) -> *mut Paste {
    let argv = words(argv);
    let carrier = match kind {
        0 => Some(Carrier::Here),
        1 => Some(Carrier::Shell(argv)),
        2 => ssh::reach(&argv).map(Carrier::Shell),
        3 => Some(Carrier::Link(argv)),
        _ => None,
    };
    let Some(carrier) = carrier else {
        return std::ptr::null_mut();
    };
    start(CStr::from_ptr(target).to_bytes().to_vec(), move || {
        work(&carrier)
    })
    .map_or(std::ptr::null_mut(), |p| Box::into_raw(Box::new(p)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_image_fd(job: *const Paste) -> c_int {
    job.as_ref().map_or(-1, |p| p.wake.as_raw_fd())
}

unsafe fn put(path: &[u8], out: *mut c_char, cap: usize) -> bool {
    if path.len() >= cap {
        return false;
    }
    std::ptr::copy_nonoverlapping(path.as_ptr(), out.cast(), path.len());
    *out.add(path.len()) = 0;
    true
}

/// Answers enum bm_image_result (include/backmux/app.h).
#[no_mangle]
pub unsafe extern "C" fn bm_image_finish(
    job: *mut Paste,
    target: *const c_char,
    out: *mut c_char,
    cap: usize,
) -> c_int {
    const READY: c_int = 0;
    const CANCELLED: c_int = 1;
    const NO_IMAGE: c_int = 2;
    const FAILED: c_int = 3;
    if job.is_null() {
        return CANCELLED;
    }
    let job = Box::from_raw(job);
    if target.is_null() || CStr::from_ptr(target).to_bytes() != job.target {
        return CANCELLED;
    }
    match job.receiver.try_recv() {
        Ok(Outcome::Here(mut image)) if put(image.0.as_os_str().as_bytes(), out, cap) => {
            image.0.clear();
            READY
        }
        Ok(Outcome::There(path)) if put(path.as_bytes(), out, cap) => READY,
        Ok(Outcome::NoImage) => NO_IMAGE,
        _ => FAILED,
    }
}

/// Stores an image that a linked machine sent, for a program here.
#[no_mangle]
pub unsafe extern "C" fn bm_image_store(
    bytes: *const u8,
    len: usize,
    out: *mut c_char,
    cap: usize,
) -> bool {
    let bytes = std::slice::from_raw_parts(bytes, len);
    let dir = folder();
    if !valid(bytes) || prepare(&dir).is_err() {
        return false;
    }
    let Ok(mut image) = stage(&dir, bytes) else {
        return false;
    };
    let ok = put(image.0.as_os_str().as_bytes(), out, cap);
    if ok {
        image.0.clear();
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, FileTimes};

    fn dir(name: &str) -> PathBuf {
        let d = PathBuf::from(format!("/tmp/bm-image-{name}-{}", std::process::id()));
        prepare(&d).unwrap();
        d
    }

    #[test]
    fn private_and_expired() {
        let d = dir("age");
        let old = stage(&d, b"old").unwrap();
        let fresh = stage(&d, b"fresh").unwrap();
        assert_eq!(d.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(fresh.0.metadata().unwrap().mode() & 0o777, 0o600);
        File::open(&old.0)
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() - KEEP))
            .unwrap();
        prepare(&d).unwrap();
        assert!(!old.0.exists());
        assert!(fresh.0.exists());
        drop(fresh);
        fs::remove_dir(d).unwrap();
    }

    #[test]
    fn refuses_symlink() {
        let d = dir("link");
        let link = d.join("dir");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(prepare(&link).is_err());
        fs::remove_file(link).unwrap();
        fs::remove_dir(d).unwrap();
    }

    #[test]
    fn validates_complete_png() {
        let mut png = Vec::new();
        png::Encoder::new(&mut png, 1, 1)
            .write_header()
            .unwrap()
            .write_image_data(&[255])
            .unwrap();
        assert!(valid(&png));
        assert!(!valid(&png[..png.len() / 2]));
        assert!(!valid(b"plain text"));
    }

    #[test]
    fn completion_requires_original_destination() {
        let d = dir("target");
        for target in [c"pane1:agy", c"pane2:agy", c"pane1:shell"] {
            let image = stage(&d, b"image").unwrap();
            let path = image.0.clone();
            let job = Box::into_raw(Box::new(
                start(b"pane1:agy".to_vec(), move || Outcome::Here(image)).unwrap(),
            ));
            let mut out = [0; 256];
            unsafe {
                let mut fd = libc::pollfd {
                    fd: bm_image_fd(job),
                    events: libc::POLLIN,
                    revents: 0,
                };
                assert_eq!(libc::poll(&mut fd, 1, 5000), 1);
                let ok = bm_image_finish(job, target.as_ptr(), out.as_mut_ptr(), out.len()) == 0;
                assert_eq!(ok, target == c"pane1:agy");
                assert_eq!(ok, path.exists());
                if ok {
                    assert_eq!(
                        CStr::from_ptr(out.as_ptr()).to_bytes(),
                        path.as_os_str().as_encoded_bytes()
                    );
                    fs::remove_file(path).unwrap();
                }
            }
        }
        fs::remove_dir(d).unwrap();
    }
}
