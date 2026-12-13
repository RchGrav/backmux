//! A workspace request runs on the compositor thread. The console retains
//! the pane objects and applies the same operations as keyboard input.
use libc::{c_char, c_void};
use serde_json::{json, Value};
use std::ffi::{CStr, CString};

#[repr(C)]
struct Change {
    action: *const c_char,
    target: *const c_char,
    other: *const c_char,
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

unsafe fn process(m: *mut c_void, handle: &str, req: Value) -> Result<Value, String> {
    let name = req["action"].as_str().ok_or("Missing action.")?;
    let a = &req["arguments"];
    if !backmux_core::mcp::valid_workspace_request(name, a) {
        return Err("Invalid workspace request.".into());
    }
    if a.get("terminal").is_some_and(|t| t != handle) {
        return Err("The selected terminal has closed.".into());
    }
    let before = snapshot(m, handle)?;
    if name.ends_with(".list") {
        return Ok(before);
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
    let change = Change {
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
    let mut after = snapshot(m, handle)?;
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
    Ok(after)
}

/// # Safety
/// The compositor and terminated request remain live through the reply.
#[no_mangle]
pub unsafe extern "C" fn bm_workspace_request(
    m: *mut c_void,
    started: i64,
    request: *const c_char,
) {
    let handle = format!("T{}-{started}", std::process::id());
    let result = serde_json::from_slice(CStr::from_ptr(request).to_bytes())
        .map_err(|e| e.to_string())
        .and_then(|req| process(m, &handle, req));
    let (status, text) = match result {
        Ok(data) => (0, data.to_string()),
        Err(e) => (-1, e),
    };
    let response = CString::new(text).unwrap_or_default();
    bm_workspace_reply(m, status, response.as_ptr());
}
