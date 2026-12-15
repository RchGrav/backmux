//! One sequential MCP conversation over child pipes. The caller owns the
//! process and decides how to stop it on disconnect.
use super::{registry::McpError, MCP_PROTOCOL_VERSION};
use crate::acp::protocol::{JsonRpcId, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use crate::{
    api::{DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT},
    events::Notification,
    MAX_LINE_BYTES,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    os::fd::{AsFd, AsRawFd, RawFd},
    process::{Child, ChildStdin, ChildStdout},
    time::{Duration, Instant},
};

pub(crate) struct StdioClient {
    stdout: BufReader<ChildStdout>,
    writer: ChildStdin,
    next_id: i64,
    line_limit: usize,
    cancel: Option<Notification>,
}

impl StdioClient {
    pub(crate) fn open(child: &mut Child, cancel: Option<Notification>) -> Result<Self, McpError> {
        let writer = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Io("MCP stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Io("MCP stdout unavailable".into()))?;
        for fd in [stdout.as_raw_fd(), writer.as_raw_fd()] {
            // Each descriptor belongs to this client. Only the local ends become nonblocking.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                    return Err(McpError::Io(std::io::Error::last_os_error().to_string()));
                }
            }
        }
        Ok(Self {
            stdout: BufReader::new(stdout),
            writer,
            next_id: 1,
            line_limit: MAX_LINE_BYTES,
            cancel,
        })
    }

    fn alloc_id(&mut self) -> JsonRpcId {
        let id = self.next_id;
        self.next_id += 1;
        JsonRpcId::Number(id)
    }

    fn send_json<T: serde::Serialize>(
        &mut self,
        msg: &T,
        deadline: Instant,
    ) -> Result<(), McpError> {
        let line = serde_json::to_string(msg).map_err(|e| McpError::Json(e.to_string()))?;
        let mut line = line.into_bytes();
        line.push(b'\n');
        let mut bytes = &line[..];
        while !bytes.is_empty() {
            self.wait_ready(self.writer.as_raw_fd(), libc::POLLOUT, deadline)?;
            match self.writer.write(bytes) {
                Ok(0) => return Err(McpError::Io("MCP input closed".into())),
                Ok(n) => bytes = &bytes[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(McpError::Io(e.to_string())),
            }
        }
        Ok(())
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let timeout = timeout.min(MAX_CALL_TIMEOUT);
        let deadline = Instant::now() + timeout;
        let id = self.alloc_id();
        let req = JsonRpcRequest::new(id.clone(), method, params);
        self.send_json(&req, deadline)?;

        loop {
            if Instant::now() >= deadline {
                return Err(McpError::Io("upstream MCP server timed out".into()));
            }
            let Some(line) = self.read_line_until(deadline)? else {
                return Err(McpError::Io(
                    "upstream MCP server closed stdout".to_string(),
                ));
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

    /// Scan each incoming byte once. Bytes after the delimiter belong to
    /// the next reply, even when both frames arrived in the same read.
    fn read_line_until(&mut self, deadline: Instant) -> Result<Option<String>, McpError> {
        let mut line = Vec::new();
        loop {
            if self.stdout.buffer().is_empty() {
                self.wait_ready(self.stdout.get_ref().as_raw_fd(), libc::POLLIN, deadline)?;
            }
            let buf = match self.stdout.fill_buf() {
                Ok([]) if line.is_empty() => return Ok(None),
                Ok([]) => break,
                Ok(buf) => buf,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(McpError::Io(e.to_string())),
            };
            let newline = buf.iter().position(|&b| b == b'\n');
            let count = newline.map_or(buf.len(), |n| n + 1);
            let limit = self.line_limit;
            if line.len() + count > limit {
                return Err(McpError::Io(format!(
                    "upstream MCP line exceeds maximum size of {limit} bytes"
                )));
            }
            line.extend_from_slice(&buf[..count]);
            self.stdout.consume(count);
            if newline.is_some() {
                break;
            }
        }
        String::from_utf8(line)
            .map(Some)
            .map_err(|_| McpError::Io("upstream MCP server emitted invalid UTF-8".into()))
    }

    fn wait_ready(
        &self,
        fd: RawFd,
        events: libc::c_short,
        deadline: Instant,
    ) -> Result<(), McpError> {
        let mut fds = [
            libc::pollfd {
                fd,
                events,
                revents: 0,
            },
            libc::pollfd {
                fd: self.cancel.as_ref().map_or(-1, |n| n.as_fd().as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(McpError::Io("upstream MCP server timed out".into()));
            }
            let ms = remaining
                .as_nanos()
                .div_ceil(1_000_000)
                .min(i32::MAX as u128) as i32;
            // The connection owns both pipes for the duration of the wait.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
            if rc > 0 {
                if fds[1].revents != 0 {
                    return Err(McpError::Io("MCP request cancelled".into()));
                }
                return Ok(());
            }
            if rc == 0 {
                return Err(McpError::Io("upstream MCP server timed out".into()));
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(McpError::Io(e.to_string()));
            }
        }
    }

    pub(crate) fn initialize(&mut self) -> Result<(), McpError> {
        self.handshake(MCP_PROTOCOL_VERSION).map(|_| ())
    }

    pub(super) fn initialize_structured(&mut self, limit: usize) -> Result<(), McpError> {
        let version = "2025-06-18";
        if self.handshake(version)?["protocolVersion"] == version {
            self.line_limit = limit;
        }
        Ok(())
    }

    fn handshake(&mut self, version: &str) -> Result<Value, McpError> {
        let result = self.request(
            "initialize",
            Some(json!({
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": { "name": "backmux", "version": "0.1.0" }
            })),
            DEFAULT_CALL_TIMEOUT,
        )?;
        let notif = JsonRpcNotification::new("notifications/initialized", None);
        self.send_json(&notif, Instant::now() + DEFAULT_CALL_TIMEOUT)?;
        Ok(result)
    }

    pub(crate) fn call_tool(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn server(script: &str) -> Child {
        Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    #[test]
    fn notification_and_reply_in_one_write() {
        let mut child = server(
            r#"read -r line
printf '%s\n%s\n' '{"jsonrpc":"2.0","method":"notice"}' '{"jsonrpc":"2.0","id":1,"result":"received"}'"#,
        );
        let mut client = StdioClient::open(&mut child, None).unwrap();
        let result = client.request("ping", None, DEFAULT_CALL_TIMEOUT);
        assert!(child.wait().unwrap().success());
        assert_eq!(result.unwrap(), "received");
    }

    #[test]
    fn deadline_includes_writing_to_a_server_that_does_not_read() {
        // A stopped child holds both pipes open until the parent reaps it.
        let mut child = server("kill -STOP $$");
        let mut client = StdioClient::open(&mut child, None).unwrap();
        let payload = json!({"value":"x".repeat(2*1024*1024)});
        let result = client.request("ping", Some(payload), Duration::from_millis(100));
        let _ = child.kill();
        child.wait().unwrap();
        assert!(result.unwrap_err().to_string().contains("timed out"));
    }
}
