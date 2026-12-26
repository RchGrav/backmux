//! Record Manager resolves a twelve-digit media ID using `<id>.runs` and
//! `<id>.pinot` (PNCH007 chunk directory).

use backmux::th::{calls::Calls, gop::TRANSPORT_PTY, io::FileStorage, lifetimes::Runs};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(super) struct Archive {
    writer: Runs<FileStorage>,
}

fn private() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    o
}

pub(super) fn allocate(base: &Path, now: u64) -> io::Result<PathBuf> {
    let dir = if base.join("records").is_dir() {
        base.join("logs")
    } else {
        base.to_owned()
    };
    fs::create_dir_all(&dir)?;
    let mut bytes = [0; 6];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let path = dir.join(format!("{id}.pinot"));
    let mut metadata = private()
        .create_new(true)
        .open(path.with_extension("history"))?;
    let name = format!("compositor_{}", std::process::id());
    writeln!(
        metadata,
        "{}",
        serde_json::json!({
            "name": name,
            "created_ns": now,
            "recording_protected": false,
            "log_protected": false
        })
    )?;
    private()
        .create_new(true)
        .open(path.with_extension("runs"))?;
    Ok(path)
}

impl Archive {
    pub(super) fn open(path: &Path, start: u64) -> Result<Self, String> {
        let file = private()
            .open(path.with_extension("runs"))
            .map_err(|e| e.to_string())?;
        let mut writer = Runs::open(FileStorage::new(file)).map_err(|e| format!("{e:?}"))?;
        writer
            .begin_run(start, TRANSPORT_PTY, b"backmux")
            .map_err(|e| format!("compositor index: {e:?}"))?;
        Ok(Self { writer })
    }

    pub(super) fn finish(mut self, now: u64) {
        let _ = self.writer.end_run(now, 1, 0);
    }
}
