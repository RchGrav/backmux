//! Launch a durable ACP broker. Publication identifies its process.
//! Session initialization and transfer of control happen separately.
use super::*;
use crate::api::Config;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrokerPlan {
    pub harness: Option<String>,
    pub command: Vec<String>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub vault: bool,
    pub policy: Option<String>,
    pub credentials: BTreeMap<String, String>,
    pub system_prompt: Option<String>,
}

/// The host supplies policy and role independently of public action input.
#[derive(Default, Serialize, Deserialize)]
pub struct BrokerLaunch {
    pub plan: BrokerPlan,
    pub policy: Option<String>,
    pub dirs: Vec<String>,
    pub operator: bool,
    pub symphony: bool,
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

    pub(in crate::api) fn delegate(plan: BrokerPlan) -> Self {
        Self {
            plan,
            delegated: true,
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
        self.launch_session(plan, false)
    }

    pub(in crate::api) fn launch_session(
        &mut self,
        plan: BrokerPlan,
        symphony: bool,
    ) -> Result<BrokerReceipt, Reply> {
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        runner.native_launch(
            "agent.start",
            || {
                runner.broker(BrokerLaunch {
                    plan,
                    symphony,
                    ..Default::default()
                })
            },
            |r| Reply::ok(json!(r)),
        )
    }
}

impl Runner<'_> {
    pub(in crate::api) fn broker_action(&self, args: &Value) -> Result<Reply, Reply> {
        let mut plan = BrokerPlan::deserialize(args)
            .map_err(|_| invalid("Check the broker launch arguments."))?;
        let policy = plan.policy.take();
        let administrative = policy.is_some();
        let launch = BrokerLaunch {
            plan,
            policy,
            administrative,
            ..Default::default()
        };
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
        cfg.caller.cwd = Some(cwd.to_owned());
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
    let mut cfg = Config {
        control: true,
        verbs: vec!["acp".into()],
        store_dir: store.to_owned(),
        ..Default::default()
    };
    cfg.caller.cwd = Some(cwd.to_owned());
    cfg.caller.local_account = true;
    let runner = Runner::new(&cfg, None);
    runner.native_launch(
        "agent.start",
        || runner.operator_broker(cwd, launch),
        |r| Reply::ok(json!(r)),
    )
}
