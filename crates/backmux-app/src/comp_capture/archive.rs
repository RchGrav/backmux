//! The Record Manager resolves a twelve-digit media ID and uses .thst for
//! run boundaries. The actual frames stay in the original libth .th5 stream.
use backmux_core::th::{
    gop::TRANSPORT_PTY,
    io::FileStorage,
    state::State,
    writer::{Writer, WriterConfig},
    SECOND_NS,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(super) struct Archive {
    writer: Writer<FileStorage>,
    published: u64,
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
    let dir = if base.join("runs").is_dir() {
        base.join("logs")
    } else {
        base.to_owned()
    };
    fs::create_dir_all(&dir)?;
    let mut bytes = [0; 6];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let path = dir.join(format!("{id}.th5"));
    let mut metadata = private()
        .create_new(true)
        .open(path.with_extension("history"))?;
    let name = format!("compositor_{}", std::process::id());
    writeln!(
        metadata,
        "{}",
        serde_json::json!({"name":name,"created_ns":now,"recording_protected":true,"log_protected":true})
    )?;
    private()
        .create_new(true)
        .open(path.with_extension("thst"))?;
    Ok(path)
}

impl Archive {
    pub(super) fn open(path: &Path, start: u64, rows: u16, cols: u16) -> Result<Self, String> {
        let file = private()
            .open(path.with_extension("thst"))
            .map_err(|e| e.to_string())?;
        let mut writer = Writer::open(FileStorage::new(file), WriterConfig::default())
            .map_err(|e| format!("{e:?}"))?;
        writer
            .begin_run(start, TRANSPORT_PTY, b"backmux")
            .and_then(|_| {
                writer.begin_spatial_span(start, State::new(cols.into(), rows.into())?)?;
                writer.commit()
            })
            .map_err(|e| format!("compositor index: {e:?}"))?;
        Ok(Self {
            writer,
            published: start,
        })
    }
    pub(super) fn publish(&mut self, now: u64) {
        if now.saturating_sub(self.published) >= SECOND_NS
            && self.writer.publish_idle_time(now).is_ok()
        {
            self.published = now;
        }
    }
    pub(super) fn finish(mut self, now: u64) {
        let _ = self
            .writer
            .end_span(now)
            .and_then(|_| self.writer.end_run(now, 1, 0));
    }
}
