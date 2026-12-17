//! User defaults are separate from the launch settings of a managed process.
use super::{native::Runner, Host, Reply};
use serde::Serialize;
use serde_json::json;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub enum SettingAction<'a> {
    Get,
    Set(&'a str),
    Unset,
}

impl SettingAction<'_> {
    fn phase(self) -> &'static str {
        match self {
            Self::Get => "config.get",
            Self::Set(_) => "config.set",
            Self::Unset => "config.unset",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SettingReceipt {
    pub setting: String,
    pub configured: Option<bool>,
    pub value: Option<String>,
    pub when_unset: Option<String>,
    pub changed: bool,
    pub renamed_from: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

pub struct SettingOutcome {
    pub receipt: SettingReceipt,
    pub error: Option<String>,
}

pub type SettingsService = fn(&str, SettingAction<'_>, &dyn Fn() -> bool) -> SettingOutcome;
static SERVICE: OnceLock<SettingsService> = OnceLock::new();

pub fn install_settings_service(service: SettingsService) -> Result<(), SettingsService> {
    SERVICE.set(service)
}

// The first-run wizard is a native client. Host calls additionally require
// the session's policy and credential mask.
pub(crate) fn native_setting(name: &str, action: SettingAction<'_>) -> Option<Result<(), String>> {
    let result = SERVICE.get()?(name, action, &|| true);
    if result.error.is_none() {
        return Some(Ok(()));
    }
    let message = result
        .receipt
        .stderr
        .trim()
        .trim_start_matches("backmux: error: ");
    Some(Err(if message.is_empty() {
        format!("Cannot update {name}.")
    } else {
        message.into()
    }))
}

impl Host {
    /// A missing value returns a receipt with configured=false and CLI status 1.
    pub fn user_setting(
        &mut self,
        name: &str,
        action: SettingAction<'_>,
    ) -> Result<SettingReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).setting(name, action)
    }
}

impl Runner<'_> {
    fn setting(&self, name: &str, action: SettingAction<'_>) -> Result<SettingReceipt, Reply> {
        let phase = action.phase();
        let mut args = vec!["config".to_owned(), phase[7..].into(), name.to_owned()];
        if let SettingAction::Set(value) = action {
            args.push(value.into());
        }
        self.config.check(&args).map_err(|_| {
            Reply::fail(
                "access_denied",
                "This session cannot access that setting.",
                phase,
            )
        })?;
        let service = SERVICE
            .get()
            .filter(|_| self.config.store_dir.is_absolute())
            .ok_or_else(|| Reply::fail("unavailable", "User settings are unavailable.", phase))?;
        let SettingOutcome { mut receipt, error } = service(name, action, &|| {
            self.operation.is_none_or(|op| op.admit_effect(phase))
        });
        if let Some(masker) = self.masker {
            for field in [
                &mut receipt.setting,
                &mut receipt.stdout,
                &mut receipt.stderr,
            ] {
                *field = masker.mask_str(field);
            }
            for field in [&mut receipt.value, &mut receipt.renamed_from]
                .into_iter()
                .flatten()
            {
                *field = masker.mask_str(field);
            }
        }
        if let Some(code) = error.as_deref().filter(|v| *v != "unset") {
            return Err(failed(code, phase, receipt));
        }
        Ok(receipt)
    }

    pub(super) fn config_action(
        &self,
        name: &str,
        action: SettingAction<'_>,
    ) -> Result<Reply, Reply> {
        let receipt = self.setting(name, action)?;
        if matches!(action, SettingAction::Get) && receipt.configured == Some(false) {
            return Err(failed("unset", action.phase(), receipt));
        }
        Ok(Reply::ok(json!(receipt)))
    }

    pub(super) fn local_settings(&self) -> bool {
        SERVICE.get().is_some() && self.config.store_dir.is_absolute()
    }
}

fn failed(code: &str, phase: &str, receipt: SettingReceipt) -> Reply {
    let message = if receipt.stderr.is_empty() {
        "The setting could not be updated."
    } else {
        receipt.stderr.trim()
    };
    let mut reply = Reply::fail(code, message, phase);
    reply.body["error"]["cli_status"] = json!(receipt.cli_status);
    reply.body["data"] = json!(receipt);
    reply
}
