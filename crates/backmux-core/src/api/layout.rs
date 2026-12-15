//! Saved layout changes affect the file and the first terminal's startup settings.
use super::{native::Runner, Host, Reply};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub enum LayoutEdit<'a> {
    Rename(&'a str),
    Remove,
    Default(Option<u8>),
}

impl LayoutEdit<'_> {
    fn arguments(self, name: &str) -> Vec<String> {
        let mut args = vec!["layout".into(), self.action()[7..].into(), name.into()];
        match self {
            LayoutEdit::Rename(new) => args.push(new.into()),
            LayoutEdit::Default(zone) => {
                args.push(zone.map_or_else(|| "off".into(), |z| z.to_string()))
            }
            LayoutEdit::Remove => {}
        }
        args
    }

    fn action(self) -> &'static str {
        match self {
            Self::Rename(_) => "layout.rename",
            Self::Remove => "layout.rm",
            Self::Default(_) => "layout.default",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LayoutReceipt {
    pub previous_name: String,
    pub name: String,
    pub changed: bool,
    pub removed: bool,
    pub previous_startup_zone: Option<u8>,
    pub startup_zone: Option<u8>,
    pub startup_update_failed: bool,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

pub struct LayoutFailure {
    pub code: &'static str,
    pub message: String,
}

pub type LayoutEditor =
    fn(&str, LayoutEdit<'_>, &dyn Fn() -> bool) -> Result<LayoutReceipt, LayoutFailure>;
static EDITOR: OnceLock<LayoutEditor> = OnceLock::new();

pub fn install_layout_editor(editor: LayoutEditor) -> Result<(), LayoutEditor> {
    EDITOR.set(editor)
}

impl Host {
    pub fn edit_layout(
        &mut self,
        name: &str,
        edit: LayoutEdit<'_>,
    ) -> Result<LayoutReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).edit_layout(name, edit)
    }
}

impl Runner<'_> {
    fn edit_layout(&self, name: &str, edit: LayoutEdit<'_>) -> Result<LayoutReceipt, Reply> {
        let phase = edit.action();
        let args = edit.arguments(name);
        self.config.check(&args).map_err(|_| {
            Reply::fail(
                "access_denied",
                "This session cannot change saved layouts.",
                phase,
            )
        })?;
        let editor = EDITOR
            .get()
            .filter(|_| self.config.store_dir.is_absolute())
            .ok_or_else(|| {
                Reply::fail(
                    "unavailable",
                    "The local layout editor is unavailable.",
                    phase,
                )
            })?;
        let mask = |v: &str| self.masker.map_or_else(|| v.to_owned(), |m| m.mask_str(v));
        let mut receipt = editor(name, edit, &|| {
            self.operation.is_none_or(|op| op.admit_effect(phase))
        })
        .map_err(|e| {
            let mut failure = Reply::fail(e.code, &mask(&e.message), phase);
            failure.body["error"]["cli_status"] = json!(1);
            if matches!(e.code, "not_found" | "name_taken") {
                failure.body["next"] = json!({"action":"layout.list"});
            }
            failure
        })?;
        receipt.stderr = mask(&receipt.stderr);
        receipt.name = mask(&receipt.name);
        receipt.previous_name = mask(&receipt.previous_name);
        Ok(receipt)
    }

    pub(super) fn layout_change(&self, action: &str, x: &Value) -> Result<Reply, Reply> {
        let edit = match action {
            "layout.rename" => LayoutEdit::Rename(x["new_name"].as_str().unwrap()),
            "layout.rm" => LayoutEdit::Remove,
            _ => LayoutEdit::Default(x["zone"].as_u64().map(|z| z as u8)),
        };
        let name = x["name"].as_str().unwrap();
        if EDITOR.get().is_none() || !self.config.store_dir.is_absolute() {
            let args = edit.arguments(name);
            let output = self.command(&args, None, action)?;
            return Ok(Reply::ok(
                json!({"stdout":output.stdout,"stderr":output.stderr,"cli_status":output.code}),
            ));
        }
        Ok(Reply::ok(json!(self.edit_layout(name, edit)?)))
    }
}
