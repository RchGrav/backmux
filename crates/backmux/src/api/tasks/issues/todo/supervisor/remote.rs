//! The orchestrator owns all ticket mutations. A remote worker gets a
//! per-attempt Unix socket backed by a reconnecting shim stream.
use super::*;
use crate::acp::transport::{build_ssh_command, remote_stream};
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
    relay: Option<Connection>,
}
impl Remote {
    pub fn prepare(
        c: &Context,
        claim: &mut Claim,
        flow: &workflow::Flow,
        host: &str,
    ) -> Result<(Self, bool)> {
        let raw = &flow.remote_root;
        let old:Option<(String,String,String)>=open(c.path,false)?.db.query_row(
            "SELECT path,identity,status FROM todo_remote WHERE issue=? AND host=? AND root=? AND status!='removed'",
            params![claim.id,host,raw],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(failure)?;
        let mut key = json!({"root":raw,"id":claim.id,"op":"prepare","scope":c.project.scope});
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
                relay: None,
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
    pub fn remove(&self, c: &Context) -> Result<()> {
        let mut req = self.key.clone();
        req["op"] = json!("remove");
        execute(&self.host, req)?;
        self.mark(c, "removed")
    }
    pub fn serve(&mut self, c: &Context, run: i64, cfg: Config) -> Result<()> {
        let mut req = self.key.clone();
        req["op"] = json!("serve");
        let watch = skills::land_watch(&c.skills);
        for root in c.skills["roots"].as_array().unwrap() {
            for skill in c.skills["skills"].as_array().unwrap() {
                for (file, text) in skills::files(skill, &watch) {
                    let name = format!(
                        "{}/{}/{}",
                        root.as_str().unwrap(),
                        skill["name"].as_str().unwrap(),
                        file
                    );
                    req["files"][name] = json!(text);
                }
            }
        }
        let (mut link, mut output, _) = connect(&self.host, req)?;
        let mut input = link.child.stdin.take().unwrap();
        let db = c.path.to_owned();
        let mut local = Host::open(cfg).map_err(error)?;
        std::thread::Builder::new().name("todo-tracker".into()).spawn(move||{
            loop{
                let mut line=String::new();
                if !matches!(output.by_ref().take(LIMIT).read_line(&mut line),Ok(n) if n>0 && line.ends_with('\n')){break;}
                let Ok(request)=serde_json::from_str::<Value>(&line) else{break};
                let reply=relay(&mut local,&db,run,request).unwrap_or_else(|e|e);
                if writeln!(input,"{}",reply.body).is_err(){break;}
            }
            local.close();
        }).map_err(error)?;
        self.relay = Some(link);
        Ok(())
    }
}
fn relay(host: &mut Host, db: &Path, run: i64, mut request: Value) -> Result<Reply> {
    let name = request["name"].as_str().unwrap_or_default().to_owned();
    if !matches!(
        name.as_str(),
        "todo.create"
            | "todo.update"
            | "todo.list"
            | "todo.show"
            | "todo.status"
            | "todo.asset"
            | "todo.upload"
    ) {
        return Err(invalid("Use a tracker operation on this worker."));
    }
    let args = &mut request["args"];
    host.config.validate(&name, args).map_err(error)?;
    if matches!(name.as_str(), "todo.create" | "todo.update") {
        let mut reply = Runner::new(&host.config, Some(&host.masker)).todo_mutation(
            db,
            &name,
            args,
            Some(run),
        )?;
        mask_json_value(&mut reply, &host.masker);
        return Ok(Reply::ok(reply));
    }
    host.call(&name, args.take(), Some(false)).map_err(error)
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
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?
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
        let remote = Remote {
            host,
            key,
            relay: None,
        };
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
