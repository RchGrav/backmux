mod screen;

use super::{operations::Operation, Config, Error, Reply, DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT};
use crate::vault::mask::{mask_json_value, MaskStream, SecretMasker};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub(crate) struct Runner<'a> {
    pub config: &'a Config,
    pub masker: Option<&'a SecretMasker>,
    pub(super) operation: Option<&'a Arc<Operation>>,
    pub stream_masker: Option<&'a Arc<SecretMasker>>,
    pub exec_result: bool,
    pub timeout: Duration,
    pub broker_pid: Option<i64>,
    pub wait_result: bool,
    pub frame: bool,
    pub terminal_pid: Option<u32>,
    pub vault_previews: Option<&'a [(String, String)]>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ChildIo {
    Capture,
    Delivery,
    #[cfg(feature = "ai")]
    Transport,
    Login,
    Follow,
}

impl ChildIo {
    pub(super) fn owns_group(self) -> bool {
        #[cfg(feature = "ai")]
        {
            matches!(self, Self::Delivery | Self::Transport)
        }
        #[cfg(not(feature = "ai"))]
        {
            matches!(self, Self::Delivery)
        }
    }
}

pub(crate) struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub image: Option<Arc<[u8]>>,
    pub truncated: bool,
    pub metadata: Option<String>,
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
        let mut decoder = crate::utf8::Decoder::default();
        let mut chunk = [0; 16384];
        loop {
            let n = match pipe.read(&mut chunk) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other?,
            };
            let bytes = if n == 0 {
                mask.finish()
            } else {
                mask.push(&chunk[..n])
            };
            let text = decoder.push(bytes, n == 0);
            if !text.is_empty() {
                // Keep a bounded diagnostic for clients that read only the
                // final error. Events still contain the full masked stream.
                if channel == "stderr" && buf.len() < 4096 {
                    let end = crate::agent_text::byte_limit(&text, 4096 - buf.len());
                    buf.extend_from_slice(&text.as_bytes()[..end]);
                }
                op.update(json!({"stream":channel,"text":text}));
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
    pub fn new(config: &'a Config, masker: Option<&'a SecretMasker>) -> Self {
        Self {
            config,
            masker,
            timeout: DEFAULT_CALL_TIMEOUT,
            operation: None,
            stream_masker: None,
            exec_result: false,
            broker_pid: None,
            wait_result: false,
            frame: false,
            terminal_pid: None,
            vault_previews: None,
        }
    }

    pub(super) fn allow_condition_time(&mut self, args: &Value) {
        if let Some(ms) = args["when"]["timeout_ms"].as_u64() {
            self.timeout = self
                .timeout
                .max(Duration::from_millis(ms.saturating_add(2000)));
        }
    }

    pub fn run(&self, args: &[String], stdin: Option<&str>) -> Result<Output, Error> {
        self.config.check(args)?;
        self.execute(args, stdin)
    }

    // Internal delegation builds its own arguments after checking the host policy.
    pub(crate) fn execute(&self, args: &[String], stdin: Option<&str>) -> Result<Output, Error> {
        let cfg = self.config;
        let caller = &cfg.caller;
        let mut cmd = Command::new(&cfg.backmux_bin);
        let delivery = args[0] == "msg" && stdin.is_some();
        if let Some(text) = stdin.filter(|_| delivery) {
            cmd.env("BACKMUX_API_MSG_SIZE", text.len().to_string());
            if !matches!(cfg.session_id.as_str(), "" | "default") {
                cmd.env("BACKMUX_ID", &cfg.session_id);
            }
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        }
        let auth = args[0] == "remote" && args.get(1).is_some_and(|s| s == "agent-auth");
        if auth {
            cmd.env("BACKMUX_MCP_AUTH", "1");
        }
        if let Some(pid) = self.terminal_pid {
            cmd.env("BACKMUX_MCP_TERMINAL_PID", pid.to_string());
        }
        if args[0] == "screenshot" {
            cmd.env("BACKMUX_MCP_PEEK", "1");
        }
        if self.exec_result {
            cmd.env("BACKMUX_MCP_EXEC_RESULT", "1");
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
        let follow = matches!(args[0].as_str(), "logs" | "tail" | "monitor" | "inbox")
            && (matches!(args[0].as_str(), "tail" | "monitor")
                || args
                    .iter()
                    .any(|s| matches!(s.as_str(), "--follow" | "-f" | "--monitor")));
        let mode = if delivery {
            ChildIo::Delivery
        } else if auth {
            ChildIo::Login
        } else if follow {
            ChildIo::Follow
        } else {
            ChildIo::Capture
        };
        self.execute_prepared(cmd, mode, stdin, args)
    }

    pub(super) fn display(&self, mut cmd: Command) -> Result<Output, Error> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.execute_prepared(cmd, ChildIo::Capture, None, &[])
    }

    #[cfg(feature = "ai")]
    pub(super) fn transport(&self, mut cmd: Command, input: Option<&str>) -> Result<Output, Error> {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.execute_prepared(cmd, ChildIo::Transport, input, &[])
    }

    pub(super) fn spawn_child(
        &self,
        cmd: &mut Command,
        mode: ChildIo,
    ) -> Result<Arc<Mutex<std::process::Child>>, Error> {
        if let Some(op) = self.operation {
            op.spawn(cmd, mode)
        } else {
            cmd.spawn()
                .map(|child| Arc::new(Mutex::new(child)))
                .map_err(|e| Error::Io(e.to_string()))
        }
    }

    fn execute_prepared(
        &self,
        mut cmd: Command,
        mode: ChildIo,
        stdin: Option<&str>,
        args: &[String],
    ) -> Result<Output, Error> {
        let child = self.spawn_child(&mut cmd, mode)?;
        let (code, out, err) =
            self.communicate(child, stdin.map(|s| s.as_bytes().to_vec()), mode)?;
        let mask = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes);
            self.masker
                .map_or_else(|| text.to_string(), |m| m.mask_str(&text))
        };
        let truncated = out.len() > LIMIT || err.len() > LIMIT;
        let (metadata, out) = if mode == ChildIo::Login && out.ends_with(b"login_exit\n") {
            (
                Some("login_exit".into()),
                &out[..out.len() - b"login_exit\n".len()],
            )
        } else if self.exec_result && out.starts_with(b"exec\0") {
            (Some("exec".into()), &out[5..])
        } else if self.frame && code == 0 {
            let split = out
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| Error::Io("Missing frame metadata.".into()))?;
            (Some(mask(&out[..split])), &out[split + 1..])
        } else {
            (None, out.as_slice())
        };
        let screen = self.frame || args.first().is_some_and(|v| v == "screenshot");
        let (grid, out) = if screen && !out.starts_with(b"\x89PNG") {
            match out.iter().position(|&b| b == 0).map(|i| (&out[..i], &out[i + 1..])) {
                Some((text, image)) if image.starts_with(b"\x89PNG") => (Some(mask(text)), image),
                _ => (None, out),
            }
        } else {
            (None, out)
        };
        let png = screen && out.starts_with(b"\x89PNG\r\n\x1a\n");
        Ok(Output {
            metadata,
            code,
            stdout: if png {
                grid.unwrap_or_default()
            } else if args.iter().any(|a| a == "--json") {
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
            image: (png && !truncated && code == 0).then(|| Arc::from(out)),
        })
    }

    // Command adapters and isolated workers share descriptor handling, exit
    // notification and bounds. Each service decodes its own response.
    pub(super) fn communicate(
        &self,
        child: Arc<Mutex<std::process::Child>>,
        stdin: Option<Vec<u8>>,
        mode: ChildIo,
    ) -> Result<(i32, Vec<u8>, Vec<u8>), Error> {
        self.communicate_framed(child, stdin, mode, None)
    }

    pub(super) fn communicate_framed(
        &self,
        child: Arc<Mutex<std::process::Child>>,
        stdin: Option<Vec<u8>>,
        mode: ChildIo,
        header: Option<Box<dyn FnOnce(Vec<u8>) + Send>>,
    ) -> Result<(i32, Vec<u8>, Vec<u8>), Error> {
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
            let bytes = stdin.unwrap();
            thread::spawn(move || pipe.write_all(&bytes));
        }
        let stream = if mode == ChildIo::Follow {
            self.operation.cloned().zip(self.stream_masker.cloned())
        } else {
            None
        };
        let streaming = stream.is_some();
        let stderr_stream = stream.clone();
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (err_tx, err_rx) = std::sync::mpsc::channel();
        let login = self.operation.cloned().filter(|_| mode == ChildIo::Login);
        thread::spawn(move || {
            let result = if let Some(header) = header {
                use std::io::{BufRead, BufReader};
                let mut reader = BufReader::new(out);
                let mut frame = Vec::new();
                // The worker sends one bounded JSON line before any program output.
                reader
                    .by_ref()
                    .take(4096)
                    .read_until(b'\n', &mut frame)
                    .and_then(|_| {
                        if frame.last() == Some(&b'\n') {
                            header(frame);
                        }
                        drain(reader, None, "stdout")
                    })
            } else if let Some(op) = login {
                use std::io::{BufRead, BufReader};
                let mut marker = Vec::new();
                BufReader::new(out)
                    .lines()
                    .try_for_each(|line| {
                        let phase = line?;
                        if phase == "login_exit" {
                            marker = b"login_exit\n".to_vec();
                        } else {
                            op.update(json!({"phase":phase}));
                        }
                        Ok::<_, std::io::Error>(())
                    })
                    .map(|_| marker)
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
        let deadline = std::time::Instant::now() + timeout;
        let status = crate::util::pid_wait::wait_for_exit(id, timeout, |block| {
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
                super::operations::terminate(&mut c, mode.owns_group());
                let _ = c.wait();
                return Err(Error::Io(match other {
                    Err(e) => e.to_string(),
                    _ => format!("Backmux timed out after {} ms.", timeout.as_millis()),
                }));
            }
        };
        let read = |rx: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>| {
            rx.recv_timeout(
                deadline
                    .saturating_duration_since(std::time::Instant::now())
                    .min(Duration::from_secs(2)),
            )
            .map_err(|_| Error::Io("Output pipe remained open after command exit.".into()))?
            .map_err(|e| Error::Io(e.to_string()))
        };
        let out = read(out_rx)?;
        let mut err = read(err_rx)?;
        if code == 0 && streaming {
            err.clear();
        }
        Ok((code, out, err))
    }

    pub(super) fn login_result(
        &self,
        machine: &str,
        harness: &str,
        out: Output,
    ) -> Result<Reply, Reply> {
        let mask = |s: &str| self.masker.map_or_else(|| s.to_owned(), |m| m.mask_str(s));
        let exited = out.code >= 0 && out.metadata.as_deref() == Some("login_exit");
        let data = json!({
            "machine": mask(machine),
            "harness": mask(harness),
            "cli_status": out.code,
            "exit_code": exited.then_some(out.code),
            "stdout": out.stdout,
            "stderr": out.stderr,
        });
        if out.code == 0 && exited && !out.truncated {
            return Ok(Reply::ok(data));
        }
        let cancelled = self.operation.is_some_and(|op| op.cancelled());
        let (code, message) = if cancelled {
            let message = if exited {
                format!(
                    "Sign-in cancelled. The login command exited with status {}.",
                    out.code
                )
            } else {
                "Sign-in cancelled. The remote exit status is unknown.".into()
            };
            ("cancelled", message)
        } else if out.truncated {
            ("output_limit", "The sign-in output exceeded 8 MiB.".into())
        } else if exited {
            (
                "login_failed",
                format!("The login command exited with status {}.", out.code),
            )
        } else if out.code == 6 {
            ("not_found", out.stderr)
        } else if !out.stderr.is_empty() {
            ("login_error", out.stderr)
        } else {
            (
                "login_error",
                "The remote login did not report its exit status.".into(),
            )
        };
        let mut reply = Reply::fail(code, &message, "agent.auth");
        reply.body["data"] = data;
        reply.body["error"]["cli_status"] = json!(out.code);
        Err(reply)
    }
}

// Forward SIGTERM over the shim and wait without blocking operation.cancel.
pub(super) fn cancel_login(child: Arc<Mutex<std::process::Child>>) {
    let mut helper = child.lock().unwrap();
    if !matches!(helper.try_wait(), Ok(None)) {
        return;
    }
    let pid = helper.id();
    // Keep the lock across kill() so this thread alone can reap the helper.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    drop(helper);
    let helper = child.clone();
    if std::thread::Builder::new()
        .name("login-cancel".into())
        .spawn(move || {
            let ended = crate::util::pid_wait::wait_for_exit(pid, Duration::from_secs(5), |_| {
                helper.lock().unwrap().try_wait()
            });
            if !matches!(ended, Ok(Some(_))) {
                let _ = helper.lock().unwrap().kill();
            }
        })
        .is_err()
    {
        let _ = child.lock().unwrap().kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{operations::Operations, Reply};

    #[test]
    fn streaming_preserves_character_boundaries_after_secret_masking() {
        let secret = "secret-12345";
        let mask = Arc::new(SecretMasker::from_pairs([("key", secret)]).unwrap());
        let text = format!("before 🚀{secret} café ✓after");
        let expected = mask.mask_str(&text);
        let mut ops = Operations::default();
        let id = ops
            .start(Default::default(), move |op| {
                struct SingleByte<'a>(&'a [u8]);
                impl Read for SingleByte<'_> {
                    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                        self.0.read(&mut buf[..1])
                    }
                }
                let bytes = SingleByte(text.as_bytes());
                drain(bytes, Some((op.clone(), mask)), "stdout").unwrap();
                Reply::ok(Value::Null)
            })
            .unwrap()
            .body["data"]["id"]
            .clone();
        let mut cursor = json!("1");
        let mut content = String::new();
        loop {
            let page = ops
                .prepare(json!({"id":id,"cursor":cursor,"wait_ms":3000}), false)
                .unwrap()
                .wait()
                .unwrap()
                .body;
            assert_ne!(page["cursor"], cursor);
            for event in page["data"]["events"].as_array().unwrap() {
                content.push_str(event["text"].as_str().unwrap_or(""));
            }
            cursor = page["cursor"].clone();
            if page["data"]["state"] != "running" && page["data"]["has_more"] == false {
                break;
            }
        }
        assert_eq!(content, expected);
    }
}
