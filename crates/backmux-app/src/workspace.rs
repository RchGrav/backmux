//! A workspace request runs on the compositor thread. The console retains
//! the pane objects and applies the same operations as keyboard input.
use backmux_core::api::{LayoutEntry, TerminalSelection};
use libc::{c_char, c_void};
use serde_json::{json, Value};
use std::ffi::{CStr, CString};
use std::{
    io,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    time::Duration,
};

#[repr(C)]
struct LayoutRow {
    name: *const c_char,
    saved_utc: *const c_char,
    panes: u32,
    processes: u32,
    startup_zone: u32,
    format_supported: bool,
}

pub fn list_layouts() -> io::Result<(Vec<LayoutEntry>, String)> {
    extern "C" {
        fn bm_layout_list(
            emit: unsafe extern "C" fn(*mut c_void, *const LayoutRow),
            context: *mut c_void,
            table: *mut *mut c_char,
        ) -> libc::c_int;
    }
    unsafe extern "C" fn collect(context: *mut c_void, row: *const LayoutRow) {
        // The scan calls synchronously. Copy both strings before the next directory entry.
        let rows = &mut *context.cast::<Vec<LayoutEntry>>();
        let row = &*row;
        rows.push(LayoutEntry {
            name: CStr::from_ptr(row.name).to_string_lossy().into_owned(),
            saved_utc: (!row.saved_utc.is_null())
                .then(|| CStr::from_ptr(row.saved_utc).to_string_lossy().into_owned()),
            panes: row.panes,
            processes: row.processes,
            startup_zone: (row.startup_zone != 0).then_some(row.startup_zone),
            format_supported: row.format_supported,
        });
    }
    let mut rows = Vec::<LayoutEntry>::new();
    let mut raw = std::ptr::null_mut();
    unsafe {
        let rc = bm_layout_list(collect, std::ptr::addr_of_mut!(rows).cast(), &mut raw);
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let table = CStr::from_ptr(raw).to_string_lossy().into_owned();
        libc::free(raw.cast());
        Ok((rows, table))
    }
}

pub fn read_layout(name: &str) -> io::Result<String> {
    extern "C" {
        fn bm_layout_read(name: *const c_char, out: *mut *mut c_char) -> libc::c_int;
    }
    let name = CString::new(name)?;
    let mut raw = std::ptr::null_mut();
    unsafe {
        let rc = bm_layout_read(name.as_ptr(), &mut raw);
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
        libc::free(raw.cast());
        Ok(text)
    }
}

#[repr(C)]
struct Change {
    action: *const c_char,
    target: *const c_char,
    other: *const c_char,
    execution: *const c_char,
    zone: i32,
    window: i32,
    from: i32,
    to: i32,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    grid: i32,
    divider: i32,
    cell: i32,
    on: bool,
}
extern "C" {
    fn bm_workspace_apply(m: *mut c_void, change: *const Change, why: *mut c_char, n: usize)
        -> i32;
    fn bm_workspace_state(m: *mut c_void) -> *mut c_char;
    fn bm_workspace_reply(m: *mut c_void, status: i32, text: *const c_char);
}

unsafe fn snapshot(m: *mut c_void, handle: &str) -> Result<Value, String> {
    let raw = bm_workspace_state(m);
    if raw.is_null() {
        return Err("Cannot capture the workspace.".into());
    }
    let decoded = serde_json::from_slice::<Value>(CStr::from_ptr(raw).to_bytes());
    libc::free(raw.cast());
    let mut state = decoded.map_err(|e| e.to_string())?;
    state["terminal"] = json!(handle);
    state["machine"] = json!("local");
    state["map"] = if state["shared"] == true {
        json!("local")
    } else {
        json!(handle)
    };
    let mut active = Value::Null;
    let mut count = [0; 9];
    for pane in state["panes"].as_array_mut().ok_or("Missing pane list.")? {
        pane["holder"] = if pane["connected"] == true {
            json!(handle)
        } else {
            Value::Null
        };
        if pane["active"] == true {
            active = pane["home"].clone()
        }
        let zone = pane["zone"]
            .as_u64()
            .filter(|z| (1..=9).contains(z))
            .ok_or("Invalid pane zone.")?;
        count[zone as usize - 1] += 1;
    }
    state["active"] = active;
    for (i, n) in count.iter().enumerate() {
        state["zones"][i]["panes"] = json!(n);
    }
    Ok(state)
}

enum Response {
    Snapshot(Value),
    AwaitZone(i32),
}

unsafe fn process(m: *mut c_void, handle: &str, req: Value) -> Result<Response, String> {
    let name = req["action"].as_str().ok_or("Missing action.")?;
    let a = &req["arguments"];
    if name == "pane.attach" {
        let attachment = serde_json::from_value::<backmux_core::api::PaneAttachment>(a.clone())
            .map_err(|_| "Invalid pane attachment.")?;
        if attachment.target.id() != a["target"] || attachment.terminal != handle {
            return Err("Invalid process or terminal handle.".into());
        }
    } else if !backmux_core::api::valid_workspace_request(name, a) {
        return Err("Invalid workspace request.".into());
    }
    if a.get("terminal").is_some_and(|t| t != handle) {
        return Err("The selected terminal has closed.".into());
    }
    let mut before = snapshot(m, handle)?;
    if name == "pane.list" {
        before["pane_attach"] = json!(true);
    }
    if name.ends_with(".list") {
        return Ok(Response::Snapshot(before));
    }
    let num = |v: &Value| v.as_i64().unwrap_or(-1) as i32;
    let window = |v: &Value| (num(&v["zone"]) - 1) * 9 + num(&v["window"]) - 1;
    let field = |key: &str| a[key].as_str().unwrap_or("");
    let mut target = field("target");
    let mut other = field("other").to_string();
    if name == "pane.move" {
        let to = &a["to"];
        other = format!(
            "{}{}z{}",
            to["window"],
            to["quad"].as_str().ok_or("Missing quad.")?,
            to["zone"]
        );
    }
    if name.starts_with("layout.") {
        target = field("name");
        if name == "layout.load" {
            if let Some((layout, machine)) = target.split_once('@') {
                if machine.is_empty() {
                    return Err("Missing machine name.".into());
                }
                target = layout;
                other = machine.into();
            }
        }
    }
    let divider = if name == "view.divider" {
        before["view"]["dividers"]
            .as_array()
            .ok_or("Missing dividers.")?
            .iter()
            .position(|d| d["divider"] == a["divider"])
            .ok_or("Unknown divider.")? as i32
    } else {
        -1
    };
    let string = |s: &str| CString::new(s).map_err(|_| "Invalid workspace argument.");
    let action = string(name)?;
    let target = string(target)?;
    let other = string(&other)?;
    let execution = string(field("execution"))?;
    let change = Change {
        execution: execution.as_ptr(),
        action: action.as_ptr(),
        target: target.as_ptr(),
        other: other.as_ptr(),
        zone: num(&a["zone"]) - 1,
        window: num(&a["window"]) - 1,
        from: window(&a["from"]),
        to: window(&a["to"]),
        left: num(&a["left"]),
        top: num(&a["top"]),
        width: num(&a["width"]),
        height: num(&a["height"]),
        grid: a["grid"].as_bool().map(i32::from).unwrap_or(-1),
        divider,
        cell: num(&a["cell"]),
        on: a["axis"] == "H" || a["on"] == true,
    };
    let mut why = [0; 4096];
    let code = bm_workspace_apply(m, &change, why.as_mut_ptr(), why.len());
    if code == 0 && name == "zone.show" && before["shared"] == true {
        return Ok(Response::AwaitZone(change.zone + 1));
    }
    let mut after = snapshot(m, handle)?;
    if name == "pane.attach" && code == -2 {
        after["ended"] = json!(true);
    }
    let homes = |s: &Value| -> Result<std::collections::BTreeMap<String, Value>, String> {
        s["panes"]
            .as_array()
            .ok_or("Missing pane list.")?
            .iter()
            .map(|p| {
                Ok((
                    p["target"]
                        .as_str()
                        .ok_or("Missing process ID.")?
                        .to_owned(),
                    p["home"].clone(),
                ))
            })
            .collect()
    };
    let old = homes(&before)?;
    let new = homes(&after)?;
    let mut changes = vec![];
    for key in old
        .keys()
        .chain(new.keys().filter(|k| !old.contains_key(*k)))
    {
        if old.get(key) != new.get(key) {
            changes.push(json!({"target":key,"from":old.get(key),"to":new.get(key)}))
        }
    }
    after["homes"] = json!(changes);
    if code != 0 {
        after["error"] = json!(CStr::from_ptr(why.as_ptr()).to_string_lossy());
    }
    Ok(Response::Snapshot(after))
}

/// # Safety
/// The compositor and terminated request remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn bm_workspace_request(
    m: *mut c_void,
    started: i64,
    request: *const c_char,
) -> i32 {
    let handle = format!("T{}-{started}", std::process::id());
    let result = serde_json::from_slice(CStr::from_ptr(request).to_bytes())
        .map_err(|e| e.to_string())
        .and_then(|req| process(m, &handle, req));
    match result {
        Ok(Response::AwaitZone(z)) => return z,
        Ok(Response::Snapshot(state)) => reply(m, Ok(state)),
        Err(error) => reply(m, Err(error)),
    }
    0
}

/// # Safety
/// The compositor borrows the request slot until this call returns.
#[no_mangle]
pub unsafe extern "C" fn bm_workspace_zone_reply(m: *mut c_void, started: i64, confirmed: bool) {
    let handle = format!("T{}-{started}", std::process::id());
    let result = snapshot(m, &handle).map(|mut state| {
        // Showing a zone does not move panes between homes.
        state["homes"] = json!([]);
        if !confirmed {
            state["error"] =
                json!("The primary terminal did not confirm this zone. Check terminal.list.");
        }
        state
    });
    reply(m, result);
}

unsafe fn reply(m: *mut c_void, result: Result<Value, String>) {
    let (status, text) = match result {
        Ok(data) => (0, data.to_string()),
        Err(e) => (-1, e),
    };
    let response = CString::new(text).unwrap_or_default();
    bm_workspace_reply(m, status, response.as_ptr());
}

extern "C" {
    fn bm_workspace_exchange(
        directory: *const c_char,
        selector: i32,
        request: *const c_char,
        timeout_ms: i32,
        wake: i32,
        context: *mut c_void,
        receive: unsafe extern "C" fn(*mut c_void, bool, *const c_char),
    ) -> i32;
}

pub fn linked_holder(dir: &Path, id: &str) -> io::Result<bool> {
    extern "C" {
        fn bm_workspace_linked(directory: *const c_char, id: *const c_char) -> bool;
    }
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    let id = CString::new(id)?;
    Ok(unsafe { bm_workspace_linked(dir.as_ptr(), id.as_ptr()) })
}

pub fn exchange(
    dir: &Path,
    selection: TerminalSelection,
    body: &Value,
    limit: Duration,
    cancel: BorrowedFd<'_>,
) -> io::Result<Vec<Value>> {
    unsafe extern "C" fn receive(context: *mut c_void, ok: bool, text: *const c_char) {
        let result = &mut *context.cast::<io::Result<Vec<Value>>>();
        let Ok(states) = result else { return };
        let bytes = CStr::from_ptr(text);
        if !ok {
            *result = Err(io::Error::other(bytes.to_string_lossy().into_owned()));
            return;
        }
        match serde_json::from_slice(bytes.to_bytes()) {
            Ok(v @ Value::Object(_)) => states.push(v),
            _ => {
                *result = Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The terminal returned an invalid snapshot.",
                ))
            }
        }
    }

    let selector = match selection {
        TerminalSelection::All => 0,
        TerminalSelection::Current => -1,
        TerminalSelection::Pid(id) => i32::try_from(id).map_err(|_| io::ErrorKind::InvalidInput)?,
    };
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    let request = CString::new(body.to_string())?;
    let mut result: io::Result<Vec<Value>> = Ok(Vec::new());
    let rc = unsafe {
        bm_workspace_exchange(
            dir.as_ptr(),
            selector,
            request.as_ptr(),
            limit.as_millis().clamp(1, i32::MAX as u128) as i32,
            cancel.as_raw_fd(),
            std::ptr::addr_of_mut!(result).cast(),
            receive,
        )
    };
    if rc != 0 && result.is_ok() {
        return Err(io::Error::from_raw_os_error(rc));
    }
    result
}
