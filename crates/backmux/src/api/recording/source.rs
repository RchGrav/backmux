//! Open only recording files under the configured local store. The recording
//! worker reads from its own descriptors, including the two live sidecars.
use super::{failure, invalid, ActionResult};
use crate::api::{native::Runner, Config, ProcessRef, RunRef};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    sync::Arc,
};
use th::{gop::RunRecord, io::FileStorage, reader::Reader, search::Source};

#[derive(Clone)]
pub(super) struct Archive {
    pub process: ProcessRef,
    dir: Arc<File>,
    file: Arc<File>,
}

#[derive(Clone)]
pub(super) struct Run {
    pub archive: Archive,
    pub reference: RunRef,
    pub end: u64,
    pub running: bool,
}

pub(super) fn permitted(config: &Config, _id: &ProcessRef) -> ActionResult<()> {
    authorize(config)
}

pub(super) fn authorize(_config: &Config) -> ActionResult<()> {
    Ok(())
}

fn open_at(dir: &File, name: &str, directory: bool) -> io::Result<File> {
    let c = CString::new(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NONBLOCK
        | libc::O_NOFOLLOW
        | if directory { libc::O_DIRECTORY } else { 0 };
    // The directory is held open for this call. Every name is a single
    // component built from a validated record ID or a fixed suffix.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    let m = f.metadata()?;
    let uid = unsafe { libc::geteuid() };
    if (!directory && !m.is_file()) || (uid != 0 && m.uid() != 0 && m.uid() != uid) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(f)
}

impl Archive {
    pub fn open(config: &Config, process: ProcessRef) -> ActionResult<Self> {
        permitted(config, &process)?;
        let open = || -> io::Result<Self> {
            let mut dir = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(&config.store_dir)?;
            let name = format!("{}.runs", process.id());
            let file = match open_at(&dir, &name, false) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    dir = open_at(&dir, "logs", true)?;
                    open_at(&dir, &name, false)?
                }
                r => r?,
            };
            Ok(Self {
                process,
                dir: Arc::new(dir),
                file: Arc::new(file),
            })
        };
        open().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => failure(
                "not_found",
                "No local terminal recording for this process record.",
            ),
            _ => failure(
                "recording_unavailable",
                "Cannot open this local recording. Check ownership and file type.",
            ),
        })
    }

    pub fn same_file(&self, other: &Self) -> bool {
        match (self.file.metadata(), other.file.metadata()) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }

    pub fn reader(&self) -> ActionResult<Reader<FileStorage>> {
        self.archive()
            .and_then(|f| Reader::open(FileStorage::new(f)))
            .map_err(|error| match error {
                th::Error::Unsupported => failure(
                    "unsupported_recording",
                    "This version of Backmux cannot read the recording format.",
                ),
                _ => failure(
                    "recording_unavailable",
                    "The recording has no readable commit.",
                ),
            })
    }

    pub fn run(self, wanted: Option<u64>) -> ActionResult<Run> {
        self.index()?.run(wanted)
    }

    pub fn index(self) -> ActionResult<Index> {
        let reader = self.reader()?;
        let count = reader.committed_run_count().map_err(unreadable)?;
        Ok(Index {
            archive: self,
            reader,
            count,
        })
    }
}

// These descriptors and the committed range belong to the same lookup.
// Frame reads never reopen a recording by name.
pub(super) struct Index {
    archive: Archive,
    pub reader: Reader<FileStorage>,
    pub count: u64,
}

fn unreadable(_: th::Error) -> crate::api::Reply {
    failure(
        "recording_unavailable",
        "Cannot read the recording's run index.",
    )
}

impl Index {
    pub fn run(&mut self, wanted: Option<u64>) -> ActionResult<Run> {
        Ok(self.details(wanted.unwrap_or(self.count))?.0)
    }

    pub fn details(&mut self, run: u64) -> ActionResult<(Run, RunRecord)> {
        if run == 0 || run > self.count {
            return Err(failure("not_found", "The recording has no such run."));
        }
        let (window, current) = self
            .reader
            .run_window(run, None)
            .map_err(unreadable)?;
        let start_ns = window.start_ns;
        let screens_end = if run == self.count || current.end_ns == th::gop::STILL_OPEN {
            self.archive
                .pinot(start_ns)
                .ok()
                .flatten()
                .filter(|(origin, _)| *origin == start_ns)
                .map(|(origin, a)| {
                    if current.end_ns == th::gop::STILL_OPEN {
                        origin.saturating_add(a.total_beats.saturating_mul(th::BEAT_NS))
                    } else {
                        origin.saturating_add(
                            a.total_beats.saturating_sub(1).saturating_mul(th::BEAT_NS),
                        )
                    }
                })
        } else {
            None
        };
        let (window, current) = match screens_end {
            Some(last) => self.reader.run_window(run, Some(last)).map_err(unreadable)?,
            None => (window, current),
        };
        let end = window.end_ns;
        let reference = RunRef {
            process: self.archive.process.clone(),
            run,
            start_ns,
        };
        Ok((
            Run {
                archive: self.archive.clone(),
                reference,
                end,
                running: current.end_ns == th::gop::STILL_OPEN,
            },
            current,
        ))
    }
}

impl Run {
    pub fn at_ns(&self, elapsed: u64) -> ActionResult<u64> {
        self.reference
            .start_ns
            .checked_add(elapsed)
            .filter(|&at| at <= self.end)
            .ok_or_else(|| invalid("The elapsed time is outside the recorded run."))
    }

    pub fn at_ms(&self, ms: u64) -> ActionResult<u64> {
        self.at_ns(
            ms.checked_mul(1_000_000)
                .ok_or_else(|| invalid("The elapsed time is outside the recorded run."))?,
        )
    }
}

impl Runner<'_> {
    pub(super) fn recording_archive(&self, token: &str) -> ActionResult<Archive> {
        if token.is_empty() || token.starts_with('-') || token.contains('@') {
            return Err(invalid("Select a local process record."));
        }
        let process = match ProcessRef::try_from(token.to_owned()) {
            Ok(id) => id,
            // An owner can keep the recording after removing the process
            // record. Resolve names in the Record Manager's inventory.
            Err(_) if self.config.allows("manager") => {
                if let Some(source) = self.local_processes(token) {
                    source
                        .inventory(&self.config.store_dir, self.system_allowed(), Some(token))
                        .map_err(|err| err.reply("resolve"))?
                        .pop()
                        .ok_or_else(|| crate::api::RecordFailure::NotFound.reply("resolve"))?
                        .id
                } else {
                    let item = self
                        .command(
                            &[
                                "manager".into(),
                                "--json".into(),
                                "show".into(),
                                token.into(),
                            ],
                            None,
                            "resolve",
                        )?
                        .json()?;
                    ProcessRef::try_from(item["id"].as_str().unwrap_or_default().to_owned())
                        .map_err(|_| invalid("The recording has no canonical process record ID."))?
                }
            }
            Err(_) => {
                let (id, _) = self.resolve(token)?;
                ProcessRef::try_from(id).map_err(|_| invalid("Select a local process record."))?
            }
        };
        Archive::open(self.config, process)
    }
}

impl Source for Archive {
    fn pinot(&self, at: u64) -> th::Result<Option<(u64, th::pinot::archive::PinotArchive)>> {
        let root = match open_at(&self.dir, &format!("{}.pinot", self.process.id()), true) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(th::Error::Io),
        };
        #[cfg(target_os = "linux")]
        let path = std::path::Path::new("/proc/self/fd").join(root.as_raw_fd().to_string());
        #[cfg(target_os = "macos")]
        let path = {
            let mut buf = [0 as libc::c_char; libc::PATH_MAX as usize];
            if unsafe { libc::fcntl(root.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
                return Err(th::Error::Io);
            }
            let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
            std::path::PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(
                cstr.to_bytes(),
            ))
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let path = std::path::Path::new("/dev/fd").join(root.as_raw_fd().to_string());
        th::pinot::chunks::at_time(&path, at)
    }

    fn archive(&self) -> th::Result<File> {
        self.file.try_clone().map_err(|_| th::Error::Io)
    }
}

pub(super) struct SearchSource(pub Archive, pub Arc<crate::vault::mask::SecretMasker>);
impl Source for SearchSource {
    fn pinot(&self, at: u64) -> th::Result<Option<(u64, th::pinot::archive::PinotArchive)>> {
        self.0.pinot(at)
    }
    fn archive(&self) -> th::Result<File> {
        self.0.archive()
    }
    fn searchable_text(&self, text: String) -> String {
        self.1.mask_owned(text)
    }
}
