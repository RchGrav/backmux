//! Serve the existing remote Todo client without starting a supervisor or
//! merging the remote journal. The local project remains authoritative.
use super::api::Host;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;

const HELPER: &str = include_str!("../../../../scripts/symphony_remote.py");

fn permitted(method: &str, args: &Value) -> bool {
    // Shared relays cannot authenticate an independent reviewer or human operator.
    if args.get("review_score").is_some() || args.get("unscored").is_some() {
        return false;
    }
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

fn terminal_or_merging(state: &str) -> bool {
    matches!(
        state.to_ascii_lowercase().as_str(),
        "done" | "closed" | "cancelled" | "canceled" | "duplicate" | "merging"
    )
}

fn dispatch(host: &mut Host, mut request: Value) -> Result<Value, String> {
    let args = request["args"].take();
    let method = request["name"].as_str().unwrap_or_default();
    if !args.is_object() || !permitted(method, &args) {
        return Err("This operation is unavailable through the shared Todo connection.".into());
    }
    if method == "todo.update" && args["action"].as_str() == Some("state") {
        let id = args["id"]
            .as_i64()
            .ok_or("Provide a ticket ID for state updates.")?;
        let current = host.call("todo.show", json!({"id": id}))?;
        if current["status"] != "ok" {
            return Ok(current);
        }
        let state = current["data"]["issue"]["state"].as_str().unwrap_or("");
        if terminal_or_merging(state) {
            return Err(format!(
                "Cannot transition a {state} ticket through the shared Todo connection."
            ));
        }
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

pub(super) fn run(
    mut setup_host: Host,
    mut shared_host: Host,
    args: &[String],
) -> Result<i32, String> {
    let [name] = args else {
        return Err("Usage: backmux todo share <machine>".into());
    };
    if std::env::var_os("BACKMUX_TODO_WORKSPACE").is_some() {
        return Err("Share Todo from the machine that owns the project.".into());
    }
    let project = setup_host.call("project.current", json!({}))?;
    let id = project["data"]["id"]
        .as_str()
        .ok_or("This project needs a project ID.")?;
    let machines = setup_host.call("remote.list", json!({}))?;
    drop(setup_host);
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
    let result = serve(&mut shared_host, &mut child, id);
    let _ = child.kill();
    let _ = child.wait();
    result.map(|_| 0).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_project() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let project = dir.path().join("repo");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        (dir, store, project)
    }

    #[test]
    fn shared_work_does_not_grant_operator_or_approval_access() {
        assert!(permitted("todo.show", &json!({"id":1})));
        assert!(permitted("todo.update", &json!({"action":"comment"})));
        assert!(!permitted("todo.update", &json!({"action":"comment","review_score":5})));
        assert!(!permitted("todo.update", &json!({"action":"state","state":"Rework","unscored":true})));
        assert!(!permitted("todo.review", &json!({"id":1,"review_score":5})));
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

    #[test]
    fn remote_agent_cannot_approve_proposals_or_reopen_terminal_or_merging_tickets() {
        let (_dir, store, project) = test_project();
        let mut local = Host::local_client(store.clone()).with_cwd(project.clone());
        let mut shared = Host::new(store).with_cwd(project);

        // Unapproved proposal created via issue.create cannot be enrolled/approved remotely.
        let proposal = local
            .call(
                "issue.create",
                json!({"title": "Unapproved proposal", "note": "details"}),
            )
            .unwrap();
        assert_eq!(proposal["status"], "ok", "{proposal}");
        let prop_id = proposal["data"]["issue"]["id"].as_i64().unwrap();
        let move_prop = dispatch(
            &mut shared,
            json!({
                "name": "todo.update",
                "args": {"id": prop_id, "action": "state", "state": "In Progress"}
            }),
        )
        .unwrap();
        assert_eq!(move_prop["status"], "error", "{move_prop}");
        assert_eq!(move_prop["error"]["code"], "review_required", "{move_prop}");

        // Active Todo ticket CAN transition to In Progress remotely.
        let open_ticket = local
            .call(
                "todo.create",
                json!({"title": "Open work", "note": "do it"}),
            )
            .unwrap();
        let open_id = open_ticket["data"]["issue"]["id"].as_i64().unwrap();
        let moved = dispatch(
            &mut shared,
            json!({
                "name": "todo.update",
                "args": {"id": open_id, "action": "state", "state": "In Progress"}
            }),
        )
        .unwrap();
        assert_eq!(moved["status"], "ok", "{moved}");
        assert_eq!(moved["data"]["issue"]["state"], "In Progress");

        // Terminal and Merging tickets cannot be transitioned back out remotely.
        for state in ["Done", "Closed", "Cancelled", "Merging"] {
            let ticket = local
                .call("todo.create", json!({"title": format!("Ticket {state}")}))
                .unwrap();
            let tid = ticket["data"]["issue"]["id"].as_i64().unwrap();
            let set = local
                .call(
                    "todo.update",
                    json!({"id": tid, "action": "state", "state": state}),
                )
                .unwrap();
            assert_eq!(set["status"], "ok", "{set}");
            for target in ["In Progress", "Rework"] {
                let err = dispatch(
                    &mut shared,
                    json!({
                        "name": "todo.update",
                        "args": {"id": tid, "action": "state", "state": target}
                    }),
                )
                .unwrap_err();
                assert!(
                    err.contains("Cannot transition"),
                    "expected block leaving {state} -> {target}, got: {err}"
                );
            }
        }
    }
}
