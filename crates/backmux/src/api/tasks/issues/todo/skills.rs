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
    let sources = sources!("commit", "debug", "land", "linear", "pull", "push", "release");
    let args = json!({
        "source":bundled!("scripts/symphony_skills.py"),
        "inputs":{"skills":sources,"extra":x["skills_dir"]},"allow":[]
    });
    r.config
        .validate("script.run", &args)
        .map_err(|_| invalid("Monty scripting is unavailable."))?;
    let mut reply = r.script("script.run", &args)?;
    let mut data = reply.body["data"]["value"].take();
    let bad = || invalid("Check the bundled Symphony skill mapping.");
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
    data["origin"] = json!("OpenAI Symphony");
    data["license"] = json!("Apache-2.0");
    data["companions"] = json!({"backmux-land":["land_watch.py"]});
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

// A retry or independent reviewer may reuse byte-identical files only.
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

pub(super) fn deploy(workspace: &Path, plan: &Value) -> Result<()> {
    let top = File::from(
        openat(CWD, workspace, DIRECTORY, Mode::empty())
            .map_err(|_| invalid("Cannot open the ACP checkout."))?,
    );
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
            let mut ignore = String::from("/.gitignore\n/SKILL.md\n/LICENSE\n/NOTICE\n");
            if name == "backmux-land" {
                write_once(
                    &sub,
                    "land_watch.py",
                    bundled!("third_party/symphony/.codex/skills/land/land_watch.py"),
                )
                .map_err(conflict)?;
                ignore.push_str("/land_watch.py\n");
            }
            write_once(&sub, "LICENSE", bundled!("third_party/symphony/LICENSE"))
                .map_err(conflict)?;
            write_once(&sub, "NOTICE", bundled!("third_party/symphony/NOTICE"))
                .map_err(conflict)?;
            write_once(&sub, "SKILL.md", skill["content"].as_str().unwrap()).map_err(conflict)?;
            write_once(&sub, ".gitignore", &ignore).map_err(conflict)?;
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
    if !matches!(issue["state"].as_str(), Some("approved" | "in-progress")) || j.blocked(id)? {
        return Err(invalid("Select an approved, unblocked issue."));
    }
    let rev = issue["revision"].as_i64().unwrap();
    if j.last(id, rev)?["status"] == "running" {
        return Err(invalid("Recover the interrupted run first."));
    }
    let workspace = workspace::location(path, &project, id, rev);
    drop(j);
    let plan = plan(r, x)?;
    workspace::prepare(&project, &workspace)?;
    deploy(&workspace, &plan)?;
    Ok(
        json!({"id":id,"revision":rev,"workspace":workspace,"roots":plan["roots"],"skills":plan["skills"]}),
    )
}
