use super::{actions::Reply, native::Runner};
use serde_json::{json, Value};

impl Runner<'_> {
    pub fn records(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if name == "layout.show" {
            let out = self.command(
                &[
                    "layout".into(),
                    "_show".into(),
                    x["name"].as_str().unwrap().into(),
                ],
                None,
                name,
            )?;
            let mut panes = vec![];
            let mut settings = vec![];
            for line in out.stdout.lines() {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                match fields.as_slice() {
                    ["pane", place, label, rest @ ..] => {
                        panes.push(json!({"home":place,"name":label,"id":rest.first()}))
                    }
                    ["from", place, owner, label, rest @ ..] => panes
                        .push(json!({"home":place,"machine":owner,"name":label,"id":rest.first()})),
                    _ => settings.push(line),
                }
            }
            return Ok(Reply::ok(
                json!({"name":x["name"],"panes":panes,"settings":settings}),
            ));
        }
        self.search_logs(x)
    }
}
