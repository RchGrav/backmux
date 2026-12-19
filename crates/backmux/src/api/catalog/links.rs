//! Each binding names an input argument and its source in a successful
//! reply. Links describe values, never authority to use a reference.
use super::{super::peer::routes_to_owner, Config};
use serde_json::{json, Value};

impl Config {
    pub(super) fn result_links(&self, source: &Value) -> Vec<Value> {
        let name = source["name"].as_str().unwrap();
        let carries_owner = self.control && routes_to_owner(source);
        let mut links = Vec::new();
        let mut link = |action: &str, lifetime: &str, arguments: Value| {
            if let Ok(destination) = self.action(action) {
                let mut item = json!({"action":action,"lifetime":lifetime,"arguments":arguments});
                if carries_owner {
                    if routes_to_owner(destination) {
                        item["optionalArguments"] = json!({"machine":"data.machine"});
                    } else {
                        item["scope"] = json!("local");
                    }
                }
                links.push(item);
            }
        };
        match name {
            "request.submit" => link("request.read", "request", json!({"id":"request.id"})),
            "request.read" => link("wait", "execution", json!({"target":"data.result.data.execution"})),
            "todo.create" | "todo.update" | "todo.list" | "todo.status" => {
                let id = if matches!(name, "todo.list" | "todo.status") { "data.issues[].id" } else { "data.issue.id" };
                link("todo.show", "project", json!({"id":id}));
                link("todo.runs", "project", json!({"id":id}));
            }
            "issue.create" | "issue.update" | "issue.list" => {
                let id = if name == "issue.list" { "data.issues[].id" } else { "data.issue.id" };
                link("issue.show", "project", json!({"id":id}));
            }
            "task.inbox" => {
                for action in ["task.select","task.activity"] {
                    link(action,"project",json!({"task":"data.events[].task.id"}));
                }
                link("message.received","process",json!({
                    "target":"data.events[].detail.delivery.process",
                    "id":"data.events[].detail.delivery.id"
                }));
            }
            "task.respond" => link("task.activity","project",json!({"task":"data.task.id","after":"data.revision","handoff":"data.handoff"})),
            "task.create" | "task.current" | "task.select" | "task.list" | "task.activity" => {
                let id = if name == "task.list" { "data.tasks[].id" } else { "data.task.id" };
                for action in ["task.select", "task.activity", "task.leave"] {
                    link(action, "project", json!({"task":id}));
                }
            }
            "script.run" => {
                for action in ["script.resume", "script.discard"] {
                    link(action, "checkpoint", json!({"checkpoint":"data.checkpoint"}));
                }
            }
            "mcp.add" | "mcp.rm" => link("mcp.list", "registry", json!({})),
            "agent.install" => link(
                "agent.auth",
                "machine",
                json!({"machine":"data.machine","harness":"data.harness"}),
            ),
            "remote.check" => link("remote.link", "machine", json!({"machine":"data.machine"})),
            "remote.link" => link(
                "remote.unlink",
                "machine",
                json!({"machine":"data.machine"}),
            ),
            "remote.list" => link(
                "remote.color",
                "machine",
                json!({"machine":"data.machines[].machine"}),
            ),
            "remote.add" | "remote.unlink" | "remote.rename" => {
                link("remote.color", "machine", json!({"machine":"data.machine"}))
            }
            "message.send" | "agent.delegate" => {
                link(
                    "message.received",
                    "process",
                    json!({"target":"data.delivery.process","id":"data.delivery.id"}),
                );
                if name == "agent.delegate" {
                    link("task.activity","project",json!({"task":"task.id","after":"task.event","handoff":"task.event"}));
                    link("agent.attach", "process", json!({"broker":"data.broker"}));
                }
            }
            "message.received" => link(
                "message.received",
                "process",
                json!({"target":"data.process","id":"data.messages[].id"}),
            ),
            "agent.start" => {
                link("agent.attach", "process", json!({"broker":"data.broker"}));
                link(
                    "process.observe",
                    "process",
                    json!({"target":"data.broker"}),
                );
            }
            "record.launch" | "record.relaunch" => {
                link("record.show", "record", json!({"target":"data.recipe"}));
                link(
                    "process.observe",
                    "process",
                    json!({"target":"data.process"}),
                );
                link("wait", "execution", json!({"target":"data.execution"}));
            }
            "logs.read" | "logs.search" => {
                let next = if name == "logs.read" {
                    "logs.search"
                } else {
                    "logs.read"
                };
                link(next, "process", json!({"target":"data.process"}));
                link(next, "execution", json!({"target":"data.execution"}));
                link("wait", "execution", json!({"target":"data.execution"}));
            }
            "process.list" => link(
                "process.observe",
                "process",
                json!({"target":"data.records[].id"}),
            ),
            "process.info" | "process.inspect" | "process.stats" | "process.ports"
            | "process.top" => {
                link(
                    "process.observe",
                    "process",
                    json!({"target":"data.process"}),
                );
                link("wait", "execution", json!({"target":"data.execution"}));
            }
            "record.list" => link(
                "record.show",
                "record",
                json!({"target":"data.records[].id"}),
            ),
            "record.unsave" | "record.protect" | "record.unprotect" => {
                link("record.show", "record", json!({"target":"data.process"}))
            }
            "process.save" | "process.rename" | "process.set" | "process.unset" => link(
                "process.observe",
                "process",
                json!({"target":"data.process"}),
            ),
            "process.create" => {
                for action in ["process.observe", "process.start"] {
                    link(action, "process", json!({"target":"data.process"}));
                }
            }
            "process.start" | "process.restart" | "process.recall" | "process.launch"
            | "process.end" | "process.stop" | "process.kill" | "process.observe" | "wait" => {
                link("wait", "execution", json!({"target":"data.execution"}));
            }
            "pane.open" | "shell.open" | "interface.open" | "viewer.open" => {
                link("pane.list", "terminal", json!({"terminal":"data.terminal"}));
                link(
                    "process.observe",
                    "process",
                    json!({"target":"data.process"}),
                );
                link("wait", "execution", json!({"target":"data.execution"}));
            }
            "config.set" | "config.unset" => {
                link("config.get", "setting", json!({"setting":"data.setting"}))
            }
            "layout.rename" => link("layout.show", "layout", json!({"name":"data.name"})),
            "layout.list" => link(
                "layout.show",
                "layout",
                json!({"name":"data.layouts[].name"}),
            ),
            "operation.read" | "operation.cancel" => {
                link(
                    "operation.read",
                    "operation",
                    json!({"id":"data.id","cursor":"cursor"}),
                );
                if name == "operation.read" {
                    link("operation.cancel", "operation", json!({"id":"data.id"}));
                }
            }
            "project.current" => link("history.list", "history", json!({})),
            "history.list" => {
                for action in ["history.read", "history.context"] {
                    link(action, "history", json!({"session":"data.sessions[].id"}));
                }
            }
            "history.search" => {
                link(
                    "recording.reconstruct",
                    "recording",
                    json!({"occurrence":"data.matches[].occurrence"}),
                );
                link(
                    "history.read",
                    "history",
                    json!({"session":"data.matches[].session","offset":"data.matches[].message"}),
                );
            }
            "recording.search.open" | "recording.search.restore" | "recording.search.read" => {
                link(
                    "recording.search.read",
                    "search",
                    json!({"id":"data.id","cursor":"cursor"}),
                );
                link("recording.search.close", "search", json!({"id":"data.id"}));
                if name == "recording.search.read" {
                    link("recording.search.save", "search", json!({"id":"data.id"}));
                    link(
                        "recording.reconstruct",
                        "recording",
                        json!({"occurrence":"data.rows[].occurrence"}),
                    );
                }
            }
            "recording.search.save" => link(
                "recording.search.restore",
                "recording",
                json!({"bookmark":"data.bookmark"}),
            ),
            "agent.list" => {
                link("agent.status", "process", json!({"broker":"data.brokers[]"}));
                link("process.observe", "process", json!({"target":"data.peers[].id"}));
            }
            "agent.status" | "agent.history" | "agent.events" | "agent.changes" => {
                let reference = if name == "agent.history" {
                    "data.sessions[]"
                } else {
                    "data.reference"
                };
                for action in ["agent.events", "agent.changes"] {
                    link(
                        action,
                        "session",
                        json!({"broker":"data.broker","reference":reference}),
                    );
                }
            }
            _ => {}
        }
        if matches!(
            name,
            "process.launch" | "process.start" | "process.restart" | "process.recall"
                | "process.observe" | "wait" | "pane.open"
        ) {
            for action in ["logs.read", "logs.search"] {
                link(action, "execution", json!({"target":"data.execution"}));
            }
        }
        if name == "process.observe" {
            for action in [
                "process.info",
                "process.inspect",
                "process.stats",
                "process.ports",
                "process.top",
            ] {
                link(action, "process", json!({"target":"data.id"}));
            }
        }
        if matches!(
            name,
            "process.launch"
                | "process.start"
                | "process.restart"
                | "process.observe"
                | "agent.start"
                | "pane.open"
        ) {
            for action in ["process.end", "process.stop", "process.kill"] {
                link(action, "execution", json!({"target":"data.execution"}));
            }
        }
        links
    }
}
