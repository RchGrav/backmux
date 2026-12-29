//! A personal-store sweep can remove records before a later removal fails.
use super::{native::Runner, Host, Reply, StoreRef};
use serde::Serialize;
use serde_json::json;

#[repr(C)]
#[derive(Debug, Default, Serialize)]
pub struct PurgeCounts {
    pub removed: i32,
    pub orphaned: i32,
    pub kept_live: i32,
    pub kept_stale: i32,
    pub kept_saved: i32,
    pub kept_queued: i32,
    pub kept_changed: i32,
    pub kept_other: i32,
    pub corrupt_removed: i32,
    pub failed: i32,
    pub failed_errno: i32,
    pub history_removed: i32,
    pub artifact_failures: i32,
    pub history_failed: bool,
    pub scan_failed: bool,
}

#[derive(Debug, Serialize)]
pub struct PurgeReceipt {
    pub store: StoreRef,
    #[serde(flatten)]
    pub counts: PurgeCounts,
    pub cli_status: i32,
    pub stdout: String,
    pub stderr: String,
}

const PHASE: &str = "process.purge";

impl Host {
    pub fn purge_processes(&mut self) -> Result<PurgeReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).purge_processes()
    }
}

impl Runner<'_> {
    pub(super) fn purge_processes(&self) -> Result<PurgeReceipt, Reply> {
        self.config.check(&["purge".into()]).map_err(|_| {
            Reply::fail(
                "access_denied",
                "This session cannot purge the process store.",
                PHASE,
            )
        })?;
        let source = self.local_processes("").ok_or_else(|| {
            Reply::fail(
                "unavailable",
                "The local process store is unavailable.",
                PHASE,
            )
        })?;
        let dir = &self.config.store_dir;
        let store = source.store_id(dir).map_err(|_| {
            Reply::fail(
                "store_unavailable",
                "Cannot identify the process store.",
                PHASE,
            )
        })?;
        let (counts, cli_status, mut stderr) = source
            .purge(dir, &|| {
                self.operation.is_none_or(|op| op.admit_effect("purging"))
            })
            .map_err(|failure| failure.reply(PHASE))?;
        #[cfg(feature = "ai")]
        crate::personas::store::reclaim_stale_leases_if_present(dir);
        if let Some(masker) = self.masker {
            stderr = masker.mask_str(&stderr);
        }
        let receipt = PurgeReceipt {
            store,
            counts,
            cli_status,
            stdout: String::new(),
            stderr,
        };
        if cli_status != 0 {
            let mut reply = Reply::fail(
                "purge_failed",
                "Purge did not finish successfully. Check the removal counts before retrying.",
                PHASE,
            );
            reply.body["error"]["cli_status"] = json!(cli_status);
            reply.body["data"] = json!(receipt);
            return Err(reply);
        }
        Ok(receipt)
    }
}
