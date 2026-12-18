//! Record Manager launches inherit a pane's home and can create a copy.
//! Always attach and wait by the identity published by the launcher.
use super::*;

/// Matches the Record Manager actions in bm_retained_action.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[repr(i32)]
pub enum RecordAction {
    Launch = 3,
    Relaunch = 4,
}

impl RecordAction {
    pub(super) fn route(self) -> (&'static str, &'static str) {
        match self {
            Self::Launch => ("record.launch", "launch"),
            Self::Relaunch => ("record.relaunch", "relaunch"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordSelection {
    pub store: StoreRef,
    pub system: bool,
    pub recipe: ProcessRef,
    pub source: Option<ProcessRef>,
}

#[derive(Debug, Serialize)]
pub struct RecordLaunchReceipt {
    pub recipe: ProcessRef,
    pub copied: bool,
    #[serde(flatten)]
    pub start: StartReceipt,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

impl Host {
    pub fn launch_record(
        &mut self,
        action: RecordAction,
        target: &str,
        source: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<RecordLaunchReceipt, Reply> {
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        runner.native_launch(
            action.route().0,
            || runner.launch_record(action, target, source, cwd),
            |r| Reply::ok(json!(r.start)),
        )
    }
}

impl Runner<'_> {
    pub(in crate::api) fn launch_record(
        &self,
        action: RecordAction,
        target: &str,
        source: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<RecordLaunchReceipt, Reply> {
        let (phase, verb) = action.route();
        let records = self.manager_source(phase, verb, Some(target))?;
        if let Some(origin) = source {
            self.manager_source(phase, verb, Some(origin))?;
        }
        if cwd.is_some_and(|dir| {
            dir.is_empty() || dir.contains('\0') || action == RecordAction::Relaunch
        }) {
            return Err(invalid("Only launch accepts a caller working directory."));
        }
        let selection = records
            .select_recipe(
                &self.config.store_dir,
                self.system_allowed(),
                target,
                source,
            )
            .map_err(|failure| failure.reply(phase))?;
        let recipe = selection.recipe.clone();
        let (start, output) = self.publish(
            Plan::Record {
                selection,
                action,
                cwd: cwd.map(str::to_owned),
            },
            |r: &StartReceipt, q| {
                let Plan::Record {
                    selection, action, ..
                } = &q.plan
                else {
                    return false;
                };
                r.store == selection.store
                    && r.system_store == selection.system
                    && (*action == RecordAction::Launch || r.process == selection.recipe)
                    && !r.already_running
                    && !r.foreground
                    && r.execution
                        .as_ref()
                        .is_some_and(|e| e.store == r.store && e.process == r.process)
            },
        )?;
        Ok(RecordLaunchReceipt {
            copied: start.process != recipe,
            recipe,
            stdout: format!("{}\n", start.process.id()),
            stderr: output.stderr,
            cli_status: output.code,
            start,
        })
    }
}
