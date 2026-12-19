//! Recover a file move when the adapter reports a successful shell command
//! instead of a diff. A destination operand alone might name a directory.
//! Require an explicit file check in the same successful command chain.
use super::report::{label, Edit};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

const MAX_COMMANDS: usize = 64;
const MAX_COMMAND_BYTES: usize = 4096;

#[derive(Default, Debug)]
pub(super) struct Calls {
    execute: bool,
    pending: Vec<Move>,
}

#[derive(Debug)]
struct Move {
    index: Option<usize>,
    query: String,
    from: String,
    to: String,
    succeeded: bool,
}

impl Calls {
    pub fn update(&mut self, update: &Value) {
        if let Some(kind) = update["kind"].as_str() {
            self.execute = kind == "execute";
        }
        if let Some(raw) = update.get("rawInput") {
            self.pending.clear();
            let cwd = raw
                .get("cwd")
                .or_else(|| raw.get("workdir"))
                .map(|v| v.as_str().unwrap_or(""));
            if let Some(batch) = raw["commands"].as_array() {
                if batch.len() <= MAX_COMMANDS {
                    self.pending.extend(
                        batch
                            .iter()
                            .enumerate()
                            .filter_map(|(i, c)| Move::parse(Some(i), c.as_str()?, cwd)),
                    );
                }
            } else if let Some(cmd) = raw["command"].as_str().or_else(|| raw["cmd"].as_str()) {
                self.pending.extend(Move::parse(None, cmd, cwd));
            }
        }
        if let Some(output) = update.get("rawOutput") {
            for item in &mut self.pending {
                item.succeeded = item.matches(output);
            }
        }
    }

    pub fn completed(&self) -> impl Iterator<Item = Edit> + '_ {
        self.pending
            .iter()
            .filter(|item| self.execute && item.succeeded)
            .map(|item| Edit {
                path: item.to.clone(),
                old_path: Some(item.from.clone()),
                operation: "move".into(),
                ..Edit::default()
            })
    }
}

impl Move {
    fn matches(&self, output: &Value) -> bool {
        let result = if let Some(i) = self.index {
            let Some(row) = output.as_array().and_then(|rows| rows.get(i)) else {
                return false;
            };
            if row["query"].as_str() != Some(&self.query) {
                return false;
            }
            row
        } else {
            if output
                .get("query")
                .is_some_and(|q| q.as_str() != Some(&self.query))
            {
                return false;
            }
            output
        };
        let success = result.get("success");
        let exit = result.get("exitCode").or_else(|| result.get("exit_code"));
        (success.is_some() || exit.is_some())
            && success.is_none_or(|ok| ok == true)
            && exit.is_none_or(|code| code == 0)
    }

    fn parse(index: Option<usize>, query: &str, cwd: Option<&str>) -> Option<Self> {
        if query.len() > MAX_COMMAND_BYTES || !query.contains("mv") {
            return None;
        }
        // Accept literal operands only. Never execute, expand or resolve a
        // path from a recorded command against the current workspace.
        let mut parts = query.split("&&");
        let first = words(parts.next()?)?;
        let (dir, command) = match first.as_slice() {
            [cd, dir] if cd == "cd" => (absolute(dir)?, words(parts.next()?)?),
            _ => (
                match cwd {
                    Some(path) => absolute(path)?,
                    None => PathBuf::new(),
                },
                first,
            ),
        };
        let operands = match command.as_slice() {
            [git, mv, rest @ ..] if git == "git" && mv == "mv" => rest,
            [mv, rest @ ..] if mv == "mv" => rest,
            _ => return None,
        };
        let (src, dst) = match operands {
            [src, dst] => (src, dst),
            [dash, src, dst] if dash == "--" => (src, dst),
            _ => return None,
        };
        let check = words(parts.next()?)?;
        let file = match check.as_slice() {
            [cat, file] if cat == "cat" => file,
            [cat, dash, file] if cat == "cat" && dash == "--" => file,
            [test, flag, file] if test == "test" && flag == "-f" => file,
            _ => return None,
        };
        if parts.next().is_some() || file != dst || dst == src {
            return None;
        }
        Some(Self {
            index,
            query: query.to_owned(),
            from: label(dir.join(operand(src)?).to_str()?),
            to: label(dir.join(operand(dst)?).to_str()?),
            succeeded: false,
        })
    }
}

fn words(segment: &str) -> Option<Vec<String>> {
    segment
        .chars()
        .all(|c| c.is_alphanumeric() || " /._-+@'\"".contains(c))
        .then(|| shlex::split(segment))?
}

fn operand(word: &str) -> Option<&Path> {
    let path = Path::new(word);
    if word.starts_with('-')
        || word.ends_with('/')
        || path.file_name().is_none()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return None;
    }
    Some(path)
}

fn absolute(dir: &str) -> Option<PathBuf> {
    let path = Path::new(dir);
    (path.is_absolute() && !path.components().any(|c| c == Component::ParentDir))
        .then(|| path.to_owned())
}
