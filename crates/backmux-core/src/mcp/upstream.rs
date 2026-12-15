//! Lazy stdio MCP upstream client pool.
//!
//! Spawns registered upstream MCP servers on first use, injects decrypted
//! vault secrets into the child process environment only, caches `tools/list`,
//! and masks all tool outputs through `SecretMasker`.

use std::collections::HashMap;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::protocol::{JsonRpcId, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use crate::mcp::registry::{McpError, McpRegistry, McpServerEntry};
use crate::mcp::MCP_PROTOCOL_VERSION;
use crate::vault::mask::{mask_json_value, SecretMasker};
use crate::vault::Vault;
use crate::MAX_LINE_BYTES;

/// Default per-call timeout for upstream MCP requests (30s).
pub(crate) use crate::api::DEFAULT_CALL_TIMEOUT;
/// Maximum allowed per-call timeout (600s).
pub(crate) use crate::api::MAX_CALL_TIMEOUT;

struct UpstreamConn {
    child: Child,
    stdout: ChildStdout,
    read_buf: Vec<u8>,
    writer: ChildStdin,
    next_id: i64,
    cached_tools: Option<Vec<Value>>,
}

impl UpstreamConn {
    fn spawn(entry: &McpServerEntry, vault: Option<&Vault>) -> Result<Self, McpError> {
        let mut cmd = Command::new(&entry.command);
        cmd.args(&entry.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        for (k, v) in &entry.env {
            cmd.env(k, v);
        }

        // Resolve secret_refs into child environment only.
        for (env_var, secret_name) in &entry.secret_refs {
            let Some(v) = vault else {
                return Err(McpError::Upstream(format!(
                    "server '{}' requires secret '{}' for {}, but no vault is open",
                    entry.name, secret_name, env_var
                )));
            };
            let Some(val) = v.get(secret_name) else {
                return Err(McpError::Upstream(format!(
                    "server '{}' requires missing vault secret '{}' for {}",
                    entry.name, secret_name, env_var
                )));
            };
            cmd.env(env_var, val);
        }

        let mut child = cmd.spawn().map_err(|e| {
            McpError::Upstream(format!(
                "failed to spawn MCP server '{}' ({}): {e}",
                entry.name, entry.command
            ))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Upstream("upstream stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Upstream("upstream stdout unavailable".to_string()))?;
        #[cfg(unix)]
        {
            let fd = stdout.as_raw_fd();
            // SAFETY: valid fd owned by `stdout`.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
            }
        }

        let mut conn = Self {
            child,
            stdout,
            read_buf: Vec::new(),
            writer: stdin,
            next_id: 1,
            cached_tools: None,
        };
        conn.initialize()?;
        Ok(conn)
    }

    fn alloc_id(&mut self) -> JsonRpcId {
        let id = self.next_id;
        self.next_id += 1;
        JsonRpcId::Number(id)
    }

    fn send_json<T: serde::Serialize>(&mut self, msg: &T) -> Result<(), McpError> {
        let line = serde_json::to_string(msg).map_err(|e| McpError::Json(e.to_string()))?;
        self.writer
            .write_all(line.as_bytes())
            .and_then(|_| self.writer.write_all(b"\n"))
            .and_then(|_| self.writer.flush())
            .map_err(|e| McpError::Io(e.to_string()))
    }

    fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let timeout = timeout.min(MAX_CALL_TIMEOUT);
        let deadline = Instant::now() + timeout;
        let id = self.alloc_id();
        let req = JsonRpcRequest::new(id.clone(), method, params);
        self.send_json(&req)?;

        loop {
            let Some(line) = self.read_line_until(deadline)? else {
                return Err(McpError::Io("upstream MCP server closed stdout".to_string()));
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: Value =
                serde_json::from_str(trimmed).map_err(|e| McpError::Json(e.to_string()))?;
            // Skip notifications (no `id`) and server-to-client requests (have `method`).
            if val.get("id").is_none() || val.get("method").is_some() {
                continue;
            }
            let resp: JsonRpcResponse =
                serde_json::from_value(val).map_err(|e| McpError::Json(e.to_string()))?;
            if resp.id != id {
                continue;
            }
            if let Some(err) = resp.error {
                return Err(McpError::Upstream(format!(
                    "RPC error ({}): {}",
                    err.code, err.message
                )));
            }
            return Ok(resp.result.unwrap_or(Value::Null));
        }
    }

    fn take_buffered_line(&mut self) -> Result<Option<String>, McpError> {
        if let Some(pos) = self.read_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = self.read_buf.drain(..=pos).collect();
            let s = String::from_utf8(line_bytes)
                .map_err(|_| McpError::Io("upstream MCP server emitted invalid UTF-8".to_string()))?;
            return Ok(Some(s));
        }
        Ok(None)
    }

    /// Reads one newline-delimited UTF-8 line enforcing `deadline` across the
    /// entire read (including partial lines that arrive slowly without `\n`).
    fn read_line_until(&mut self, deadline: Instant) -> Result<Option<String>, McpError> {
        if let Some(line) = self.take_buffered_line()? {
            return Ok(Some(line));
        }
        let mut chunk = [0u8; 8192];
        loop {
            match self.stdout.read(&mut chunk) {
                Ok(0) => {
                    if self.read_buf.is_empty() {
                        return Ok(None);
                    }
                    let rest = std::mem::take(&mut self.read_buf);
                    let s = String::from_utf8(rest).map_err(|_| {
                        McpError::Io("upstream MCP server emitted invalid UTF-8".to_string())
                    })?;
                    return Ok(Some(s));
                }
                Ok(n) => {
                    if self.read_buf.len() + n > MAX_LINE_BYTES {
                        return Err(McpError::Io(format!(
                            "upstream MCP line exceeds maximum size of {MAX_LINE_BYTES} bytes"
                        )));
                    }
                    self.read_buf.extend_from_slice(&chunk[..n]);
                    if let Some(line) = self.take_buffered_line()? {
                        return Ok(Some(line));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    self.wait_readable(deadline)?;
                }
                Err(e) => return Err(McpError::Io(e.to_string())),
            }
        }
    }

    fn wait_readable(&self, deadline: Instant) -> Result<(), McpError> {
        #[cfg(unix)]
        {
            loop {
                let now = Instant::now();
                if now >= deadline {
                    return Err(McpError::Io("upstream MCP server timed out".to_string()));
                }
                let rem_ms = (deadline - now).as_millis().min(i32::MAX as u128) as i32;
                let mut pfd = libc::pollfd {
                    fd: self.stdout.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
                if rc > 0 {
                    return Ok(());
                }
                if rc == 0 {
                    return Err(McpError::Io("upstream MCP server timed out".to_string()));
                }
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(McpError::Io(format!("poll failed on upstream stdout: {err}")));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = deadline;
            Ok(())
        }
    }

    fn initialize(&mut self) -> Result<(), McpError> {
        let _ = self.request(
            "initialize",
            Some(json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "backmux", "version": "0.1.0" }
            })),
            DEFAULT_CALL_TIMEOUT,
        )?;
        let notif = JsonRpcNotification::new("notifications/initialized", None);
        self.send_json(&notif)?;
        Ok(())
    }

    fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        if let Some(cached) = &self.cached_tools {
            return Ok(cached.clone());
        }
        let res = self.request("tools/list", Some(json!({})), DEFAULT_CALL_TIMEOUT)?;
        let tools = res
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.cached_tools = Some(tools.clone());
        Ok(tools)
    }

    fn call_tool(
        &mut self,
        tool_name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        self.request(
            "tools/call",
            Some(json!({
                "name": tool_name,
                "arguments": arguments
            })),
            timeout,
        )
    }
}

impl Drop for UpstreamConn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Pool of lazily spawned upstream MCP servers.
pub struct UpstreamPool {
    registry: std::sync::Arc<McpRegistry>,
    conns: HashMap<String, UpstreamConn>,
}

impl UpstreamPool {
    pub fn new(registry: McpRegistry) -> Self {
        Self::from_snapshot(std::sync::Arc::new(registry))
    }

    pub(super) fn from_snapshot(registry: std::sync::Arc<McpRegistry>) -> Self {
        Self {
            registry,
            conns: HashMap::new(),
        }
    }

    pub fn registry(&self) -> &McpRegistry {
        &self.registry
    }

    fn get_or_spawn(
        &mut self,
        server_name: &str,
        vault: Option<&Vault>,
    ) -> Result<&mut UpstreamConn, McpError> {
        if !self.conns.contains_key(server_name) {
            let entry = self
                .registry
                .get(server_name)
                .ok_or_else(|| McpError::NotFound(server_name.to_string()))?
                .clone();
            let conn = UpstreamConn::spawn(&entry, vault)?;
            self.conns.insert(server_name.to_string(), conn);
        }
        self.conns
            .get_mut(server_name)
            .ok_or_else(|| McpError::NotFound(server_name.to_string()))
    }

    pub fn list_tools(
        &mut self,
        server_name: &str,
        vault: Option<&Vault>,
        masker: &SecretMasker,
    ) -> Result<Vec<Value>, McpError> {
        let res = self.get_or_spawn(server_name, vault)?.list_tools();
        match res {
            Ok(mut tools) => {
                for tool in &mut tools {
                    mask_json_value(tool, masker);
                }
                Ok(tools)
            }
            Err(e) => {
                if matches!(e, McpError::Io(_)) {
                    self.conns.remove(server_name);
                }
                Err(mask_mcp_error(e, masker))
            }
        }
    }

    pub fn call_tool(
        &mut self,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
        vault: Option<&Vault>,
        masker: &SecretMasker,
    ) -> Result<Value, McpError> {
        self.call_tool_with_timeout(
            server_name,
            tool_name,
            arguments,
            vault,
            masker,
            DEFAULT_CALL_TIMEOUT,
        )
    }

    pub fn call_tool_with_timeout(
        &mut self,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
        vault: Option<&Vault>,
        masker: &SecretMasker,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let res = self
            .get_or_spawn(server_name, vault)?
            .call_tool(tool_name, arguments, timeout);
        match res {
            Ok(mut result) => {
                mask_json_value(&mut result, masker);
                Ok(result)
            }
            Err(e) => {
                if matches!(e, McpError::Io(_)) {
                    self.conns.remove(server_name);
                }
                Err(mask_mcp_error(e, masker))
            }
        }
    }
}

fn mask_mcp_error(err: McpError, masker: &SecretMasker) -> McpError {
    match err {
        McpError::Upstream(msg) => McpError::Upstream(masker.mask_str(&msg)),
        McpError::Io(msg) => McpError::Io(masker.mask_str(&msg)),
        McpError::Json(msg) => McpError::Json(masker.mask_str(&msg)),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Cursor;

    use rand::rngs::OsRng;
    use rand::RngCore;

    use crate::mcp::{McpServer, McpServerConfig};
    use crate::vault::machine_id::with_machine_id_override;

    #[test]
    fn dead_upstream_is_evicted_and_respawned_and_errors_are_masked() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-mcp-respawn-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        fs::create_dir_all(&dir).unwrap();
        let vault_path = dir.join("vault.bmv1");
        let reg_path = dir.join("mcp.json");
        let marker = dir.join("crashed_once");

        let crash_script = format!(
            "while IFS= read -r line; do case \"$line\" in \
             *'\"initialize\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{\"tools\":{{}}}}}}}}\\n' ;; \
             *'\"tools/call\"'*) id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([0-9]*\\).*/\\1/p'); \
               if [ ! -f \"{m}\" ]; then : > \"{m}\"; exit 1; fi; \
               case \"$line\" in \
                 *'\"fail_secret\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"error\":{{\"code\":-32000,\"message\":\"bad key %s\"}}}}\\n' \"$id\" \"$UPSTREAM_SECRET\" ;; \
                 *) printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{{\"%s\":\"ok\"}}}}\\n' \"$id\" \"$UPSTREAM_SECRET\" ;; \
               esac ;; \
             esac; done",
            m = marker.display()
        );

        with_machine_id_override("mcp-respawn-machine", || {
            let mut v = Vault::open(&vault_path).unwrap();
            v.set("api-tok", "tok_crash_secret_777").unwrap();
            drop(v);

            let mut reg = McpRegistry::default();
            let mut secret_refs = BTreeMap::new();
            secret_refs.insert("UPSTREAM_SECRET".to_string(), "api-tok".to_string());
            reg.add(McpServerEntry {
                name: "flaky".to_string(),
                command: "sh".to_string(),
                args: vec!["-c".to_string(), crash_script],
                env: BTreeMap::new(),
                secret_refs,
                tags: Vec::new(),
                description: "Flaky MCP".to_string(),
            })
            .unwrap();
            reg.save(&reg_path).unwrap();

            let mut server = McpServer::open(McpServerConfig {
                session_id: "s1".to_string(),
                registry_path: reg_path.clone(),
                vault_path: Some(vault_path.clone()),
                expose: Vec::new(),
            verbs: Vec::new(),
            store_dir:Default::default(),
            control: false,
            sandbox_admin:false,
                backmux_bin: "backmux".to_string(),
                caller_sandbox: Default::default(),
            })
            .unwrap();

            let input = [
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/ping","arguments":{}}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/ping","arguments":{}}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/fail_secret","arguments":{}}}}),
            ].iter().map(|v| format!("{v}\n")).collect::<String>();
            let mut out = Vec::new();
            server.run_streams(Cursor::new(input.as_bytes()), &mut out).unwrap();
            let resps: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            assert_eq!(resps.len(), 3);
            assert!(resps[0].get("error").is_some());
            assert_eq!(resps[1]["result"]["[secret:api-tok]"], "ok");
            let err_msg = resps[2]["error"]["message"].as_str().unwrap();
            assert!(err_msg.contains("[secret:api-tok]") && !err_msg.contains("tok_crash_secret_777"));
        });

        let _ = fs::remove_dir_all(&dir);
    }
}
