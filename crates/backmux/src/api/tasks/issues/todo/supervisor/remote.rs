//! The orchestrator owns all ticket mutations. A remote worker gets a
//! per-attempt Unix socket backed by a reconnecting shim stream.
use super::*;
use crate::util::sys::{build_ssh_command, remote_stream};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::{Child, ChildStdout, Command, Stdio},
};

const HELPER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/symphony_remote.py"
));
const LIMIT: u64 = 1024 * 1024;

pub(in super::super) fn forward(root: &str, name: &str, args: &Value) -> Result<Reply> {
    let path = Path::new(root).join(".agents/skills/backmux-todo/.relay");
    let socket = std::fs::read_to_string(path).map_err(error)?;
    let mut stream = UnixStream::connect(socket).map_err(error)?;
    // Once submitted, the operation may already be committed. Wait for its
    // reply across reconnects instead of inviting a duplicate mutation.
    writeln!(stream, "{}", json!({"name":name,"args":args})).map_err(error)?;
    let body: Value = serde_json::from_reader(stream.take(8 * LIMIT)).map_err(error)?;
    let ok = body["status"] == "ok";
    let reply = Reply { body, image: None };
    if ok {
        Ok(reply)
    } else {
        Err(reply)
    }
}

struct Connection {
    child: Child,
    stream: bool,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.child.stdin.take();
        if self.stream {
            // Ask the relay to end the holder's child and drain the exit ACK.
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM);
            }
        } else {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
fn connect(host: &str, input: Value) -> Result<(Connection, BufReader<ChildStdout>, Value)> {
    let argv = ["python3".into(), "-u".into(), "-c".into(), HELPER.into()];
    let stream = input["op"] == "serve";
    let mut command = if stream {
        remote_stream(host, &argv)
    } else {
        build_ssh_command(host, &argv, None)
    }
    .map_err(error)?;
    let mut link = Connection {
        child: command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(error)?,
        stream,
    };
    // A transport may block before reading its request or returning the
    // header. Keep the child here so a deadline drops and reaps it.
    let mut writer = link.child.stdin.take().unwrap();
    let mut reader = BufReader::new(link.child.stdout.take().unwrap());
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("todo-ssh-handshake".into())
        .spawn(move || {
            let start = || -> std::io::Result<_> {
                writeln!(writer, "{input}")?;
                let mut line = String::new();
                reader.by_ref().take(LIMIT).read_line(&mut line)?;
                Ok((writer, reader, line))
            };
            let _ = tx.send(start());
        })
        .map_err(error)?;
    let (writer, output, line) = rx
        .recv_timeout(Duration::from_secs(60))
        .map_err(|e| error(format!("Workspace handshake on {host}: {e}")))?
        .map_err(error)?;
    link.child.stdin = Some(writer);
    let data = serde_json::from_str(&line)
        .map_err(|_| error(format!("Cannot initialize workspace on {host}.")))?;
    Ok((link, output, data))
}
fn execute(host: &str, request: Value) -> Result<Value> {
    // The helper acknowledges only after the operation has completed.
    let (_child, _, data) = connect(host, request)?;
    Ok(data)
}

pub(super) struct Remote {
    pub host: String,
    key: Value,
}
impl Remote {
    pub fn prepare(
        c: &Context,
        claim: &mut Claim,
        flow: &workflow::Flow,
        host: &str,
    ) -> Result<(Self, bool)> {
        let raw = claim.plan["remote_root"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&flow.remote_root)
            .to_owned();
        let remote_repo = claim.plan["remote_repo"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let old:Option<(String,String,String)>=open(c.path,false)?.db.query_row(
            "SELECT path,identity,status FROM todo_remote WHERE issue=? AND host=? AND root=? AND status!='removed'",
            params![claim.id,host,&raw],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(failure)?;
        let mut key = json!({"root":&raw,"id":claim.id,"op":"prepare","scope":c.project.scope});
        if let Some(repo) = &remote_repo {
            key["remote_repo"] = json!(repo);
        }
        if let Some((path, identity, status)) = old {
            key["identity"] = json!(identity);
            key["path"] = json!(path);
            if status == "preparing" {
                key["op"] = json!("remove");
                execute(host, key.clone())?;
                key["op"] = json!("prepare");
            }
        }
        let result = execute(host, key.clone())?;
        let created = result["created"] == true;
        let path = result["path"]
            .as_str()
            .filter(|p| Path::new(p).is_absolute())
            .ok_or_else(|| error("Missing remote path."))?;
        claim.workspace = path.into();
        claim.plan["cwd"] = json!(path);
        key["path"] = json!(path);
        key["identity"] = result["identity"].clone();
        let j = open(c.path, false)?;
        j.db.execute("INSERT OR REPLACE INTO todo_remote(issue,host,root,path,identity,status) VALUES(?,?,?,?,?,?)",
            params![claim.id,host,raw,path,key["identity"].as_str(),if created{"preparing"}else{"active"}]).map_err(failure)?;
        j.db.execute(
            "UPDATE todo_runs SET workspace=? WHERE run=?",
            params![path, claim.run],
        )
        .map_err(failure)?;
        Ok((
            Self {
                host: host.into(),
                key,
            },
            created,
        ))
    }
    pub fn mark(&self, c: &Context, status: &str) -> Result<()> {
        open(c.path, false)?
            .db
            .execute(
                "UPDATE todo_remote SET status=? WHERE host=? AND path=? AND identity=?",
                params![
                    status,
                    self.host,
                    self.key["path"].as_str(),
                    self.key["identity"].as_str()
                ],
            )
            .map_err(failure)?;
        Ok(())
    }
    pub fn stage_files(
        &self,
        files: &std::collections::BTreeMap<String, String>,
        remove: &[&str],
    ) -> Result<()> {
        let mut req = self.key.clone();
        req["op"] = json!("stage");
        req["files"] = json!(files);
        req["remove"] = json!(remove);
        execute(&self.host, req)?;
        Ok(())
    }
    pub fn read_file(&self, rel_path: &str) -> Result<Option<String>> {
        let mut req = self.key.clone();
        req["op"] = json!("read_file");
        req["file"] = json!(rel_path);
        let data = execute(&self.host, req)?;
        if data["exists"] == true {
            Ok(data["content"].as_str().map(str::to_owned))
        } else {
            Ok(None)
        }
    }
    pub fn remove(&self, c: &Context) -> Result<()> {
        let mut req = self.key.clone();
        req["op"] = json!("remove");
        execute(&self.host, req)?;
        self.mark(c, "removed")
    }
}

pub(super) fn hook(host: &str, path: &Path, id: i64, script: &str, root: &Path) -> Result<Value> {
    let source = Command::new("git")
        .current_dir(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()
        .filter(|r| r.status.success())
        .and_then(|r| String::from_utf8(r.stdout).ok())
        .unwrap_or_default();
    let source = source.trim();
    let source = if source.split_once("://").is_some_and(|(scheme, addr)| {
        let authority = addr.split('/').next().unwrap_or_default();
        authority.contains('@')
            && (scheme != "ssh"
                || authority
                    .split('@')
                    .next()
                    .unwrap_or_default()
                    .contains(':'))
    }) {
        ""
    } else {
        source
    };
    let ssh = build_ssh_command(
        host,
        &[
            "env".into(),
            format!("BACKMUX_TODO_ID={id}"),
            "BACKMUX_TODO_ROLE=implementation".into(),
            format!("BACKMUX_PROJECT_ROOT={}", root.display()),
            format!("BACKMUX_PROJECT_ORIGIN={source}"),
            "/bin/sh".into(),
            "-lc".into(),
            script.into(),
        ],
        path.to_str(),
    )
    .map_err(error)?;
    let argv = std::iter::once(ssh.get_program())
        .chain(ssh.get_args())
        .map(|x| x.to_string_lossy())
        .collect::<Vec<_>>();
    Ok(json!({"mode":"job","argv":argv,"cwd":root}))
}

pub(super) fn native_launch_plan(
    host: &str,
    remote_cwd: &Path,
    env_map: &serde_json::Map<String, Value>,
    remote_argv: &[String],
    local_root: &Path,
    name: &str,
) -> Result<Value> {
    let mut full_argv: Vec<String> = Vec::with_capacity(1 + env_map.len() + remote_argv.len());
    full_argv.push("env".into());
    for (k, v) in env_map {
        if let Some(s) = v.as_str() {
            full_argv.push(format!("{k}={s}"));
        }
    }
    full_argv.extend(remote_argv.iter().cloned());
    let ssh = build_ssh_command(host, &full_argv, remote_cwd.to_str()).map_err(error)?;
    let ssh_argv = std::iter::once(ssh.get_program())
        .chain(ssh.get_args())
        .map(|x| x.to_string_lossy())
        .collect::<Vec<_>>();
    Ok(json!({
        "mode": "pty",
        "argv": ssh_argv,
        "name": name,
        "cwd": local_root,
        "cols": 120,
        "rows": 40,
    }))
}

pub(super) fn discover(c: &Context, host: &str, root: &str, ids: &[i64]) -> Result<()> {
    let found = execute(
        host,
        json!({"op":"discover","root":root,"ids":ids,"scope":c.project.scope}),
    )?;
    let j = open(c.path, false)?;
    for row in found
        .as_array()
        .ok_or_else(|| error("Invalid remote workspace list."))?
    {
        let id = row["id"]
            .as_i64()
            .filter(|id| ids.contains(id))
            .ok_or_else(|| error("Invalid remote ticket."))?;
        j.db.execute("INSERT OR IGNORE INTO todo_remote(issue,host,root,path,identity,status) VALUES(?,?,?,?,?,'active')",
            params![id,host,root,row["path"].as_str(),row["identity"].as_str()]).map_err(failure)?;
    }
    Ok(())
}
pub(super) fn sweep(c: &Context, cfg: &Config, flow: &workflow::Flow) -> Result<()> {
    let entries = {
        let j = open(c.path, false)?;
        let mut q=j.db.prepare("SELECT w.issue,w.host,w.root,w.path,w.identity,i.state FROM todo_remote w JOIN issues i ON w.issue=i.id
         WHERE w.status IN ('active','preparing') AND NOT EXISTS(SELECT 1 FROM todo_runs r WHERE r.issue=w.issue AND r.status='running')").map_err(failure)?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(failure)?;
        let mut entries = Vec::new();
        for row in rows {
            let item = row.map_err(failure)?;
            if flow.tracker.in_scope(&j, item.0)? {
                entries.push(item);
            }
        }
        entries
    };
    for (id, host, root, path, identity, state) in entries {
        if !flow.tracker.terminal(&state) {
            continue;
        }
        let key = json!({"op":"check","root":root,"id":id,"path":path,"identity":identity,"scope":c.project.scope});
        if let Err(e) = execute(&host, key.clone()) {
            log_issue(c, id, 0, Some(&host), "verify workspace", &e);
            continue;
        }
        let remote = Remote { host, key };
        remote.mark(c, "removing")?;
        if let Some(script) = &flow.hooks.before_remove {
            if let Err(e) = lifecycle(
                cfg,
                &c.project.root,
                c.path,
                Path::new(&path),
                id,
                "before_remove",
                script,
                flow.hooks.timeout_ms,
                Some(&remote.host),
            ) {
                log_issue(c, id, 0, Some(&remote.host), "before_remove", &e);
            }
        }
        if open(c.path, false)?.summary(id)?["state"] == state {
            remote.remove(c)?;
        } else {
            remote.mark(c, "active")?;
        }
    }
    Ok(())
}
