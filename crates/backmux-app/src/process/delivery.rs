use super::*;
use backmux::api::MessageRoute;

#[repr(C)]
struct Route {
    id: [c_char; 65],
    label: [c_char; 130],
    console_from: [c_char; 130],
    operator_name: [c_char; 65],
    inbox: [c_char; 65],
    is_operator: bool,
    reply: bool,
    made: bool,
}

extern "C" {
    fn bm_message_destination(
        dir: *const c_char,
        target: *const c_char,
        inbox: *mut c_char,
    ) -> c_int;
    fn bm_message_prepare(
        dir: *const c_char,
        session: *const c_char,
        target: *const c_char,
        route: *mut Route,
    ) -> c_int;
    fn bm_message_inbox(
        dir: *const c_char,
        inbox: *const c_char,
        from: *const c_char,
        text: *const c_char,
        length: usize,
    ) -> c_int;
    fn bm_message_wire(
        from: *const c_char,
        operator: bool,
        safe: bool,
        submit: bool,
        text: *const c_char,
        length: usize,
        out: *mut *mut c_char,
        size: *mut usize,
    ) -> c_int;
}

pub(super) fn destination(dir: &Path, target: &str) -> io::Result<Option<String>> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let target = CString::new(target)?;
    let mut inbox = [0; 65];
    ok(unsafe { bm_message_destination(path.as_ptr(), target.as_ptr(), inbox.as_mut_ptr()) })?;
    let name = unsafe { CStr::from_ptr(inbox.as_ptr()) };
    Ok((!name.is_empty()).then(|| name.to_string_lossy().into_owned()))
}

pub(super) fn prepare(dir: &Path, session: Option<&str>, target: &str) -> io::Result<MessageRoute> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let session = session.map(CString::new).transpose()?;
    let target = CString::new(target)?;
    let mut out = MaybeUninit::uninit();
    ok(unsafe {
        bm_message_prepare(
            path.as_ptr(),
            session.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            target.as_ptr(),
            out.as_mut_ptr(),
        )
    })?;
    let route = unsafe { out.assume_init() };
    let field = |s: &[c_char]| {
        let value = unsafe { CStr::from_ptr(s.as_ptr()) };
        (!value.is_empty()).then(|| value.to_string_lossy().into_owned())
    };
    Ok(MessageRoute {
        from_id: field(&route.id),
        label: field(&route.label),
        console_from: field(&route.console_from),
        console_operator: route.operator_name[0] != 0,
        inbox: field(&route.inbox),
        operator: route.is_operator,
        reply: route.reply,
    })
}

pub(super) fn inbox(dir: &Path, name: &str, from: &str, text: &str) -> io::Result<()> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let name = CString::new(name)?;
    let from = CString::new(from)?;
    ok(unsafe {
        bm_message_inbox(
            path.as_ptr(),
            name.as_ptr(),
            from.as_ptr(),
            text.as_ptr().cast(),
            text.len(),
        )
    })
}

pub(super) fn wire(route: &MessageRoute, safe: bool, text: &str) -> io::Result<Vec<u8>> {
    let from = CString::new(route.console_from.as_deref().unwrap_or_default())?;
    let mut out = ptr::null_mut();
    let mut size = 0;
    ok(unsafe {
        bm_message_wire(
            from.as_ptr(),
            route.console_operator,
            safe,
            true,
            text.as_ptr().cast(),
            text.len(),
            &mut out,
            &mut size,
        )
    })?;
    unsafe {
        let bytes = std::slice::from_raw_parts(out.cast(), size).to_vec();
        libc::free(out.cast());
        Ok(bytes)
    }
}
