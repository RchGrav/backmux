//! The Record Manager inventory also contains history whose process record
//! has been purged. A record lookup therefore uses its own selection rules.
use super::{native::Runner, Host, ProcessRef, ProcessSource, RecordFailure, Reply, StoreRef};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct RecordSummary {
    pub id: ProcessRef,
    pub name: String,
    pub created_ns: i64,
    pub has_record: bool,
    pub saved: bool,
    #[serde(rename = "protected")]
    pub keep_running: bool,
    pub log: bool,
    pub log_protected: bool,
    pub recording: bool,
    pub recording_protected: bool,
    pub log_bytes: u64,
    pub recording_bytes: u64,
    pub log_incomplete: bool,
    pub lines_incomplete: bool,
    pub screens_incomplete: bool,
    pub log_good_bytes: u64,
    pub lines_good_ns: u64,
    pub screens_good_ns: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RetentionItem {
    #[serde(rename = "session")]
    KeepRunning,
    Log,
    Recording,
}

#[derive(Clone, Copy, Debug)]
pub enum RetentionChange {
    Unsave,
    Protect(RetentionItem),
    Unprotect(RetentionItem),
}

impl RetentionChange {
    fn route(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Unsave => ("record.unsave", "unsave", "unsaving"),
            Self::Protect(_) => ("record.protect", "protect", "protecting"),
            Self::Unprotect(_) => ("record.unprotect", "unprotect", "unprotecting"),
        }
    }

    pub fn keep(self) -> bool {
        matches!(self, Self::Protect(_))
    }

    pub fn item(self) -> Option<RetentionItem> {
        match self {
            Self::Unsave => None,
            Self::Protect(item) | Self::Unprotect(item) => Some(item),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RetentionUpdate {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub system_store: bool,
    pub previous: bool,
    pub index_write_failed: bool,
    /// None when the updated record could not be read for layout copies.
    pub layout_write_failures: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct RetentionReceipt {
    #[serde(flatten)]
    pub update: RetentionUpdate,
    pub action: &'static str,
    pub item: Option<RetentionItem>,
    pub keep: bool,
    pub changed: bool,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

pub trait RecordSource {
    fn select_recipe(
        &self,
        dir: &Path,
        system: bool,
        target: &str,
        source: Option<&str>,
    ) -> Result<super::launch::RecordSelection, RecordFailure>;
    fn inventory(
        &self,
        dir: &Path,
        system: bool,
        target: Option<&str>,
    ) -> Result<Vec<RecordSummary>, RecordFailure>;
    fn retain(
        &self,
        dir: &Path,
        system: bool,
        target: &str,
        change: RetentionChange,
        admit: &dyn Fn() -> bool,
    ) -> Result<RetentionUpdate, RecordFailure>;
}

impl Host {
    pub fn list_records(&mut self) -> Result<Vec<RecordSummary>, Reply> {
        self.refresh_mask()?;
        let rows = Runner::new(&self.config, Some(&self.masker)).inventory(None)?;
        self.output_guard().check()?;
        Ok(rows)
    }

    pub fn show_record(&mut self, target: &str) -> Result<RecordSummary, Reply> {
        self.refresh_mask()?;
        let row = Runner::new(&self.config, Some(&self.masker)).show_record(target)?;
        self.output_guard().check()?;
        Ok(row)
    }

    pub fn change_retention(
        &mut self,
        change: RetentionChange,
        target: &str,
    ) -> Result<RetentionReceipt, Reply> {
        Runner::new(&self.config, None).change_retention(change, target)
    }
}

impl Runner<'_> {
    pub(super) fn manager_source(
        &self,
        phase: &str,
        verb: &str,
        target: Option<&str>,
    ) -> Result<&'static dyn ProcessSource, Reply> {
        let mut args = vec!["manager".to_owned(), verb.to_owned()];
        if let Some(token) = target {
            if token.is_empty() || token.starts_with('-') || token.contains('\0') {
                return Err(RecordFailure::InvalidTarget.reply(phase));
            }
            args.push(token.into());
        }
        self.config
            .check(&args)
            .map_err(|_| RecordFailure::AccessDenied.reply(phase))?;
        self.local_processes(target.unwrap_or_default())
            .ok_or_else(|| Reply::fail("unavailable", "Select a record in the local store.", phase))
    }

    fn inventory(&self, target: Option<&str>) -> Result<Vec<RecordSummary>, Reply> {
        let (phase, verb) = if target.is_some() {
            ("record.show", "show")
        } else {
            ("record.list", "list")
        };
        let source = self.manager_source(phase, verb, target)?;
        let mut rows = source
            .inventory(&self.config.store_dir, self.system_allowed(), target)
            .map_err(|err| err.reply(phase))?;
        if let Some(masker) = self.masker {
            for row in &mut rows {
                row.name = masker.mask_str(&row.name);
            }
        }
        Ok(rows)
    }

    fn show_record(&self, target: &str) -> Result<RecordSummary, Reply> {
        self.inventory(Some(target))?
            .pop()
            .ok_or_else(|| RecordFailure::NotFound.reply("record.show"))
    }

    fn change_retention(
        &self,
        change: RetentionChange,
        target: &str,
    ) -> Result<RetentionReceipt, Reply> {
        let (phase, verb, event) = change.route();
        let source = self.manager_source(phase, verb, Some(target))?;
        let update = source
            .retain(
                &self.config.store_dir,
                self.system_allowed(),
                target,
                change,
                &|| self.operation.is_none_or(|op| op.admit_effect(event)),
            )
            .map_err(|err| err.reply(phase))?;
        let mut stderr = String::new();
        if update.index_write_failed {
            stderr.push_str("backmux: could not update the public process index.\n");
        }
        if update.layout_write_failures != Some(0) {
            stderr.push_str(
                "backmux: record unsaved. Retry unsave before purge to update the layouts.\n",
            );
        }
        Ok(RetentionReceipt {
            changed: update.previous != change.keep(),
            update,
            action: verb,
            item: change.item(),
            keep: change.keep(),
            stdout: String::new(),
            stderr,
            cli_status: 0,
        })
    }

    pub(super) fn manager_action(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let target = x["target"].as_str().unwrap_or_default();
        let change = match name {
            "record.list" => return Ok(Reply::ok(json!({"records": self.inventory(None)?}))),
            "record.show" => return Ok(Reply::ok(json!(self.show_record(target)?))),
            "record.unsave" => RetentionChange::Unsave,
            "record.protect" | "record.unprotect" => {
                let item = RetentionItem::deserialize(&x["item"]).map_err(|_| {
                    Reply::fail("invalid_item", "Choose session, log or recording.", name)
                })?;
                if name == "record.protect" {
                    RetentionChange::Protect(item)
                } else {
                    RetentionChange::Unprotect(item)
                }
            }
            _ => unreachable!(),
        };
        Ok(Reply::ok(json!(self.change_retention(change, target)?)))
    }
}
