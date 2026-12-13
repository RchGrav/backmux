use super::{actions::Reply, native::Runner};
use serde_json::{json, Value};

impl Runner<'_> {
    pub fn records(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let fail = |msg: &str| Reply::fail("invalid_operand", msg, name);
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
        let (id, _) = self.resolve(x["target"].as_str().unwrap())?;
        let private = |runner: &Self, argv: &[String], input: Option<&str>| {
            runner
                .execute(argv, input)
                .map_err(|e| Reply::fail("transport", &e.to_string(), name))?
                .checked(name)
        };
        if name == "recording.peek" {
            if id.contains('@') {
                return Err(fail("Select a local recording."));
            }
            let format = x["format"].as_str().unwrap_or("json");
            let reader = Runner {
                frame: true,
                ..*self
            };
            let out = private(
                &reader,
                &[
                    "mcp".into(),
                    "_recording".into(),
                    id.clone(),
                    x["run"].to_string(),
                    x["at_ms"].to_string(),
                    format.into(),
                ],
                None,
            )?;
            let mut data: Value = serde_json::from_str(out.metadata.as_deref().unwrap_or(""))
                .map_err(|_| fail("Invalid recording metadata."))?;
            data["target"] = json!(id);
            data["run"] = x["run"].clone();
            data["format"] = json!(format);
            if format == "json" {
                data["lines"] = json!(out.stdout.lines().collect::<Vec<_>>())
            } else if format != "png" {
                data["text"] = json!(out.stdout)
            }
            let mut r = Reply::ok(data);
            r.image = out.image;
            return Ok(r);
        }
        let out = self.command(&["logs".into(), id.clone()], None, name)?;
        let text = format!("{}{}", out.stdout, out.stderr);
        let position = |s: &str| {
            s.parse::<usize>()
                .ok()
                .filter(|n| *n <= text.len() && (*n == 0 || text.as_bytes()[*n - 1] == b'\n'))
                .map(|n| n.to_string())
                .ok_or_else(|| fail("Invalid line offset."))
        };
        let mut argv = vec![
            "mcp".into(),
            "_filter".into(),
            x["query"].as_str().unwrap_or("").into(),
            position(x["cursor"].as_str().unwrap_or("0"))?,
            x["limit"].as_u64().unwrap_or(50).to_string(),
        ];
        if let Some(lines) = x["exclude"].as_array() {
            if lines.len() > 8 {
                return Err(fail("Use at most eight exclusions."));
            }
            for line in lines {
                argv.push(position(
                    line.as_str()
                        .unwrap()
                        .strip_prefix("line-")
                        .ok_or_else(|| fail("Use a returned line ID."))?,
                )?)
            }
        }
        let mut page = private(self, &argv, Some(&text))?.json()?;
        // A short line can have no terms for the similarity filter.
        if let Some(exclude) = x["exclude"].as_array() {
            if let Some(lines) = page["lines"].as_array_mut() {
                lines.retain(|line| !exclude.contains(&line["id"]));
            }
        }
        page["target"] = json!(id);
        page["filter"] = json!({"query":x["query"],"exclude":x["exclude"]});
        let cursor = page.as_object_mut().unwrap().remove("cursor").unwrap();
        let mut r = Reply::ok(page);
        r.body["cursor"] = cursor;
        Ok(r)
    }
}
