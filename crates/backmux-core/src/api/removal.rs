//! Named removal consumes a process record. Its receipt identifies the
//! selected execution even when the process can no longer be observed.
use super::{native::Runner, ExecutionRef, Host, ProcessRef, Reply, StoreRef};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Removal {
    Delete,
    Remove,
}

pub struct RemovedRecord {
    pub process: ProcessRef,
    pub store: StoreRef,
    pub execution: Option<ExecutionRef>,
    pub system_store: bool,
    pub saved: bool,
    pub label: String,
    pub layout_count: i32,
    pub layout_write_failures: i32,
    pub layouts: String,
}

#[derive(Debug, Serialize)]
pub struct RemovalReceipt {
    pub action: Removal,
    pub process: ProcessRef,
    pub store: StoreRef,
    pub execution: Option<ExecutionRef>,
    pub system_store: bool,
    pub saved: bool,
    pub removed: bool,
    pub layout_count: i32,
    pub layout_write_failures: i32,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

impl Host {
    pub fn remove_process(
        &mut self,
        action: Removal,
        target: &str,
    ) -> Result<RemovalReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).remove_process(action, target)
    }
}

impl Runner<'_> {
    pub(super) fn remove_process(
        &self,
        action: Removal,
        target: &str,
    ) -> Result<RemovalReceipt, Reply> {
        let (phase, verb) = match action {
            Removal::Delete => ("process.delete", "delete"),
            Removal::Remove => ("process.remove", "rm"),
        };
        self.authorize_process(verb, target)?;
        let source = self.local_processes(target).ok_or_else(|| {
            Reply::fail(
                "unavailable",
                "Select a local process in this store.",
                phase,
            )
        })?;
        let record = source
            .remove(
                &self.config.store_dir,
                self.system_allowed(),
                action,
                target,
                &|| self.operation.is_none_or(|op| op.admit_effect("removing")),
            )
            .map_err(|status| {
                let (code, message) = match status {
                    1 => ("running", "Stop the process before removing it."),
                    2 => ("busy", "The process is starting or running."),
                    3 => (
                        "access_denied",
                        "The process store is unavailable to this caller.",
                    ),
                    4 => (
                        "store_error",
                        "Could not read or remove the process record.",
                    ),
                    5 => ("not_found", "No process matches this target."),
                    6 => ("ambiguous", "Use the full process ID."),
                    7 => ("unknown_state", "The process state cannot be determined."),
                    9 => ("invalid_target", "Provide a process name or ID."),
                    10 => return Reply::fail("cancelled", "Removal cancelled.", phase),
                    12 => (
                        "run_changed",
                        "The selected execution changed before removal.",
                    ),
                    _ => (
                        "invalid_receipt",
                        "Check the process list before repeating removal.",
                    ),
                };
                let mut reply = Reply::fail(code, message, phase);
                reply.body["error"]["cli_status"] =
                    json!(if action == Removal::Remove { 1 } else { status });
                reply
            })?;
        let (label, mut stdout, mut stderr) = match action {
            Removal::Delete => (
                record.label.as_str(),
                String::new(),
                format!("Removed {}.\n", record.label),
            ),
            Removal::Remove => (
                target.trim_matches('/'),
                format!("{target}\n"),
                String::new(),
            ),
        };
        if record.layout_count > 0 {
            let plural = if record.layout_count > 1 { "s" } else { "" };
            stderr.push_str(&format!(
                "{label} left layout{plural} {}.\n",
                record.layouts
            ));
        }
        if record.layout_write_failures > 0 {
            stderr.push_str(&format!(
                "backmux: removed {label} but could not update every matching layout.\n"
            ));
        }
        if let Some(masker) = self.masker {
            stdout = masker.mask_str(&stdout);
            stderr = masker.mask_str(&stderr);
        }
        Ok(RemovalReceipt {
            action,
            process: record.process,
            store: record.store,
            execution: record.execution,
            system_store: record.system_store,
            saved: record.saved,
            removed: true,
            layout_count: record.layout_count,
            layout_write_failures: record.layout_write_failures,
            stdout,
            stderr,
            cli_status: 0,
        })
    }
}
