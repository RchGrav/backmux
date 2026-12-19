use super::*;
use backmux::api::{MessageContent, MessageSink, MessageStatus, ReceivedMessage};

#[repr(C)]
struct Row {
    id: *const c_char,
    sender: *const c_char,
    status: *const c_char,
    text: *const c_char,
    rendered: *const c_char,
    length: usize,
    rendered_length: usize,
    timestamp: i64,
    truncated: bool,
    fetched: bool,
}

extern "C" {
    fn bm_process_messages(
        snapshot: *mut c_void,
        user_dir: *const c_char,
        want: *const c_char,
        emit: unsafe extern "C" fn(*mut c_void, *const Row) -> c_int,
        context: *mut c_void,
    ) -> c_int;
}

struct Reader<'a, 'b> {
    full: bool,
    sink: &'a mut MessageSink<'b>,
}

unsafe extern "C" fn emit(context: *mut c_void, row: *const Row) -> c_int {
    let reader = &mut *context.cast::<Reader<'_, '_>>();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(row) = row.as_ref() else {
            return (reader.sink)(None);
        };
        let field = |s: *const c_char| {
            (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
        };
        let text = String::from_utf8_lossy(std::slice::from_raw_parts(row.text.cast(), row.length))
            .into_owned();
        let rendered = String::from_utf8_lossy(std::slice::from_raw_parts(
            row.rendered.cast(),
            row.rendered_length,
        ));
        let message = ReceivedMessage {
            id: field(row.id).ok_or(io::ErrorKind::InvalidData)?,
            from: field(row.sender).filter(|s| !s.is_empty()),
            timestamp: row.timestamp,
            fetched: row.fetched,
            status: match field(row.status).as_deref() {
                Some("acknowledged") => MessageStatus::Acknowledged,
                Some("failed") => MessageStatus::Failed,
                None => MessageStatus::Recorded,
                Some("queued") => MessageStatus::Queued,
                Some("sending") => MessageStatus::Sending,
                _ => return Err(io::ErrorKind::InvalidData.into()),
            },
            content: if reader.full {
                MessageContent::Full { text }
            } else {
                MessageContent::Preview {
                    preview: text,
                    truncated: row.truncated,
                }
            },
        };
        (reader.sink)(Some((message, &rendered)))
    }));
    match result {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => e.raw_os_error().unwrap_or(libc::EIO),
        Err(_) => libc::EIO,
    }
}

pub(super) fn read(
    dir: &Path,
    user_dir: &Path,
    target: &ProcessObservation,
    id: Option<&str>,
    sink: &mut MessageSink<'_>,
) -> io::Result<()> {
    let (snapshot, record) = open(dir, target.id.id(), ProcessView::Observe, observation)?;
    if record.observed.id != target.id || record.observed.store != target.store {
        return Err(io::Error::from_raw_os_error(libc::ESTALE));
    }
    let user = CString::new(user_dir.as_os_str().as_bytes())?;
    let want = id.map(CString::new).transpose()?;
    let mut reader = Reader {
        full: id.is_some(),
        sink,
    };
    ok(unsafe {
        bm_process_messages(
            snapshot.0,
            user.as_ptr(),
            want.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            emit,
            ptr::from_mut(&mut reader).cast(),
        )
    })
}
