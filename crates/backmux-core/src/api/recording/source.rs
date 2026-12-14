//! Open only recording files under the configured local store. The recording
//! worker reads from its own descriptors, including the two live sidecars.
use super::{failure, invalid, ActionResult};
use crate::acp::policy::{PermissionDecision, ToolKind};
use crate::api::{bridge_guard::allowed_ids, native::Runner, Config, ProcessRef, RunRef};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    sync::Arc,
};
use th::{gop::RunRecord, io::FileStorage, reader::Reader, rec::file::Recording, search::Source};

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

pub(super) fn permitted(config: &Config, id: &ProcessRef) -> ActionResult<()> {
    let caller = &config.caller_sandbox;
    if caller.sandboxed && !caller.operator {
        let ids = allowed_ids(&config.backmux_bin, &config.session_id, caller).map_err(|_| {
            failure(
                "access_denied",
                "Cannot confirm access to this process record.",
            )
        })?;
        if !ids.iter().any(|s| s == id.id()) {
            return Err(failure(
                "access_denied",
                "Select your own process record or a record you delegated.",
            ));
        }
    }
    authorize(config)
}

pub(super) fn authorize(config: &Config) -> ActionResult<()> {
    if let Some(policy) = &config.caller_sandbox.live_policy {
        let p = policy.lock().unwrap_or_else(|e| e.into_inner());
        if [ToolKind::Read, ToolKind::Search]
            .iter()
            .any(|k| p.evaluate(*k) != PermissionDecision::Allow)
        {
            return Err(failure(
                "access_denied",
                "The current policy does not allow reading and searching recordings.",
            ));
        }
    }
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
            let name = format!("{}.thst", process.id());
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

    fn moves(&self, suffix: &str) -> io::Result<File> {
        open_at(
            &self.dir,
            &format!("{}.th5{suffix}", self.process.id()),
            false,
        )
    }

    fn sidecar(&self, suffix: &str) -> th::Result<Option<Vec<u8>>> {
        let file = match self.moves(suffix) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(th::Error::Io),
        };
        let mut bytes = vec![];
        file.take(th::record::MAX_PAYLOAD + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| th::Error::Io)?;
        if bytes.len() as u64 > th::record::MAX_PAYLOAD {
            return Err(th::Error::InvalidArg);
        }
        Ok(Some(bytes))
    }

    pub fn reader(&self) -> ActionResult<Reader<FileStorage>> {
        self.archive()
            .and_then(|f| Reader::open(FileStorage::new(f)))
            .map_err(|_| {
                failure(
                    "recording_unavailable",
                    "The recording has no readable commit.",
                )
            })
    }

    pub fn run(self, wanted: Option<u64>) -> ActionResult<Run> {
        self.index()?.run(wanted)
    }

    pub fn index(self) -> ActionResult<Index> {
        let reader = self.reader()?;
        let count = reader.committed_run_count().map_err(unreadable)?;
        let screens = self.screens().ok();
        Ok(Index {
            archive: self,
            reader,
            screens,
            count,
        })
    }
}

// These descriptors and the committed range belong to the same lookup.
// Frame reads never reopen a recording by name.
pub(super) struct Index {
    archive: Archive,
    pub reader: Reader<FileStorage>,
    pub screens: Option<Recording>,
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
        let screens_end = if run == self.count {
            self.screens
                .as_mut()
                .map(|rec| rec.end_ns())
                .transpose()
                .map_err(unreadable)?
        } else {
            None
        };
        let (window, current) = self
            .reader
            .run_window(run, screens_end)
            .map_err(unreadable)?;
        let (start_ns, end) = (window.start_ns, window.end_ns);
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
            Err(_) => {
                let (id, _) = self.resolve(token)?;
                ProcessRef::try_from(id).map_err(|_| invalid("Select a local process record."))?
            }
        };
        Archive::open(self.config, process)
    }
}

impl Source for Archive {
    fn archive(&self) -> th::Result<File> {
        self.file.try_clone().map_err(|_| th::Error::Io)
    }
    fn screens(&self) -> th::Result<Recording> {
        let file = self.moves("").map_err(|_| th::Error::Io)?;
        Recording::from_file(
            file,
            self.sidecar(".closing")?.as_deref(),
            self.sidecar(".tail")?.as_deref(),
        )
    }
}

pub(super) struct SearchSource(pub Archive, pub Arc<crate::vault::mask::SecretMasker>);
impl Source for SearchSource {
    fn archive(&self) -> th::Result<File> {
        self.0.archive()
    }
    fn screens(&self) -> th::Result<Recording> {
        self.0.screens()
    }
    fn searchable_text(&self, text: String) -> String {
        self.1.mask_owned(text)
    }
}
