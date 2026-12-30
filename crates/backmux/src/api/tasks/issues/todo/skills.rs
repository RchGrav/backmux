//! Run the shipped adaptation in the normal Monty worker with no grants.
//! Use directory descriptors throughout so a checkout cannot redirect writes.
use super::*;
use rustix::fs::{mkdirat, openat, Mode, OFlags, CWD};
use std::{
    fs::File,
    io::{self, Read, Write},
};

macro_rules! bundled {
    ($name:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $name))
    };
}
macro_rules! sources {
    ($($key:literal),+) => {{
        let mut map=json!({});
        $(map[$key]=json!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../third_party/symphony/.codex/skills/",$key,"/SKILL.md")));)+
        map
    }};
}

pub(super) fn plan(r: &Runner<'_>, x: &Value) -> Result<Value> {
    let branch = Project::integration_branch(&project(r)?.root).map_err(invalid)?;
    let sources = sources!("commit", "debug", "land", "linear", "pull", "push", "release");
    let args = json!({
        "source":bundled!("scripts/symphony_skills.py"),
        "inputs":{"skills":sources,"integration_branch":branch,"extra":x["skills_dir"]},"allow":[]
    });
    r.config
        .validate("script.run", &args)
        .map_err(|_| invalid("Monty scripting is unavailable."))?;
    let mut reply = r.script("script.run", &args)?;
    if reply.body["status"] != "ok" {
        return Err(reply);
    }
    let mut data = reply.body["data"]["value"].take();
    let bad = || invalid("Check the bundled Backmux Todo skill mapping.");
    let roots = data["roots"].as_array().ok_or_else(bad)?;
    for root in roots {
        let prefix = root
            .as_str()
            .and_then(|s| s.strip_suffix("/skills"))
            .and_then(|s| s.strip_prefix('.'))
            .unwrap_or("");
        if prefix.is_empty()
            || prefix.eq_ignore_ascii_case("git")
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(invalid(
                "Use a project skill directory such as .example/skills.",
            ));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for skill in data["skills"].as_array().ok_or_else(bad)? {
        let source = skill["source"].as_str().ok_or_else(bad)?;
        let key = if source == "linear" { "todo" } else { source };
        let name = format!("backmux-{key}");
        if sources.get(source).is_none()
            || !seen.insert(source)
            || skill["name"] != name
            || !skill["content"]
                .as_str()
                .is_some_and(|s| s.starts_with(&format!("---\nname: {name}\ndescription:")))
        {
            return Err(bad());
        }
    }
    if seen.len() != sources.as_object().unwrap().len() || roots.is_empty() {
        return Err(bad());
    }
    data["integration_branch"] = json!(branch.as_deref().unwrap_or("main"));
    data["origin"] = json!("OpenAI Symphony");
    data["license"] = json!("Apache-2.0");
    data["companions"] = json!({"backmux-land":["land_watch.py"],"backmux-push":["pr_body.py","pull_request_template.md"],"backmux-todo":["media.py"]});
    Ok(data)
}

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

fn directory(base: &File, name: &str) -> io::Result<File> {
    match mkdirat(base, name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => (),
        Err(e) => return Err(e.into()),
    }
    Ok(openat(base, name, DIRECTORY, Mode::empty())?.into())
}

// A retry may reuse byte-identical files only.
fn write_once(dir: &File, name: &str, value: &str) -> io::Result<()> {
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    match openat(
        dir,
        name,
        flags | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(fd) => File::from(fd).write_all(value.as_bytes()),
        Err(rustix::io::Errno::EXIST) => {
            let file = File::from(openat(dir, name, flags | OFlags::RDONLY, Mode::empty())?);
            let mut old = Vec::new();
            if file.metadata()?.is_file() {
                file.take(value.len() as u64 + 1).read_to_end(&mut old)?;
                if old == value.as_bytes() {
                    return Ok(());
                }
            }
            Err(io::ErrorKind::AlreadyExists.into())
        }
        Err(e) => Err(e.into()),
    }
}

pub(super) fn land_watch(plan: &Value) -> String {
    let branch = plan["integration_branch"].as_str().unwrap_or("main");
    bundled!("third_party/symphony/.codex/skills/land/land_watch.py").replace(
        "against main and push",
        &format!("against {branch} and push"),
    )
}

pub(super) fn files<'a>(skill: &'a Value, watch: &'a str) -> Vec<(&'static str, &'a str)> {
    let mut files = vec![
        ("SKILL.md", skill["content"].as_str().unwrap()),
        ("LICENSE", bundled!("third_party/symphony/LICENSE")),
        ("NOTICE", bundled!("third_party/symphony/NOTICE")),
    ];
    if skill["name"] == "backmux-push" {
        files.push(("pr_body.py", bundled!("scripts/symphony_pr_body.py")));
        files.push((
            "pull_request_template.md",
            bundled!("third_party/symphony/pull_request_template.md"),
        ));
        files.push((
            ".gitignore",
            "/.gitignore\n/SKILL.md\n/LICENSE\n/NOTICE\n/pr_body.py\n/pull_request_template.md\n",
        ));
    } else if skill["name"] == "backmux-todo" {
        files.push(("media.py", bundled!("scripts/symphony_media.py")));
        files.push((
            ".gitignore",
            "/.gitignore\n/SKILL.md\n/LICENSE\n/NOTICE\n/media.py\n/.relay\n",
        ));
    } else if skill["name"] == "backmux-land" {
        files.push(("land_watch.py", watch));
        files.push((
            ".gitignore",
            "/.gitignore\n/SKILL.md\n/LICENSE\n/NOTICE\n/land_watch.py\n",
        ));
    } else {
        files.push((".gitignore", "/.gitignore\n/SKILL.md\n/LICENSE\n/NOTICE\n"));
    }
    files
}
pub(super) fn deploy(workspace: &Path, plan: &Value) -> Result<()> {
    let top = File::from(
        openat(CWD, workspace, DIRECTORY, Mode::empty())
            .map_err(|_| invalid("Cannot open the ACP checkout."))?,
    );
    let watch = land_watch(plan);
    for root in plan["roots"].as_array().unwrap() {
        let root = root.as_str().unwrap();
        let mut dir = top
            .try_clone()
            .map_err(|_| invalid("Cannot access the ACP checkout."))?;
        for name in root.split('/') {
            dir = directory(&dir, name).map_err(|_| {
                invalid(&format!(
                    "Cannot open {root}. Use real directories inside the checkout."
                ))
            })?;
        }
        for skill in plan["skills"].as_array().unwrap() {
            let name = skill["name"].as_str().unwrap();
            let conflict = |_| {
                invalid(&format!("Cannot deploy {root}/{name}. Check permissions or move conflicting files aside."))
            };
            let sub = directory(&dir, name).map_err(conflict)?;
            for (file, content) in files(skill, &watch) {
                write_once(&sub, file, content).map_err(conflict)?;
            }
        }
    }
    Ok(())
}

pub(super) fn prepare(r: &Runner<'_>, path: &Path, x: &Value) -> Result<Value> {
    let project = project(r)?;
    let j = open(path, true)?;
    let _guard = lock(path)?;
    let id = x["id"].as_i64().unwrap();
    let issue = j.summary(id)?;
    let flow = workflow::load(&project.root, &workflow::cwd(r, &project), x)?;
    if !flow.worker.ssh_hosts.is_empty() {
        return Err(invalid(
            "Remote skills deploy when the supervisor assigns a worker.",
        ));
    }
    if !j.eligible(id, &flow.tracker)? {
        return Err(invalid("Select an active, routable ticket."));
    }
    let rev = issue["revision"].as_i64().unwrap();
    if j.last(id, rev)?["status"] == "running" {
        return Err(invalid("Recover the interrupted run first."));
    }
    drop(j);
    let workspace = workspace::location(path, &project, id, &flow);
    let plan = plan(r, x)?;
    if flow.hooks.after_create.is_some() && (!r.config.allows("run") || !r.config.allows("stop")) {
        return Err(invalid("This host does not allow workflow jobs."));
    }
    let created = workspace::prepare_for_flow(&project, &workspace, path, id, rev, &flow)?;
    if created {
        if let Some(script) = &flow.hooks.after_create {
            if let Err(e) = supervisor::lifecycle(
                r.config,
                &project.root,
                path,
                &workspace,
                id,
                "after_create",
                script,
                flow.hooks.timeout_ms,
                None,
            ) {
                workspace::failed_creation(path, &workspace)?;
                return Err(e);
            }
        }
        workspace::validate(path, &workspace)?;
        workspace::mark(path, &workspace, "active", None)?;
    }
    deploy(&workspace, &plan)?;
    Ok(
        json!({"id":id,"revision":rev,"workspace":workspace,"roots":plan["roots"],"skills":plan["skills"]}),
    )
}
