use super::{actions::Reply, native::Runner};
use serde_json::{json, Value};

use std::{io, sync::OnceLock};

#[derive(serde::Serialize)]
pub struct LayoutEntry {
    pub name: String,
    pub saved_utc: Option<String>,
    pub panes: u32,
    pub processes: u32,
    pub startup_zone: Option<u32>,
    pub format_supported: bool,
}

pub type LayoutList = fn() -> io::Result<(Vec<LayoutEntry>, String)>;
static LIST: OnceLock<LayoutList> = OnceLock::new();

pub fn install_layout_list(list: LayoutList) -> Result<(), LayoutList> {
    LIST.set(list)
}

pub type LayoutReader = fn(&str) -> io::Result<String>;
static READER: OnceLock<LayoutReader> = OnceLock::new();

pub fn install_layout_reader(reader: LayoutReader) -> Result<(), LayoutReader> {
    READER.set(reader)
}

fn read_error(error: io::Error) -> Reply {
    let (code, message) = match error.raw_os_error() {
        Some(libc::ENOENT) => (
            "not_found",
            "No saved layout has that name. Use layout.list to see saved layouts.",
        ),
        Some(libc::EINVAL) => (
            "invalid_layout",
            "Provide a valid name for a saved layout file.",
        ),
        Some(libc::EBADMSG) => ("invalid_layout", "Backmux cannot read this layout format."),
        Some(libc::EFBIG) => (
            "output_limit",
            "The saved layout exceeds the layout size limit.",
        ),
        Some(libc::EACCES | libc::ELOOP | libc::EPERM) => (
            "access_denied",
            "Backmux cannot open this layout. Check file ownership and symbolic links.",
        ),
        _ => ("read_failed", "Backmux could not read the saved layout."),
    };
    let mut reply = Reply::fail(code, message, "layout.show");
    if code == "not_found" {
        reply.body["next"] = json!({"action":"layout.list"});
    }
    reply
}

fn summary(name: &str, text: &str) -> Value {
    let mut panes = Vec::<Value>::new();
    let mut settings = vec![];
    for line in text.lines() {
        let fields = line.split_whitespace().take(5).collect::<Vec<_>>();
        match fields.as_slice() {
            ["pane", place, label, rest @ ..] => {
                if matches!(place.as_bytes(), [b'1'..=b'9', b'A'..=b'D'])
                    && !panes.iter().any(|p| p["home"] == *place)
                {
                    panes.push(json!({"home":place,"name":label,"id":rest.first()}));
                }
            }
            // A linked pane has both a pane line and a source line.
            ["from", place, owner, label, rest @ ..] => {
                if let Some(pane) = panes
                    .iter_mut()
                    .find(|p| p["home"] == *place && p["name"] == *label)
                {
                    pane["machine"] = json!(owner);
                    pane["id"] = json!(rest.first());
                }
            }
            ["view" | "wide" | "split", ..] => settings.push(line),
            _ => {}
        }
    }
    json!({"name":name,"panes":panes,"settings":settings})
}

impl Runner<'_> {
    pub(super) fn list_layouts(&self) -> Result<Option<Reply>, Reply> {
        let Some(list) = LIST.get().filter(|_| self.config.store_dir.is_absolute()) else {
            return Ok(None);
        };
        self.config
            .check(&["layout".into(), "list".into()])
            .map_err(|_| {
                Reply::fail(
                    "access_denied",
                    "This session cannot list saved layouts.",
                    "layout.list",
                )
            })?;
        let (layouts, stdout) = list().map_err(|e| {
            let code = if e.kind() == io::ErrorKind::PermissionDenied {
                "access_denied"
            } else {
                "read_failed"
            };
            Reply::fail(
                code,
                &format!("Cannot list saved layouts. {e}"),
                "layout.list",
            )
        })?;
        let mut data = json!({"layouts":layouts,"stdout":stdout,"stderr":"","cli_status":0});
        if let Some(masker) = self.masker {
            crate::vault::mask::mask_json_value(&mut data, masker);
        }
        Ok(Some(Reply::ok(data)))
    }

    pub fn records(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if name != "layout.show" {
            return self.search_logs(x);
        }
        let layout = x["name"].as_str().unwrap();
        let args = ["layout".into(), "_show".into(), layout.into()];
        let text = if let Some(read) = READER.get().filter(|_| self.config.store_dir.is_absolute())
        {
            self.config.check(&args).map_err(|_| {
                Reply::fail(
                    "access_denied",
                    "This session cannot inspect layouts.",
                    name,
                )
            })?;
            read(layout).map_err(read_error)?
        } else {
            self.command(&args, None, name)?.stdout
        };
        let mut data = summary(layout, &text);
        if let Some(masker) = self.masker {
            crate::vault::mask::mask_json_value(&mut data, masker);
        }
        Ok(Reply::ok(data))
    }
}
