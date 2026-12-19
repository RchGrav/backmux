//! The host keeps broker attachments until release or disconnect. A prompt
//! and its steering requests share an attachment but own separate replies.
mod client;
mod harnesses;
mod peers;
mod router;
use super::{native::Runner, Host, Reply};
use crate::{
    acp::records::running_brokers,
    acp::{queue, server_pre_init::steering_advertised_in, sock},
    vault::mask::mask_json_value,
};
use client::Session;
use serde_json::{json, Value};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, Reply>;
pub(super) type Sessions = HashMap<String, Session>;

pub(super) fn failed(msg: impl ToString) -> Reply {
    Reply::fail("acp_error", &msg.to_string(), "acp")
}

fn turn_result(result: Result<Value>, broker: &str, session: &Value, steering: bool) -> Reply {
    let mut reply = match result {
        Ok(r) if steering => Reply::ok(json!({"result":r})),
        Ok(r) => Reply::ok(r),
        Err(r) => r,
    };
    reply.body["data"]["broker"] = json!(broker);
    reply.body["data"]["session"] = session.clone();
    reply
}

impl Runner<'_> {
    pub(super) fn agent_list(&self) -> Result<Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(failed("No local broker store."));
        }
        let brokers = running_brokers(store);
        let peers = peers::collect_peers(store, &brokers, self);
        let mut data = json!({"brokers": brokers, "peers": peers});
        if let Some(mask) = self.masker {
            mask_json_value(&mut data, mask);
        }
        Ok(Reply::ok(data))
    }
}

impl Host {
    pub(super) fn agent_call(&mut self, name: &str, x: &Value, background: bool) -> Result<Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(failed("No local broker store."));
        }
        let broker = x["broker"].as_str().unwrap();
        if broker.starts_with('-') || broker.contains('@') {
            return Err(failed("Select a local ACP broker."));
        }
        let runner = Runner::new(&self.config, Some(&self.masker));
        if matches!(
            name,
            "agent.events" | "agent.changes" | "agent.history" | "agent.release"
        ) {
            let process = match super::ProcessRef::try_from(broker.to_owned()) {
                Ok(id) => id,
                Err(_) => {
                    let (id, _) = runner.resolve(broker)?;
                    super::ProcessRef::try_from(id).map_err(failed)?
                }
            };
            if name == "agent.release" {
                let released = self.agents.remove(process.id()).is_some();
                return Ok(Reply::ok(json!({"broker":process,"released":released})));
            }
            let mut reply = super::agent_history::read(store, process, x, name, &self.masker)?;
            mask_json_value(&mut reply.body, &self.masker);
            return Ok(reply);
        }
        self.agents.retain(|_, client| !client.closed());
        // A broker join never changes its working directory. Only session/new
        // and status need the launch record once the socket is available.
        let direct = || {
            let process = super::ProcessRef::try_from(broker.to_owned()).ok()?;
            let path = sock::broker_socket_path(store, process.id()).ok()?;
            (self.agents.contains_key(process.id()) || path.exists()).then_some(process)
        };
        let info = if let Some(process) =
            direct().filter(|_| !matches!(name, "agent.status" | "agent.clear"))
        {
            json!({"id":process,"working":""})
        } else {
            runner.process_info(broker, "resolve")?
        };
        let id = info["id"]
            .as_str()
            .ok_or_else(|| failed("Missing broker ID."))?;
        if info["state"] == "exited" {
            let mut r = Reply::fail(
                "ended",
                "The broker has stopped. Read its saved sessions with agent.history.",
                "acp",
            );
            r.body["next"] = json!({"action":"agent.history","arguments":{"broker":id}});
            return Err(r);
        }
        let path = sock::broker_socket_path(store, id).map_err(failed)?;
        let cwd = &info["working"];
        if matches!(name, "agent.status" | "agent.options") {
            let mut observer = Session::connect(&path, self.masker.clone(), true)?;
            let meta = &observer.init["_meta"]["backmux"];
            if name == "agent.status" {
                let caps = observer
                    .init
                    .get("capabilities")
                    .unwrap_or(&observer.init["agentCapabilities"]);
                let reference = meta["segment"]
                    .as_u64()
                    .map(|seg| json!({"broker":id,"segment":seg,"sessionId":meta["sessionId"]}));
                return Ok(Reply::ok(json!({
                    "broker":id,"host":info["host"],"session":meta["sessionId"],"reference":reference,
                    "activities":meta["activities"],"gateway":meta["gateway"],
                    "controller":meta["controllerId"],"active_turns":meta["activeTurns"],
                    "protocol_version":observer.support.version, "capabilities":caps,
                    "session_methods":{"list":observer.support.list,"resume":observer.support.resume,
                        "load":observer.support.load,"close":observer.support.close,
                        "steer":observer.support.version==2 || steering_advertised_in(&observer.init)},
                    "mcp":meta.get("mcp").cloned().unwrap_or_else(|| json!({
                        "configured":meta["mcpConfigured"],"connected":null,"message_tool":null
                    })),"access":meta,
                    "queue_depth":queue::read_queued_msgs(store,id).ok().map(|v|v.len())
                })));
            }
            observer.join(None, cwd)?;
            return Ok(Reply::ok(observer.joined));
        }
        if !self.agents.contains_key(id) {
            let mut client = if let Some(ms) = x["read_timeout_ms"].as_u64() {
                Session::connect_with_timeout(
                    &path, self.masker.clone(), false, std::time::Duration::from_millis(ms),
                )?
            } else {
                Session::connect(&path, self.masker.clone(), false)?
            };
            client.join(x["session"].as_str(), cwd)?;
            self.agents.insert(id.into(), client);
        } else if name == "agent.resume" {
            self.agents
                .get_mut(id)
                .unwrap()
                .join(x["session"].as_str(), cwd)?
        }
        let client = self.agents.get_mut(id).unwrap();
        let sid = client.session();
        let result = match name {
            "policy.apply" => {
                if !self.config.control {
                    return Err(failed("Policy management requires a control session."));
                }
                client.call(
                    "_backmux/set_policy",
                    json!({"mode":x["mode"],"name":x["name"]}),
                )?
            }
            "agent.attach" => client.call("_backmux/take_control", json!({}))?,
            "agent.resume" => client.joined.clone(),
            "agent.discover" => {
                let page = client.discover(x)?;
                let mut reply = Reply::ok(page.clone());
                if let Some(cursor) = page["nextCursor"].as_str() {
                    let mut args = x.clone();
                    args["cursor"] = json!(cursor);
                    reply.body["next"] = json!({"action":name,"arguments":args});
                }
                return Ok(reply);
            }
            "agent.cancel" => {
                let mut data = json!({"broker":id,"session":sid});
                if let Some(activity)=x.get("activity") {
                    client.cancel_activity(activity)?;
                    data["activity"]=activity.clone();
                } else {
                    client.cancel()?;
                }
                return Ok(Reply::new("accepted", data));
            }
            "agent.close" if !client.support.close => return Err(failed("The harness does not support session/close. Use agent.release to detach this client.")),
            "agent.close" => client.call("session/close", json!({"sessionId":sid}))?,
            "agent.clear" => {
                let r = client.call(
                    "session/new",
                    json!({"cwd":cwd,"mcpServers":[],"_meta":{"backmux":{"replace":true}}}),
                )?;
                client.joined = r.clone();
                client.init["_meta"]["backmux"]["sessionId"] = r["sessionId"].clone();
                r
            }
            "agent.configure" => client.configure(x["key"].as_str().unwrap(),&x["value"])?,
            "agent.prompt" | "agent.steer" => {
                let binding = runner.bind_turn(name, id, &sid);
                let params = json!({"sessionId":sid,"prompt":[{"type":"text","text":x["text"]}]});
                let steering = name == "agent.steer";
                if steering && client.support.version==1 {
                    if !steering_advertised_in(&client.init) {
                        return Err(failed("The harness did not advertise steering."));
                    }
                    let response = client.call("_session/steering",params)
                        .map(|result|Reply::ok(json!({"broker":id,"session":sid,"result":result})))
                        .unwrap_or_else(|r|r);
                    return Ok(super::tasks::finish(binding, name, response));
                } else {
                    if !steering && client.busy(){
                        return Err(failed("The session is busy. Wait for completion or use agent.steer if supported."));
                    }
                    if background {self.operations.capacity().map_err(failed)?;}
                    let request=client.request("session/prompt",params,!steering)?;
                    if background {
                        let owner=id.to_owned();
                        let timeout=self.background_timeout;
                        let action = if steering { "agent.steer" } else { "agent.prompt" };
                        return self.start_operation(move |op| {
                            let reply = turn_result(request.wait(Some((op,timeout))), &owner,&sid,steering);
                            super::tasks::finish(binding, action, reply)
                        }).map_err(failed);
                    }
                    let reply = turn_result(request.wait(None),id,&sid,steering);
                    return Ok(super::tasks::finish(binding, name, reply));
                }
            }
            _ => return Err(failed("Unknown ACP operation.")),
        };
        let current = client.session();
        if name == "agent.close" {
            self.agents.remove(id);
        }
        Ok(Reply::ok(
            json!({"broker":id,"session":current,"result":result}),
        ))
    }
}
