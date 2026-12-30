//! Terminal delivery IDs are scoped to one retained .msgs log.
//! The broker opens the current file for each append. It keeps only the ID
//! index between calls, so a restart or log replacement uses the current file.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;

const LIMIT: u32 = 1 << 24;

#[derive(Default)]
struct Ids {
    // A word records 64 consecutive IDs. A short session needs only a few
    // words, and a dense log does not need one heap entry per message.
    words: HashMap<u32, u64>,
    next: Option<u32>,
    count: u32,
}

impl Ids {
    fn reserve(&mut self, id: u32) -> bool {
        let word = self.words.entry(id / 64).or_default();
        let bit = 1 << (id % 64);
        let unused = *word & bit == 0;
        *word |= bit;
        self.count += u32::from(unused);
        self.next = Some((id + 1) % LIMIT);
        unused
    }

    fn allocate(&mut self) -> io::Result<u32> {
        if self.count == LIMIT {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        // Begin at a random ID for a new mailbox. On restart continue after
        // the last retained ID, skipping earlier entries even after wraparound.
        let mut id = self.next.unwrap_or_else(|| {
            u32::from_str_radix(&backmux::util::sys::generate_msg_id(&[]), 16).unwrap()
        });
        loop {
            let word = self.words.get(&(id / 64)).copied().unwrap_or_default();
            let offset = (word >> (id % 64)).trailing_ones();
            id = (id + offset) % LIMIT;
            if self.reserve(id) {
                return Ok(id);
            }
            id = (id + 1) % LIMIT;
        }
    }

    fn scan(&mut self, mut input: impl BufRead) -> io::Result<bool> {
        let mut prefix = Vec::with_capacity(7);
        let mut newline = true;
        while !input.fill_buf()?.is_empty() {
            prefix.clear();
            input.by_ref().take(7).read_until(b'\n', &mut prefix)?;
            if prefix.len() == 7 && prefix[6].is_ascii_whitespace() {
                if let Some(id) = std::str::from_utf8(&prefix[..6])
                    .ok()
                    .filter(|s| s.as_bytes().iter().all(u8::is_ascii_hexdigit))
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                {
                    self.reserve(id);
                }
            }
            newline = prefix.ends_with(b"\n");
            // Skip the body without decoding or keeping it in memory.
            while !newline {
                let buf = input.fill_buf()?;
                if buf.is_empty() {
                    break;
                }
                let n = buf.iter().position(|&b| b == b'\n');
                let consumed = n.map_or(buf.len(), |i| i + 1);
                input.consume(consumed);
                newline = n.is_some();
            }
        }
        Ok(newline)
    }
}

#[derive(PartialEq)]
struct Stamp(u64, u64, u64, i64, i64);

impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        Self(m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    }
}

#[derive(Default)]
pub struct TerminalHistory {
    ids: Ids,
    stamp: Option<Stamp>,
}

struct LockedFile(File);

impl Drop for LockedFile {
    fn drop(&mut self) {
        // A concurrent child spawn can retain this open-file description until
        // exec. Explicitly unlock before close so it cannot prolong our lock.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

impl TerminalHistory {
    fn append(&mut self, file: File, line: &mut [u8]) -> io::Result<()> {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut locked = LockedFile(file);
        let file = &mut locked.0;
        let meta = file.metadata()?;
        if !meta.is_file() || !line.starts_with(b"000000 ") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let stamp = Stamp::from(meta);
        if self.stamp.take() != Some(stamp) {
            // A different writer, a replaced log or a failed write invalidates
            // the cached index. A normal delivery avoids reading the log.
            self.ids = Ids::default();
            if !self.ids.scan(BufReader::new(&*file))? {
                file.write_all(b"\n")?;
            }
        }
        let id = self.ids.allocate()?;
        line[..6].copy_from_slice(format!("{id:06x}").as_bytes());
        file.write_all(line)?;
        self.stamp = file.metadata().ok().map(Stamp::from);
        Ok(())
    }
}

/// # Safety
/// The broker transfers an open read/append file at offset zero. It lends
/// the exclusive handle slot and a masked, writable row for this call only.
#[no_mangle]
pub unsafe extern "C" fn bm_terminal_message_append(
    slot: &mut *mut TerminalHistory,
    fd: libc::c_int,
    row: *mut u8,
    len: usize,
) -> libc::c_int {
    let file = File::from_raw_fd(fd);
    if slot.is_null() {
        *slot = Box::into_raw(Box::<TerminalHistory>::default());
    }
    let line = std::slice::from_raw_parts_mut(row, len);
    match (**slot).append(file, line) {
        Ok(()) => 0,
        Err(e) => e.raw_os_error().unwrap_or(libc::EIO),
    }
}

/// # Safety
/// The broker releases its handle once, after its last append.
#[no_mangle]
pub unsafe extern "C" fn bm_terminal_history_free(history: *mut TerminalHistory) {
    if !history.is_null() {
        drop(Box::from_raw(history));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    #[test]
    fn collisions_across_words_and_wraparound() {
        let mut ids = Ids::default();
        for id in 0..2049 {
            ids.reserve(id);
        }
        ids.reserve(LIMIT - 1);
        assert_eq!(ids.allocate().unwrap(), 2049);
        ids.reserve(57);
        assert_eq!(ids.allocate().unwrap(), 2050);
        ids.count = LIMIT;
        assert_eq!(
            ids.allocate().unwrap_err().raw_os_error(),
            Some(libc::ENOSPC)
        );
    }

    #[test]
    fn retained_rows_can_cross_buffers() {
        let log = b"# ignored\n000100 10 0 - 41\nx\n0000ff 11 0 - 42";
        let mut ids = Ids::default();
        assert!(!ids.scan(BufReader::with_capacity(2, &log[..])).unwrap());
        assert_eq!(ids.allocate().unwrap(), 0x101);
        assert_eq!(ids.count, 3);
    }

    #[test]
    fn unchanged_history_is_not_reread_for_each_append() {
        let path = std::env::temp_dir().join(format!("bm-terminal-ids-{}", std::process::id()));
        let mut first = File::options()
            .create_new(true)
            .append(true)
            .read(true)
            .open(&path)
            .unwrap();
        let write_only = File::options().append(true).open(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        first.write_all(b"aaaaaa 10 0 - 41\n").unwrap();
        first.rewind().unwrap();
        let mut history = TerminalHistory::default();
        let mut row = *b"000000 11 0 - 42\n";
        history.append(first, &mut row).unwrap();
        assert_eq!(&row[..6], b"aaaaab");
        // The second fd cannot be read. Only a cached allocation can succeed.
        row[..6].copy_from_slice(b"000000");
        history.append(write_only, &mut row).unwrap();
        assert_eq!(&row[..6], b"aaaaac");
    }

    #[test]
    fn append_releases_lock_while_an_inherited_descriptor_remains_open() {
        for valid_row in [true, false] {
            let path = std::env::temp_dir().join(format!(
                "bm-terminal-lock-{}-{valid_row}",
                std::process::id()
            ));
            let first = File::options()
                .create_new(true)
                .read(true)
                .append(true)
                .open(&path)
                .unwrap();
            // A duplicate retains the same open-file description, as a child
            // spawned concurrently can do before exec closes inherited fds.
            let inherited = first.try_clone().unwrap();
            let next = File::options().read(true).append(true).open(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            let mut history = TerminalHistory::default();
            let mut row = *b"000000 11 0 - 42\n";
            if !valid_row {
                row[0] = b'x';
            }
            let result = history.append(first, &mut row);
            if valid_row {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
            }
            row[..6].copy_from_slice(b"000000");
            history.append(next, &mut row).unwrap();
            drop(inherited);
        }
    }
}
