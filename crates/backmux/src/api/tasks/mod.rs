//! The host supplies both project membership and the participant. Action
//! arguments can name a task but can never assign work to another caller.
mod activity;
mod evidence;
pub(crate) mod issues;
mod receipts;
pub(super) use receipts::{finish, Binding};
mod store;
use self::store::Journal;
use super::{native::Runner, Reply};
use crate::{project::Project, vault::mask::mask_json_value};
use serde_json::{json, Value};
use std::path::PathBuf;

impl Runner<'_> {
    pub(in crate::api) fn resolve_project_for(
        &self,
        project_arg: Option<&str>,
    ) -> Result<Project, Reply> {
        let invalid = || {
            Reply::fail(
                "invalid_project",
                "Cannot identify the caller's project and store.",
                "task",
            )
        };
        let default_cwd = self
            .config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok());
        if let Some(sel) = project_arg.map(str::trim).filter(|s| !s.is_empty()) {
            let root = if self.config.caller.operator || self.config.caller.local_account {
                crate::api::projects::resolve_cli_project(
                    &self.config.store_dir,
                    default_cwd.as_deref(),
                    sel,
                )
            } else {
                crate::api::projects::resolve_registered_project_strict(
                    &self.config.store_dir,
                    default_cwd.as_deref(),
                    sel,
                )
                .map(|p| p.root)
            }
            .map_err(|msg| Reply::fail("invalid_project", &msg, "todo"))?;
            return Project::resolve(&root).ok_or_else(invalid);
        }
        let cwd = default_cwd.ok_or_else(invalid)?;
        Project::resolve(&cwd).ok_or_else(invalid)
    }

    pub(in crate::api) fn task_path_for(
        &self,
        project_arg: Option<&str>,
    ) -> Result<PathBuf, Reply> {
        if project_arg
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            return self.task_path();
        }
        if !self.config.store_dir.is_absolute() {
            return Err(Reply::fail(
                "invalid_project",
                "Cannot identify the caller's project and store.",
                "task",
            ));
        }
        let project = self.resolve_project_for(project_arg)?;
        Ok(self
            .config
            .store_dir
            .join("tasks")
            .join(format!("{}.sqlite", project.scope)))
    }

    pub(in crate::api) fn task_path(&self) -> Result<PathBuf, Reply> {
        let invalid = || {
            Reply::fail(
                "invalid_project",
                "Cannot identify the caller's project and store.",
                "task",
            )
        };
        if !self.config.store_dir.is_absolute() {
            return Err(invalid());
        }
        let cwd = self
            .config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(invalid)?;
        if let Some(journal) =
            issues::todo::workspace::journal(&self.config.store_dir.join("tasks"), &cwd)
        {
            return Ok(journal);
        }
        let project = Project::resolve(&cwd).ok_or_else(invalid)?;
        Ok(self
            .config
            .store_dir
            .join("tasks")
            .join(format!("{}.sqlite", project.scope)))
    }

    fn recipient(&self, name: &str) -> Result<Value, Reply> {
        let participant = self.participant()?;
        if participant["kind"] != "process" {
            return Err(Reply::fail(
                "unmanaged_caller",
                "Run this operation from a managed recipient process.",
                name,
            ));
        }
        Ok(participant)
    }

    pub(super) fn task(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let path = self.task_path()?;
        if matches!(name, "task.activity" | "task.inbox") {
            let mut page = self.activity(&path, name, x)?;
            if let Some(mask) = self.masker {
                mask_json_value(&mut page, mask);
            }
            return Ok(Reply::ok(page));
        }
        let participant = if name == "task.respond" {
            self.recipient(name)?
        } else {
            self.participant()?
        };
        let actor = participant["id"].as_str().unwrap();
        if name == "task.link" {
            return self.link(x, actor);
        }
        let db = Journal::open(&path, name == "task.create")?;
        let task = x["task"].as_str().unwrap_or_default();
        let mut data = match name {
            "task.current" => match db.current(actor)? {
                Some((id, since)) => {
                    json!({"participant":participant,"task":db.task(&id)?,"since":since})
                }
                None => json!({"participant":participant,"task":null}),
            },
            "task.list" => db.page(None, x)?,
            "task.respond" => db.transaction(|| {
                if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                    return Err(Reply::fail("cancelled", "Task response cancelled.", name));
                }
                db.respond(&participant, x)
            })?,
            "task.create" | "task.select" | "task.leave" => db.transaction(|| {
                let mut title = x["title"].as_str().unwrap_or_default().trim().to_owned();
                if name == "task.create" {
                    if title.is_empty() || title.chars().any(char::is_control) {
                        return Err(Reply::fail(
                            "invalid_title",
                            "Provide a one-line task title.",
                            name,
                        ));
                    }
                    if let Some(mask) = self.masker {
                        title = mask.mask_str(&title);
                    }
                } else {
                    db.task(task)?;
                }
                if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                    return Err(Reply::fail("cancelled", "Task update cancelled.", name));
                }
                let info = if name == "task.create" {
                    let info = db.create(&title)?;
                    db.event(info["id"].as_str().unwrap(), actor, name, &json!({}))?;
                    info
                } else {
                    db.task(task)?
                };
                let id = info["id"].as_str().unwrap();
                if name != "task.create" || x["select"] == true {
                    db.select(&participant, id, name == "task.leave")?;
                }
                let selected = db.current(actor)?.is_some_and(|(active, _)| active == id);
                Ok(json!({"task":info,"participant":participant,"selected":selected}))
            })?,
            _ => {
                return Err(Reply::fail(
                    "invalid_action",
                    "Unknown task operation.",
                    "task",
                ))
            }
        };
        if let Some(mask) = self.masker {
            mask_json_value(&mut data, mask);
        }
        Ok(Reply::ok(data))
    }
}
