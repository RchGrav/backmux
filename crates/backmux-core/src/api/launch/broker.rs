//! Launch a durable ACP broker. Publication identifies its process.
//! Session initialization and transfer of control happen separately.
use super::*;
use crate::api::{CallerSandboxPolicy, Config};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrokerPlan {
    pub harness: Option<String>,
    pub command: Vec<String>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub vault: bool,
    pub stage: bool,
    pub credentials: BTreeMap<String, String>,
    pub system_prompt: Option<String>,
}

/// The host supplies policy and role independently of public action input.
#[derive(Default, Serialize, Deserialize)]
pub struct BrokerLaunch {
    pub plan: BrokerPlan,
    pub policy: Option<String>,
    pub sandbox: Option<bool>,
    pub dirs: Vec<String>,
    pub operator: bool,
    pub(crate) delegated: bool,
    pub(crate) administrative: bool,
}

impl BrokerLaunch {
    pub(super) fn validate(&self) -> Result<(), Reply> {
        let plan = &self.plan;
        if plan.harness.as_deref().is_none_or(str::is_empty)
            && plan.command.first().is_none_or(String::is_empty)
        {
            return Err(invalid("Provide a harness or a command."));
        }
        if plan.stage
            && (plan.host.is_some()
                || self.sandbox == Some(false)
                || !self.dirs.is_empty()
                || !plan.cwd.as_deref().is_some_and(|s| s.starts_with('/')))
        {
            return Err(invalid(
                "Staging requires a local sandbox and one absolute working directory.",
            ));
        }
        if plan.credentials.len() > 64 || self.dirs.len() > 32 {
            return Err(invalid(
                "Use up to 64 credential references and 32 additional directories.",
            ));
        }
        if plan.system_prompt.as_deref() == Some("") {
            return Err(invalid("Provide a nonempty system prompt."));
        }
        for (key, secret) in &plan.credentials {
            credential(key, secret, false)?;
        }
        Ok(())
    }

    pub(in crate::api) fn delegate(plan: BrokerPlan, caller: &CallerSandboxPolicy) -> Self {
        Self {
            plan,
            delegated: true,
            sandbox: caller.sandboxed.then_some(true),
            policy: if caller.sandboxed {
                caller.delegate_policy_name()
            } else {
                None
            },
            ..Default::default()
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BrokerReceipt {
    pub broker: ProcessRef,
    pub execution: ExecutionRef,
    pub pid: i32,
    pub system_store: bool,
    pub records_exit: bool,
}

impl Host {
    pub fn start_broker(&mut self, plan: BrokerPlan) -> Result<BrokerReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).broker(BrokerLaunch {
            plan,
            ..Default::default()
        })
    }
}

impl Runner<'_> {
    pub(in crate::api) fn broker_action(
        &self,
        args: &Value,
        isolation: Option<Isolation>,
    ) -> Result<Reply, Reply> {
        let plan = BrokerPlan::deserialize(args)
            .map_err(|_| invalid("Check the broker launch arguments."))?;
        let mut launch = BrokerLaunch {
            plan,
            ..Default::default()
        };
        if let Some(settings) = isolation {
            launch.administrative = true;
            launch.sandbox = settings.enabled().then_some(true).or(settings.sandbox);
            launch.policy = settings.policy;
        }
        self.broker(launch).map(|receipt| Reply::ok(json!(receipt)))
    }

    pub(in crate::api) fn broker(&self, launch: BrokerLaunch) -> Result<BrokerReceipt, Reply> {
        let (receipt, _) =
            self.publish(Plan::Broker(Box::new(launch)), |r: &LaunchReceipt, req| {
                r.mode == LaunchMode::Service
                    && if r.system_store {
                        req.allow_system
                    } else {
                        req.store == r.execution.store
                    }
            })?;
        Ok(BrokerReceipt {
            broker: receipt.execution.process.clone(),
            execution: receipt.execution,
            pid: receipt.pid,
            system_store: receipt.system_store,
            records_exit: receipt.records_exit,
        })
    }
}

impl Runner<'_> {
    pub(in crate::api) fn operator_broker(
        &self,
        cwd: &Path,
        launch: BrokerLaunch,
    ) -> Result<BrokerReceipt, Reply> {
        let mut cfg = self.config.clone();
        cfg.caller_sandbox.cwd = Some(cwd.to_owned());
        cfg.system_processes = unsafe { libc::geteuid() } == 0;
        Runner {
            config: &cfg,
            ..*self
        }
        .broker(launch)
    }
}

/// The native interface supplies the working directory and launch policy.
pub(crate) fn operator_broker(
    store: &Path,
    cwd: &Path,
    launch: BrokerLaunch,
) -> Result<BrokerReceipt, Reply> {
    let cfg = Config {
        control: true,
        verbs: vec!["acp".into()],
        store_dir: store.to_owned(),
        ..Default::default()
    };
    Runner::new(&cfg, None).operator_broker(cwd, launch)
}
