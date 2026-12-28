//! Serve the existing remote Todo client without starting a supervisor or
//! merging the remote journal. The local project remains authoritative.
use super::api::Host;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;

const HELPER: &str = include_str!("../../../../scripts/symphony_remote.py");

fn permitted(method: &str, args: &Value) -> bool {
    match method {
        "todo.list" | "todo.show" | "todo.status" => true,
        "todo.update" => match args["action"].as_str() {
            Some("comment" | "assign") => true,
            Some("state") => matches!(
                args["state"].as_str(),
                Some(
                    "In Progress"
                        | "Agent Review"
                        | "Human Review"
                        | "Supervisor Review"
                        | "Rework"
                )
            ),
            _ => false,
        },
        _ => false,
    }
}

fn dispatch(host: &mut Host, mut request: Value) -> Result<Value, String> {
    let args = request["args"].take();
    let method = request["name"].as_str().unwrap_or_default();
    if !args.is_object() || !permitted(method, &args) {
        return Err("This operation is unavailable through the shared Todo connection.".into());
    }
    host.call(method, args)
}

fn serve(host: &mut Host, child: &mut std::process::Child, id: &str) -> std::io::Result<()> {
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    writeln!(input, "{}", json!({"op":"share","project":id}))?;
    let mut ready = false;
    loop {
        let mut line = String::new();
        // Match the remote worker's one MiB request limit.
        output.by_ref().take(1024 * 1024).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(std::io::Error::other("The remote Todo connection closed."));
        }
        let request: Value = serde_json::from_str(&line)?;
        if !ready {
            if !request["address"].is_string() {
                return Err(std::io::Error::other("Remote Todo listener did not start."));
            }
            println!("BACKMUX_TODO_WORKSPACE=$HOME/.local/state/backmux/todo-links/{id}");
            ready = true;
            continue;
        }
        let reply = dispatch(host, request)
            .unwrap_or_else(|message| json!({"status":"error","error":{"message":message}}));
        writeln!(input, "{reply}")?;
    }
}

pub(super) fn run(mut host: Host, args: &[String]) -> Result<i32, String> {
    let [name] = args else {
        return Err("Usage: backmux todo share <machine>".into());
    };
    if std::env::var_os("BACKMUX_TODO_WORKSPACE").is_some() {
        return Err("Share Todo from the machine that owns the project.".into());
    }
    let project = host.call("project.current", json!({}))?;
    let id = project["data"]["id"]
        .as_str()
        .ok_or("This project needs a project ID.")?;
    let machines = host.call("remote.list", json!({}))?;
    let machine = machines["data"]["machines"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["machine"] == name.as_str() && row["link_enabled"] == true)
        })
        .ok_or("Choose a linked machine from backmux remote ls.")?;
    let argv = shlex::split(machine["command"].as_str().unwrap_or_default()).unwrap_or_default();
    let [program, destination] = argv.as_slice() else {
        return Err("Expected a saved ssh HOST connection.".into());
    };
    if program != "ssh" {
        return Err("Expected a saved ssh HOST connection.".into());
    }
    let mut child = crate::util::sys::build_ssh_command(
        destination,
        &["python3".into(), "-u".into(), "-c".into(), HELPER.into()],
        None,
    )?
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .map_err(|e| e.to_string())?;
    let result = serve(&mut host, &mut child, id);
    let _ = child.kill();
    let _ = child.wait();
    result.map(|_| 0).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_work_does_not_grant_operator_or_approval_access() {
        assert!(permitted("todo.show", &json!({"id":1})));
        assert!(permitted("todo.update", &json!({"action":"comment"})));
        assert!(!permitted(
            "todo.update",
            &json!({"action":"state","state":"Merging"})
        ));
        for method in [
            "todo.run",
            "todo.master",
            "todo.sync",
            "process.launch",
            "todo.import",
        ] {
            assert!(!permitted(method, &json!({})));
        }
    }
}
