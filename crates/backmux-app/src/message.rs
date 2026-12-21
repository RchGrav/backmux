//! Parse the explicit recipient-list form before single-target remote routing.
#[cfg(feature = "api-core")]
use backmux::api::Config;
#[cfg(feature = "api-core")]
use serde_json::json;
#[cfg(feature = "api-core")]
use std::io::Read;
use libc::{c_char, c_int};
use std::ffi::CStr;

#[cfg(feature = "api-core")]
fn send(args: &[&str]) -> Result<bool, String> {
    let mut args = args.iter().copied();
    let mut fields = json!({});
    let mut words = Vec::new();
    let mut stdin = false;
    let mut config = Config {
        backmux_bin: std::env::current_exe()
            .map_err(|e| e.to_string())?
            .into_os_string()
            .into_string()
            .map_err(|_| "Cannot encode the executable path.")?,
        ..Config::default()
    };
    while let Some(arg) = args.next() {
        match arg {
            "--" => {
                words.extend(args);
                break;
            }
            "--stdin" => stdin = true,
            "--as" | "--to" | "--cc" | "--channel" => {
                let value = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with('-'))
                    .ok_or_else(|| format!("{arg} requires a value."))?;
                if arg == "--as" {
                    if value == "default" || config.session_id != "default" {
                        return Err("Specify one sender pane by ID or name.".into());
                    }
                    config.session_id = value.to_owned();
                    continue;
                }
                let key = if arg == "--to" { "targets" } else { &arg[2..] };
                if fields.get(key).is_some() {
                    return Err(format!("Specify {arg} once."));
                }
                fields[key] = if key == "channel" {
                    json!(value)
                } else {
                    json!(value.split(',').collect::<Vec<_>>())
                };
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Unsupported option {flag} with --to."))
            }
            word => words.push(word),
        }
    }
    let mut input = String::new();
    if stdin {
        std::io::stdin()
            .take(65537)
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        if input.len() > 65536 {
            return Err("Standard input exceeds 65,536 bytes.".into());
        }
        words.push(input.trim_end_matches(['\r', '\n']));
    }
    fields["text"] = json!(words.join(" "));
    let reply = config.send_addressed(&fields).map_err(|e| e.to_string())?;
    println!("{}", reply.body["data"]);
    Ok(reply.body["status"] == "ok")
}

#[cfg(not(feature = "api-core"))]
fn send(_args: &[&str]) -> Result<bool, String> {
    Err("Multi-recipient addressing (--to) is not enabled in this slim build.".into())
}

#[no_mangle]
pub unsafe extern "C" fn bm_msg_many(argc: c_int, argv: *const *const c_char) -> c_int {
    let args = std::slice::from_raw_parts(argv, argc as usize)
        .iter()
        .map(|arg| CStr::from_ptr(*arg).to_str().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>();
    match args.and_then(|v| send(&v)) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("backmux: {error}");
            2
        }
    }
}
