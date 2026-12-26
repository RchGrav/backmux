//! One Monty interpreter per invocation. The application retains all
//! permissions and supplies only JSON values to this worker.
mod values;

use backmux::api::script::{Frame, Snapshot, MAX_CALLS, WORKER};
use monty::{MontyRepl, ReplProgress};
use monty_types::{
    CompileOptions, MontyObject as Object, MontyUuid, NamedValues, PrintWriter, ResourceLimits,
    ResourceTracker,
};
use serde_json::Value;
use std::{
    collections::BTreeMap, io, os::unix::process::CommandExt, process::Command, time::Duration,
};

pub fn start() -> io::Result<Command> {
    let mut cmd = super::launch::start()?;
    cmd.arg0(WORKER).env_clear();
    Ok(cmd)
}

#[cfg(any(not(target_os = "macos"), test))]
const RLIMIT_AS_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(any(target_os = "linux", test))]
fn parse_statm_vsize(statm: &str, page_size: u64) -> Option<u64> {
    let pages = statm.split_whitespace().next()?.parse::<u64>().ok()?;
    pages.checked_mul(page_size)
}

#[cfg(target_os = "linux")]
fn process_vsize_bytes() -> Option<u64> {
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page_size <= 0 {
        return None;
    }
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    parse_statm_vsize(&statm, page_size as u64)
}

fn limits() -> io::Result<()> {
    // The interpreter's allocator must never impose a memory ceiling on
    // the whole compositor. Keep even compiler failures inside this process.
    #[cfg(target_os = "macos")]
    let specs = [
        (libc::RLIMIT_CORE, 0 as libc::rlim_t),
        (libc::RLIMIT_CPU, 5 as libc::rlim_t),
    ];
    #[cfg(not(target_os = "macos"))]
    let mut specs = vec![
        (libc::RLIMIT_CORE, 0 as libc::rlim_t),
        (libc::RLIMIT_CPU, 5 as libc::rlim_t),
    ];
    // Darwin arm64 XNU maps the dyld shared cache above 512 MiB of virtual
    // address space and rejects RLIMIT_AS with EINVAL. Under Linux ASan,
    // shadow memory already reserves ~20 TiB of virtual space.
    #[cfg(not(target_os = "macos"))]
    {
        #[cfg(target_os = "linux")]
        let skip_as = process_vsize_bytes().is_some_and(|v| v > RLIMIT_AS_BYTES);
        #[cfg(not(target_os = "linux"))]
        let skip_as = false;
        if !skip_as {
            specs.push((libc::RLIMIT_AS, RLIMIT_AS_BYTES as libc::rlim_t));
        }
    }
    for (resource, limit) in specs {
        let mut r = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if unsafe { libc::getrlimit(resource, &mut r) } != 0 {
            return Err(io::Error::last_os_error());
        }
        r.rlim_cur = r.rlim_cur.min(limit);
        r.rlim_max = r.rlim_cur;
        if unsafe { libc::setrlimit(resource, &r) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn bindings(inputs: Value, methods: Vec<String>) -> NamedValues {
    let mut names = NamedValues::new();
    names.push("inputs", values::python(inputs));
    let mut groups = BTreeMap::<String, Vec<_>>::new();
    for method in methods {
        let function = Object::function(&method, None);
        if let Some((namespace, name)) = method.split_once('.') {
            groups
                .entry(namespace.into())
                .or_default()
                .push((Object::string(name), function));
        } else {
            names.push(method, function);
        }
    }
    for (index, (name, members)) in groups.into_iter().enumerate() {
        let id = MontyUuid::from_random_bytes((index as u128).to_be_bytes());
        names.push(&name, Object::module(&name, id, members));
    }
    names
}

fn print(text: &mut String) -> PrintWriter<'_> {
    PrintWriter::CollectString(text, Some(64 * 1024))
}

fn interpret(mut input: impl io::Read, mut output: impl io::Write) -> Result<Frame, String> {
    let read_error = |e: io::Error| e.to_string();
    let (mut result, mut stdout, mut pause_before) = match Frame::read(&mut input)
        .map_err(read_error)?
    {
        Frame::Start {
            source,
            inputs,
            methods,
            pause_before,
        } => {
            let tracker = ResourceTracker::new(ResourceLimits {
                max_feed_duration: Some(Duration::from_secs(2)),
                max_turn_duration: Some(Duration::from_secs(2)),
                // Recorded for Monty; hard allocator enforcement requires monty-alloc.
                max_memory: Some(256 * 1024 * 1024),
                gc_interval: Some(10_000),
                max_recursion_depth: 64,
                max_suspensions: MAX_CALLS,
                ..Default::default()
            });
            let mut stdout = String::new();
            let repl = MontyRepl::new("backmux.py", tracker, CompileOptions::default());
            let result = repl.feed_start(&source, bindings(inputs, methods), print(&mut stdout));
            (result, stdout, pause_before)
        }
        Frame::Restore {
            snapshot,
            stdout,
            method,
            call_id,
        } => {
            // The parent authenticates the private snapshot before starting this worker.
            let dump = monty::Dump::load(&snapshot.decode()?).map_err(|e| e.to_string())?;
            let monty::Session::Suspended(state) = dump.state else {
                return Err("Expected a suspended script.".into());
            };
            if !matches!(&*state,ReplProgress::FunctionCall(call) if call.function_name==method && call.call_id==call_id)
            {
                return Err("The pending call does not match the checkpoint.".into());
            }
            (Ok(*state), stdout, None)
        }
        _ => return Err("Expected a script request.".into()),
    };
    loop {
        let state = result.map_err(|e| e.error.to_string())?;
        if let ReplProgress::FunctionCall(call) = &state {
            if pause_before.as_ref() == Some(&call.function_name) {
                let bytes = monty::dump(
                    "backmux.py",
                    None,
                    &[],
                    monty::SessionRef::Suspended(&state),
                )
                .map_err(|e| e.to_string())?;
                return Ok(Frame::Paused {
                    method: call.function_name.clone(),
                    args: values::arguments(&call.args)?,
                    call_id: call.call_id,
                    snapshot: Snapshot::encode(&bytes),
                    stdout,
                });
            }
        }
        match state {
            ReplProgress::Complete { value, .. } => {
                return Ok(Frame::Done {
                    value: values::result(&value)?,
                    stdout,
                })
            }
            ReplProgress::FunctionCall(call) => {
                Frame::Call {
                    method: call.function_name.clone(),
                    args: values::arguments(&call.args)?,
                }
                .send(&mut output)
                .map_err(read_error)?;
                let value = match Frame::read(&mut input).map_err(read_error)? {
                    Frame::Return(value) => value,
                    Frame::ReturnAndPauseBefore { value, method } => {
                        pause_before = Some(method);
                        value
                    }
                    _ => return Err("Expected an operation result.".into()),
                };
                result = call.resume(values::python(value), print(&mut stdout));
            }
            ReplProgress::OsCall(_) => {
                return Err("Scripts cannot call the operating system.".into())
            }
            ReplProgress::NameLookup(lookup) => {
                return Err(format!(
                    "Unknown script name '{}'. See script.catalog.",
                    lookup.name
                ))
            }
            ReplProgress::ResolveFutures(_) => {
                return Err("Unresolved script futures are unavailable.".into())
            }
        }
    }
}

pub fn worker() -> i32 {
    let mut out = io::stdout().lock();
    let result = limits()
        .map_err(|e| e.to_string())
        .and_then(|()| interpret(io::stdin().lock(), &mut out))
        .unwrap_or_else(Frame::Failed);
    i32::from(result.send(out).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_limits_apply_without_error() {
        limits().expect("worker resource limits should succeed on this OS");
    }

    #[test]
    fn parse_statm_vsize_detects_asan_shadow_space() {
        // Typical small process: 10,000 pages * 4 KiB = 40 MiB <= 512 MiB
        assert_eq!(parse_statm_vsize("10000 2000 1000 500 0 1000 0", 4096), Some(40_960_000));
        // ASan Linux x86_64 shadow space (~20 TiB)
        let asan = parse_statm_vsize("5368709120 4000 1000 500 0 1000 0", 4096).unwrap();
        assert!(asan > RLIMIT_AS_BYTES);
        assert_eq!(parse_statm_vsize("", 4096), None);
        assert_eq!(parse_statm_vsize("not-a-number 1 2", 4096), None);
        assert_eq!(parse_statm_vsize(&u64::MAX.to_string(), 4096), None);
    }
}
