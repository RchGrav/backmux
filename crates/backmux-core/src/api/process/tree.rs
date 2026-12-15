//! Process IDs describe one observation. Use the execution reference for waits.
use super::{error, ExecutionRef, Host, ProcessRef, Reply, Runner, StoreRef};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    os::unix::process::CommandExt,
    process::Command,
};

#[derive(Debug, Serialize)]
pub struct ProcessRow {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub sid: Option<i32>,
    pub name: String,
    pub in_group: bool,
}

#[derive(Debug, Serialize)]
pub struct ProcessRows {
    pub rows: Vec<ProcessRow>,
    pub partial: bool,
}

#[derive(Debug, Serialize)]
pub struct ProcessTree {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub execution: Option<ExecutionRef>,
    #[serde(flatten)]
    pub table: ProcessRows,
}

#[derive(Debug)]
pub enum TreeFailure {
    Inactive,
    Namespace,
    Unavailable,
}

impl TreeFailure {
    pub fn diagnostic(&self) -> (&'static str, &'static str, i32) {
        match self {
            Self::Inactive => ("not_running", "The selected process is not running.", 1),
            Self::Namespace => (
                "foreign_namespace",
                "The process runs in another PID namespace.",
                1,
            ),
            Self::Unavailable => (
                "table_unavailable",
                "The managed process table is unavailable.",
                3,
            ),
        }
    }

    fn reply(self) -> Reply {
        let (code, message, status) = self.diagnostic();
        let mut reply = Reply::fail(code, message, "process.top");
        reply.body["error"]["cli_status"] = json!(status);
        reply
    }
}

impl ProcessRows {
    /// Seed from all live group members. A child can change session, and its
    /// creator can be any thread in the parent process.
    pub fn select(
        rows: Vec<ProcessRow>,
        group: i32,
        session: i32,
        partial: bool,
    ) -> Result<ProcessRows, TreeFailure> {
        let mut children = HashMap::<i32, Vec<ProcessRow>>::new();
        let mut selected = Vec::new();
        let mut seen = HashSet::new();
        for mut row in rows {
            row.in_group = row.pgid == group && row.sid == Some(session);
            if row.in_group {
                if seen.insert(row.pid) {
                    selected.push(row);
                }
            } else {
                children.entry(row.ppid).or_default().push(row);
            }
        }
        if selected.is_empty() {
            return Err(TreeFailure::Unavailable);
        }
        let mut at = 0;
        while at < selected.len() {
            if let Some(kids) = children.remove(&selected[at].pid) {
                selected.extend(kids.into_iter().filter(|row| seen.insert(row.pid)));
            }
            at += 1;
        }
        selected.sort_unstable_by_key(|row| row.pid);
        Ok(ProcessRows {
            rows: selected,
            partial,
        })
    }

    /// Only the compatibility display needs the platform's ps formatter.
    pub fn ps_command(&self, default_columns: bool) -> Command {
        let ids = self
            .rows
            .iter()
            .map(|p| p.pid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut ps = Command::new("/bin/ps");
        ps.arg0("ps").arg("-p").arg(ids);
        if default_columns {
            ps.args(["-o", "pid,ppid,user,stat,time,command"]);
        }
        ps
    }
}

impl Host {
    pub fn process_tree(&mut self, target: &str) -> Result<ProcessTree, Reply> {
        self.refresh_mask()?;
        let tree = Runner::new(&self.config, Some(&self.masker)).process_tree(target)?;
        self.output_guard().check()?;
        Ok(tree)
    }
}

impl Runner<'_> {
    fn process_tree(&self, target: &str) -> Result<ProcessTree, Reply> {
        self.authorize_process("top", target)?;
        let source = self
            .local_processes(target)
            .ok_or_else(|| Reply::fail("unavailable", "Choose a local process.", "process.top"))?;
        let (record, sampler) = self
            .lookup(source, target, |dir| source.sampler(dir, target))
            .map_err(|e| {
                let mut reply = error(e);
                let status = match reply.body["error"]["code"].as_str() {
                    Some("not_found") => 5,
                    Some("ambiguous") => 6,
                    _ => 3,
                };
                reply.body["error"]["cli_status"] = json!(status);
                reply
            })?;
        let process = record.observed;
        if self.config.caller_sandbox.sandboxed {
            self.authorize_process("top", process.id.id())?;
        }
        let mut table = sampler.tree().map_err(TreeFailure::reply)?;
        if let Some(mask) = self.masker {
            for row in &mut table.rows {
                row.name = mask.mask_str(&row.name);
            }
        }
        Ok(ProcessTree {
            store: process.store,
            process: process.id,
            execution: process.execution,
            table,
        })
    }

    pub(in crate::api) fn top_action(&self, target: &str) -> Result<Reply, Reply> {
        let tree = self.process_tree(target)?;
        let mut data = json!(tree);
        let output = self
            .command_result(self.display(tree.table.ps_command(true)), "process.top")
            .map_err(|mut failure| {
                failure.body["data"] = data.take();
                failure
            })?;
        data["stdout"] = json!(output.stdout);
        data["stderr"] = json!(output.stderr);
        data["cli_status"] = json!(output.code);
        Ok(Reply::ok(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: i32, ppid: i32, pgid: i32, sid: i32) -> ProcessRow {
        ProcessRow {
            pid,
            ppid,
            pgid,
            sid: Some(sid),
            name: String::new(),
            in_group: false,
        }
    }

    #[test]
    fn follows_descendants_of_each_group_member_across_sessions() {
        let table = ProcessRows::select(
            vec![
                row(54, 53, 53, 53),
                row(52, 1, 50, 50),
                row(55, 1, 50, 49),
                row(53, 52, 53, 53),
                row(51, 1, 50, 50),
                row(56, 55, 55, 55),
            ],
            50,
            50,
            true,
        )
        .unwrap();
        assert!(table.partial);
        let members: Vec<_> = table.rows.iter().map(|r| (r.pid, r.in_group)).collect();
        assert_eq!(members, [(51, true), (52, true), (53, false), (54, false)]);
    }

    #[test]
    fn cannot_infer_membership_from_group_id_alone() {
        assert!(matches!(
            ProcessRows::select(vec![row(52, 1, 50, 49)], 50, 50, false),
            Err(TreeFailure::Unavailable)
        ));
    }
}
