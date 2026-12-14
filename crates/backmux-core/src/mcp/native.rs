use super::{
    operations::Operation,
    upstream::{DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT},
    McpError, McpServerConfig,
};
use crate::vault::mask::{mask_json_value, MaskStream, SecretMasker};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub(super) struct Runner<'a> {
    pub config: &'a McpServerConfig,
    pub masker: Option<&'a SecretMasker>,
    pub operation: Option<&'a Arc<Operation>>,
    pub stream_masker: Option<&'a Arc<SecretMasker>>,
    pub exec_result: bool,
    pub probe: bool,
    pub timeout: Duration,
    pub broker_pid: Option<i64>,
    pub wait_result: bool,
    pub frame: bool,
    pub terminal_pid: Option<u32>,
    pub cwd: Option<&'a str>,
    pub isolation: Option<&'a [String]>,
}

pub(super) struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub image: Option<Value>,
    pub truncated: bool,
    pub metadata: Option<String>,
}

impl Output {
    pub fn content(&self) -> Value {
        let mut text = self.stdout.clone();
        if !self.stderr.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n')
            }
            text.push_str(&self.stderr)
        }
        if self.truncated {
            text.push_str("\n[Output truncated.]")
        }
        let mut content = vec![json!({"type":"text","text":text})];
        if let Some(img) = &self.image {
            content.push(img.clone())
        }
        json!({"content":content,"isError":self.code!=0 || self.truncated})
    }
}

const LIMIT: usize = 8 * 1024 * 1024;
fn drain(
    mut pipe: impl Read,
    stream: Option<(Arc<Operation>, Arc<SecretMasker>)>,
    channel: &str,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    if let Some((op, masker)) = stream {
        let mut mask = MaskStream::new(masker);
        let mut chunk = [0; 16384];
        loop {
            let n = pipe.read(&mut chunk)?;
            let bytes = if n == 0 {
                mask.finish()
            } else {
                mask.push(&chunk[..n])
            };
            if !bytes.is_empty() {
                op.update(json!({"stream":channel,"text":String::from_utf8_lossy(&bytes)}));
            }
            if n == 0 {
                break;
            }
        }
    } else {
        pipe.by_ref().take(LIMIT as u64 + 1).read_to_end(&mut buf)?;
        std::io::copy(&mut pipe, &mut std::io::sink())?;
    }
    Ok(buf)
}

impl<'a> Runner<'a> {
    pub fn new(config: &'a McpServerConfig, masker: Option<&'a SecretMasker>) -> Self {
        Self {
            config,
            masker,
            timeout: DEFAULT_CALL_TIMEOUT,
            operation: None,
            stream_masker: None,
            exec_result: false,
            probe: false,
            broker_pid: None,
            wait_result: false,
            frame: false,
            terminal_pid: None,
            cwd: None,
            isolation: None,
        }
    }

    pub fn run(&self, args: &[String], stdin: Option<&str>) -> Result<Output, McpError> {
        self.config.check(args)?;
        self.execute(args, stdin)
    }

    // Internal delegation builds its own arguments after checking the host policy.
    pub(super) fn execute(&self, args: &[String], stdin: Option<&str>) -> Result<Output, McpError> {
        let cfg = self.config;
        let caller = &cfg.caller_sandbox;
        let mut cmd = Command::new(&cfg.backmux_bin);
        let auth = args[0] == "remote" && args.get(1).is_some_and(|s| s == "agent-auth");
        if auth {
            cmd.env("BACKMUX_MCP_AUTH", "1");
        }
        if let Some(pid) = self.terminal_pid {
            cmd.env("BACKMUX_MCP_TERMINAL_PID", pid.to_string());
        }
        if args[0] == "peek" {
            cmd.env("BACKMUX_MCP_PEEK", "1");
        }
        if self.exec_result {
            cmd.env("BACKMUX_MCP_EXEC_RESULT", "1");
        }
        if self.probe {
            cmd.env("BACKMUX_MCP_PROBE", "1");
        }
        if self.frame {
            cmd.env("BACKMUX_MCP_FRAME", "1");
        }
        if let Some(pid) = self.broker_pid {
            cmd.env("BACKMUX_MCP_CONSOLE_PID", pid.to_string());
        }
        if self.wait_result && args[0] == "wait" {
            cmd.env("BACKMUX_MCP_WAIT_RESULT", "1");
        }
        cmd.args(args)
            .env("BACKMUX_SESSION_ID", &cfg.session_id)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = &caller.cwd {
            cmd.current_dir(dir);
        }
        if let Some(dir) = self.cwd {
            cmd.current_dir(dir);
        }
        if caller.sandboxed {
            cmd.env("BACKMUX_MASK_ENV", "1")
                .env("BACKMUX_BRIDGE_SAFE_MSG", "1");
            if !caller.operator
                && matches!(args.first().map(String::as_str), Some("ps" | "list"))
            {
                let ids =
                    super::bridge_guard::allowed_ids(&cfg.backmux_bin, &cfg.session_id, caller)?;
                cmd.env("BACKMUX_BRIDGE_ALLOWED_IDS", ids.join(","));
            }
        }
        let child = if let Some(op) = self.operation {
            op.spawn(&mut cmd)?
        } else {
            Arc::new(Mutex::new(
                cmd.spawn().map_err(|e| McpError::Io(e.to_string()))?,
            ))
        };
        let (id, out, err, input) = {
            let mut c = child.lock().unwrap();
            (
                c.id(),
                c.stdout.take().unwrap(),
                c.stderr.take().unwrap(),
                c.stdin.take(),
            )
        };
        if let Some(mut pipe) = input {
            let bytes = stdin.unwrap().as_bytes().to_vec();
            thread::spawn(move || pipe.write_all(&bytes));
        }
        let stream = if matches!(args[0].as_str(), "logs" | "tail" | "monitor" | "inbox")
            && (matches!(args[0].as_str(), "tail" | "monitor")
                || args
                    .iter()
                    .any(|s| matches!(s.as_str(), "--follow" | "-f" | "--monitor")))
        {
            self.operation.cloned().zip(self.stream_masker.cloned())
        } else {
            None
        };
        let stderr_stream = stream.clone();
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (err_tx, err_rx) = std::sync::mpsc::channel();
        let login = self.operation.cloned().filter(|_| auth);
        thread::spawn(move || {
            let result = if let Some(op) = login {
                use std::io::{BufRead, BufReader};
                BufReader::new(out)
                    .lines()
                    .try_for_each(|line| {
                        let phase = line?;
                        op.update(json!({"phase":phase}));
                        Ok::<_, std::io::Error>(())
                    })
                    .map(|_| Vec::new())
            } else {
                drain(out, stream, "stdout")
            };
            out_tx.send(result)
        });
        thread::spawn(move || err_tx.send(drain(err, stderr_stream, "stderr")));
        let timeout = if self.operation.is_some() {
            self.timeout
        } else {
            self.timeout.min(MAX_CALL_TIMEOUT)
        };
        let status = crate::acp::pid_wait::wait_for_exit(id, timeout, |block| {
            let mut c = child.lock().unwrap();
            if block {
                c.wait().map(Some)
            } else {
                c.try_wait()
            }
        });
        let code = match status {
            Ok(Some(st)) => st.code().unwrap_or(-1),
            other => {
                let mut c = child.lock().unwrap();
                let _ = c.kill();
                let _ = c.wait();
                return Err(McpError::Io(match other {
                    Err(e) => e.to_string(),
                    _ => format!(
                        "Backmux exceeded the {} ms command deadline.",
                        timeout.as_millis()
                    ),
                }));
            }
        };
        let read = |rx: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>| {
            rx.recv_timeout(Duration::from_secs(2))
                .map_err(|_| McpError::Io("Output pipe remained open after command exit.".into()))?
                .map_err(|e| McpError::Io(e.to_string()))
        };
        let out = read(out_rx)?;
        let err = read(err_rx)?;
        let mask = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes);
            self.masker
                .map_or_else(|| text.to_string(), |m| m.mask_str(&text))
        };
        let truncated = out.len() > LIMIT || err.len() > LIMIT;
        let (metadata, out) = if self.exec_result && out.starts_with(b"exec\0") {
            (Some("exec".into()), &out[5..])
        } else if self.frame && code == 0 {
            let split = out
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| McpError::Io("Missing frame metadata.".into()))?;
            (Some(mask(&out[..split])), &out[split + 1..])
        } else {
            (None, out.as_slice())
        };
        let png = (self.frame || args[0] == "peek") && out.starts_with(b"\x89PNG\r\n\x1a\n");
        Ok(Output {
            metadata,
            code,
            stdout: if png {
                String::new()
            } else if self.probe
                || args.iter().any(|a| a == "--json")
                || args.get(1).is_some_and(|a| a == "_filter")
            {
                if let (Some(masker), Ok(mut data)) =
                    (self.masker, serde_json::from_slice::<Value>(out))
                {
                    mask_json_value(&mut data, masker);
                    data.to_string()
                } else {
                    mask(out)
                }
            } else {
                mask(out)
            },
            stderr: mask(&err),
            truncated,
            image: (png && !truncated && code == 0).then(
                || json!({"type":"image","mimeType":"image/png","data":super::view::base64(out)}),
            ),
        })
    }
}
