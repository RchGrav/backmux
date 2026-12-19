//! ACP stores adapter responses and explicit fetches separately. Older
//! history has neither and keeps its original recorded status.
use backmux::acp::msgs_log::msgs_history_path;
use libc::c_char;
use std::{
    collections::{HashMap, HashSet},
    fs::OpenOptions,
    io::{BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};
use std::{ffi::CStr, io, os::unix::ffi::OsStrExt, path::Path, ptr};

pub struct Receipts {
    path: PathBuf,
    answers: HashMap<String, bool>,
    fetched: HashSet<(String, i64)>,
}

impl Receipts {
    fn load(path: PathBuf) -> io::Result<Self> {
        let mut states = Self {
            path,
            answers: HashMap::new(),
            fetched: HashSet::new(),
        };
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&states.path)
        {
            Ok(f) if f.metadata()?.is_file() => f,
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(states),
            Err(e) => return Err(e),
        };
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        while !reader.fill_buf()?.is_empty() {
            if !reader.fill_buf()?.starts_with(b"#") {
                reader.skip_until(b'\n')?;
                continue;
            }
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            let Ok(text) = std::str::from_utf8(&line) else {
                continue;
            };
            let mut fields = text.split_whitespace();
            match (fields.next(), fields.next()) {
                (Some("#key"), Some("-")) => {
                    if let (Some(_), Some(id), Some(result @ ("failed" | "acknowledged"))) =
                        (fields.next(), fields.next(), fields.next())
                    {
                        states
                            .answers
                            .insert(id.to_owned(), result == "acknowledged");
                    }
                }
                (Some("#fetch"), Some("-")) => {
                    if let (Some(id), Some(ts)) =
                        (fields.next(), fields.next().and_then(|s| s.parse().ok()))
                    {
                        states.fetched.insert((id.to_owned(), ts));
                    }
                }
                _ => {}
            }
        }
        Ok(states)
    }

    fn fetch(&self, id: &str, timestamp: i64) -> io::Result<()> {
        if id.len() != 6 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.write_all(format!("#fetch - {id} {timestamp}\n").as_bytes())
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_receipts_open(
    store: *const c_char,
    broker: *const c_char,
) -> *mut Receipts {
    let dir = Path::new(std::ffi::OsStr::from_bytes(
        CStr::from_ptr(store).to_bytes(),
    ));
    let Ok(name) = CStr::from_ptr(broker).to_str() else {
        return ptr::null_mut();
    };
    let Ok(path) = msgs_history_path(dir, name) else {
        return ptr::null_mut();
    };
    Receipts::load(path).map_or(ptr::null_mut(), |s| Box::into_raw(Box::new(s)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_receipts_free(states: *mut Receipts) {
    if !states.is_null() {
        drop(Box::from_raw(states));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_receipt_status(
    states: &Receipts,
    id: *const c_char,
    timestamp: i64,
    fetched: &mut bool,
) -> *const c_char {
    let id = CStr::from_ptr(id).to_string_lossy();
    *fetched = states.fetched.contains(&(id.to_string(), timestamp));
    match states.answers.get(id.as_ref()) {
        Some(true) => c"acknowledged".as_ptr(),
        Some(false) => c"failed".as_ptr(),
        None => ptr::null(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_receipt_fetch(
    states: &Receipts,
    id: *const c_char,
    timestamp: i64,
) -> bool {
    states
        .fetch(&CStr::from_ptr(id).to_string_lossy(), timestamp)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_replies_do_not_imply_retrieval() {
        let path = std::env::temp_dir().join(format!("bm-receipt-{}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"01abcd 1 0 a 02\n#key - key 01abcd acknowledged\n#key - old abcd99\n#key - bad 123456 failed\n").unwrap();
        let states = Receipts::load(path.clone()).unwrap();
        assert!(states.answers["01abcd"]);
        assert!(!states.answers["123456"]);
        assert!(!states.answers.contains_key("abcd99"));
        assert!(states.fetched.is_empty());
        states.fetch("01abcd", 1).unwrap();
        let states = Receipts::load(path.clone()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(states.fetched.contains(&("01abcd".into(), 1)));
        assert!(!states.fetched.contains(&("01abcd".into(), 2)));
    }
}
