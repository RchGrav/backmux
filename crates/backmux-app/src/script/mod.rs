//! One Monty interpreter per invocation. The application retains all
//! permissions and supplies only JSON values to this worker.
mod values;

use backmux::api::script::{Frame, MAX_CALLS, WORKER};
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

fn limits() -> io::Result<()> {
    // The interpreter's allocator must never impose a memory ceiling on
    // the whole compositor. Keep even compiler failures inside this process.
    for (resource, limit) in [
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_CPU, 5),
        (libc::RLIMIT_AS, 512 * 1024 * 1024),
    ] {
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
    let Frame::Start {
        source,
        inputs,
        methods,
    } = Frame::read(&mut input).map_err(read_error)?
    else {
        return Err("Expected a script request.".into());
    };
    let tracker = ResourceTracker::new(ResourceLimits {
        max_feed_duration: Some(Duration::from_secs(2)),
        max_recursion_depth: 64,
        max_suspensions: MAX_CALLS,
        ..Default::default()
    });
    let mut stdout = String::new();
    let repl = MontyRepl::new("backmux.py", tracker, CompileOptions::default());
    let mut result = repl.feed_start(&source, bindings(inputs, methods), print(&mut stdout));
    loop {
        match result.map_err(|e| e.error.to_string())? {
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
                let Frame::Return(data) = Frame::read(&mut input).map_err(read_error)? else {
                    return Err("Expected an operation result.".into());
                };
                result = call.resume(values::python(data), print(&mut stdout));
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
