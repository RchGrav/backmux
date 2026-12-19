//! Observe the local session MCP server through an unregistered broker socket.
//! Its lifetime follows the stdio connection, including unexpected process exits.
//! Observation grants no authority and never joins or controls the ACP session.
use crate::acp::{server_client::ClientId, sock};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

const STATUS: &str = "_backmux/mcp_status";
const CONNECTED: &str = "_backmux/mcp_connected";
const LISTED: &str = "_backmux/mcp_listed";

#[derive(Default)]
pub(crate) struct Observations {
    pub remote: bool,
    // More than one server can be live during a reconnect.
    clients: HashMap<ClientId, bool>,
}

impl Observations {
    pub fn remove(&mut self, client: ClientId) {
        self.clients.remove(&client);
    }

    pub fn message_tool(&self) -> bool {
        self.clients.values().any(|listed| *listed)
    }

    pub fn status(&self, offered: Option<bool>) -> Value {
        json!({
            "configured": offered,
            "connected": (!self.remote).then_some(!self.clients.is_empty()),
            "message_tool": (!self.remote).then(|| self.message_tool()),
        })
    }

    pub fn handle(
        &mut self,
        client: ClientId,
        method: &str,
        offered: Option<bool>,
    ) -> Option<Value> {
        match method {
            STATUS => Some(self.status(offered)),
            CONNECTED | LISTED if !self.remote => {
                self.clients.insert(client, method == LISTED);
                Some(json!({}))
            }
            _ => None,
        }
    }
}

fn connect(store: &Path, broker: &str) -> Option<UnixStream> {
    let path = sock::broker_socket_path(store, broker).ok()?;
    let stream = sock::connect_unix_socket_io(&path).ok()?;
    let timeout = Some(Duration::from_millis(200));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    Some(stream)
}

fn request(stream: &mut UnixStream, method: &str) -> Option<Value> {
    writeln!(
        stream,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":method})
    )
    .ok()?;
    let mut reply = String::new();
    BufReader::new(stream.take(1024))
        .read_line(&mut reply)
        .ok()?;
    let value: Value = serde_json::from_str(&reply).ok()?;
    (value["id"] == 1).then(|| value["result"].clone())
}

pub(crate) fn status(store: &Path, broker: &str) -> Option<Value> {
    let result = request(&mut connect(store, broker)?, STATUS)?;
    result.is_object().then_some(result)
}

#[derive(Default)]
pub(crate) struct Reporter {
    stream: Option<UnixStream>,
    listed: bool,
}

impl Reporter {
    pub fn report(&mut self, store: &Path, broker: &str, listed: bool) {
        if self.listed || (self.stream.is_some() && !listed) {
            return;
        }
        let Some(mut stream) = self.stream.take().or_else(|| connect(store, broker)) else {
            return;
        };
        let method = if listed { LISTED } else { CONNECTED };
        if request(&mut stream, method).is_some_and(|v| v.is_object()) {
            self.stream = Some(stream);
            self.listed = listed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_connections_track_tool_discovery_separately() {
        let mut obs = Observations::default();
        assert_eq!(obs.status(Some(false))["connected"], false);
        assert_eq!(obs.status(Some(true))["connected"], false);
        obs.handle(10, CONNECTED, None);
        assert_eq!(obs.status(None)["connected"], true);
        assert!(obs.status(None)["configured"].is_null());
        obs.handle(10, LISTED, Some(true));
        obs.handle(11, CONNECTED, Some(true));
        assert!(obs.message_tool());
        obs.remove(10);
        assert!(!obs.message_tool());
        assert_eq!(obs.status(Some(true))["connected"], true);
        obs.remove(11);
        assert_eq!(obs.status(Some(true))["connected"], false);
    }

    #[test]
    fn remote_observation_is_unknown() {
        let mut obs = Observations {
            remote: true,
            ..Default::default()
        };
        assert_eq!(obs.handle(10, LISTED, Some(true)), None);
        assert!(!obs.message_tool());
        assert_eq!(
            obs.status(Some(true)),
            json!({
                "configured": true, "connected": null, "message_tool": null
            })
        );
    }
}
