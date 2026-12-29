//! Record edits apply to the persistent process, across executions.
use super::{native::Runner, Host, ProcessRef, Reply, StoreRef};
use serde::Serialize;

#[derive(Clone, Copy, Debug)]
pub enum LaunchSetting<'a> {
    Set {
        key: &'a str,
        value: &'a str,
    },
    Unset(&'a str),
    /// Preserve individual arguments, including empty strings.
    Arguments(&'a [String]),
}

impl<'a> LaunchSetting<'a> {
    pub fn key(self) -> &'a str {
        match self {
            Self::Set { key, .. } | Self::Unset(key) => key,
            Self::Arguments(_) => "args",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum RecordEdit<'a> {
    Save,
    Rename(&'a str),
    Setting(LaunchSetting<'a>),
}

#[derive(Debug, Serialize)]
pub struct EditedRecord {
    pub process: ProcessRef,
    pub store: StoreRef,
    pub system_store: bool,
    pub name: Option<String>,
    pub saved: bool,
    /// Includes changes to launch overrides. A save can also refresh the terminal.
    pub changed: bool,
    pub index_write_failed: bool,
    pub layout_write_failures: i32,
}

#[derive(Debug, Serialize)]
pub struct RecordEditReceipt {
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    #[serde(flatten)]
    pub record: EditedRecord,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

impl Host {
    pub fn edit_process(
        &mut self,
        edit: RecordEdit<'_>,
        target: &str,
    ) -> Result<RecordEditReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).edit_process(edit, target)
    }
}

impl Runner<'_> {
    pub(super) fn edit_process(
        &self,
        edit: RecordEdit<'_>,
        target: &str,
    ) -> Result<RecordEditReceipt, Reply> {
        let (phase, verb, event) = match edit {
            RecordEdit::Setting(LaunchSetting::Unset(_)) => ("process.unset", "unset", "unsetting"),
            RecordEdit::Setting(_) => ("process.set", "set", "setting"),
            RecordEdit::Save => ("process.save", "save", "saving"),
            RecordEdit::Rename(_) => ("process.rename", "rename", "renaming"),
        };
        self.authorize_process(verb, target)?;
        let setting = if let RecordEdit::Setting(change) = edit {
            if change.key().starts_with('-') {
                return Err(Reply::fail("invalid_operand", "setting", "validate"));
            }
            Some(change.key().to_owned())
        } else {
            None
        };
        if let RecordEdit::Rename(name) = edit {
            if name.starts_with('-') || name.contains('\0') {
                return Err(Reply::fail("invalid_operand", "name", "validate"));
            }
        }
        let source = self.local_processes(target).ok_or_else(|| {
            Reply::fail(
                "unavailable",
                "Select a local process in this store.",
                phase,
            )
        })?;
        let mut record = source
            .edit(
                &self.config.store_dir,
                self.system_allowed(),
                edit,
                target,
                &|| self.operation.is_none_or(|op| op.admit_effect(event)),
            )
            .map_err(|failure| failure.reply(phase))?;
        let mut stderr = String::new();
        if matches!(edit, RecordEdit::Save) {
            let id = record.process.id();
            let label = record.name.as_deref().unwrap_or(id);
            stderr = format!("Saved {label} ({id}).\n");
        }
        #[cfg(feature = "http")]
        if let RecordEdit::Rename(new_name) = edit {
            if !self.config.store_dir.as_os_str().is_empty() {
                if let Ok(nid) = crate::peer_mesh::identity::NodeIdentity::load_or_create(&self.config.store_dir) {
                    let run_id = record.process.id();
                    let _ = crate::peer_mesh::aliases::record_alias_update(
                        &self.config.store_dir,
                        &nid.node_id,
                        run_id,
                        None,
                        new_name,
                    );
                    crate::peer_mesh::session_pool::broadcast_alias_updated(
                        &nid.node_id,
                        run_id,
                        None,
                        new_name,
                    );
                }
            }
        }
        if let Some(key) = setting.as_deref().filter(|key| *key != "name") {
            let label = record.name.as_deref().unwrap_or(record.process.id());
            stderr =
                format!("backmux: {label}: {key} {verb}, from the next launch (backmux recall)\n");
        }
        if record.index_write_failed {
            stderr.push_str("backmux: could not update the public process index.\n");
        }
        if record.layout_write_failures > 0 {
            stderr.push_str("backmux: could not update every matching layout.\n");
        }
        if let Some(masker) = self.masker {
            record.name = record.name.map(|name| masker.mask_str(&name));
            stderr = masker.mask_str(&stderr);
        }
        Ok(RecordEditReceipt {
            action: verb,
            setting,
            record,
            stdout: String::new(),
            stderr,
            cli_status: 0,
        })
    }
}
