//! Start a retained program using the record selected by the caller.
use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartReceipt {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub system_store: bool,
    pub already_running: bool,
    /// Older running records can lack an execution ID.
    pub execution: Option<ExecutionRef>,
    pub records_exit: bool,
}

impl Host {
    pub fn start(&mut self, target: &str) -> Result<StartReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker))
            .retained(target, false)
            .map(|(receipt, _)| receipt)
    }

    pub fn restart(&mut self, target: &str) -> Result<StartReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker))
            .retained(target, true)
            .map(|(receipt, _)| receipt)
    }
}

impl Runner<'_> {
    pub(in crate::api) fn retained_action(
        &self,
        target: &str,
        restart: bool,
    ) -> Result<Reply, Reply> {
        let (receipt, stderr) = self.retained(target, restart)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.process);
        let stdout = format!("{target}\n");
        data["stdout"] = json!(self
            .masker
            .map_or_else(|| stdout.clone(), |m| m.mask_str(&stdout)));
        data["stderr"] = json!(stderr);
        data["cli_status"] = json!(0);
        Ok(Reply::ok(data))
    }

    fn retained(&self, target: &str, restart: bool) -> Result<(StartReceipt, String), Reply> {
        let verb = if restart { "restart" } else { "start" };
        let (record, system) = self.scoped_process(target, verb)?;
        let observed = record.observed;
        self.publish(
            Plan::Retained {
                process: observed.id.clone(),
                store: observed.store.clone(),
                system,
                restart,
            },
            |r: &StartReceipt, _| {
                r.process == observed.id
                    && r.store == observed.store
                    && r.system_store == system
                    && !(restart && r.already_running)
                    && match &r.execution {
                        Some(e) => e.store == r.store && e.process == r.process,
                        None => r.already_running,
                    }
            },
        )
    }
}
