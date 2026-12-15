//! The isolated worker publishes a receipt before any foreground output.
use super::*;

impl Runner<'_> {
    pub(super) fn publish<R: serde::de::DeserializeOwned + Serialize + Send + 'static>(
        &self,
        plan: Plan,
        verify: impl FnOnce(&R, &Request) -> bool + Send + 'static,
    ) -> Result<(R, Output), Reply> {
        let cfg = self.config;
        let (action, verb, admin) = match &plan {
            Plan::Broker(b) if b.delegated => ("agent.delegate", "msg", false),
            Plan::Broker(b) => ("agent.start", "acp", b.administrative),
            Plan::Terminate(request) => {
                let (name, verb) = request.action.route();
                (name, verb, false)
            }
            Plan::Record { action, .. } => (action.route().0, "manager", false),
            Plan::Retained { action, .. } => {
                let (name, verb) = action.route();
                (name, verb, false)
            }
            Plan::Create(_) => (CREATE, "create", false),
            Plan::Launch { plan, isolation } => {
                let verb = match plan.mode {
                    LaunchMode::Pty => "detach",
                    LaunchMode::Pipe | LaunchMode::Job => "run",
                    LaunchMode::Service => "server",
                };
                (ACTION, verb, isolation.is_some())
            }
        };
        let denied = || {
            Reply::fail(
                "access_denied",
                "This session cannot perform that process operation.",
                action,
            )
        };
        cfg.action(action).map_err(|_| denied())?;
        match &plan {
            Plan::Broker(b) if b.delegated => {
                if cfg.caller_sandbox.delegate_denied() {
                    return Err(denied());
                }
            }
            Plan::Broker(_) => cfg
                .check(&["acp".into(), "--serve".into()])
                .map_err(|_| denied())?,
            Plan::Record { action, .. } => cfg
                .check(&[verb.into(), action.route().1.into()])
                .map_err(|_| denied())?,
            _ => cfg.check(&[verb.into()]).map_err(|_| denied())?,
        }
        if admin && !cfg.admin() {
            return Err(denied());
        }
        let terminating = matches!(plan, Plan::Terminate(_));
        let unknown = || {
            if terminating {
                Reply::fail(
                    "termination_unknown",
                    "Check the process before repeating the request.",
                    action,
                )
            } else {
                unknown(action)
            }
        };
        let unavailable = || {
            Reply::fail(
                "unavailable",
                "The local process service is unavailable.",
                action,
            )
        };
        let worker = START.get().ok_or_else(unavailable)?;
        let source = self.local_processes("").ok_or_else(unavailable)?;
        let store = source.store_id(&cfg.store_dir).map_err(|_| unavailable())?;
        let request = Request {
            store,
            allow_system: cfg.system_processes && !cfg.caller_sandbox.sandboxed,
            plan,
        };
        request.validate()?;
        let bytes =
            serde_json::to_vec(&request).map_err(|_| invalid("Check the launch arguments."))?;
        if bytes.len() > MAX_REQUEST {
            return Err(invalid("The launch request exceeds 8 MiB."));
        }
        let mut cmd = worker().map_err(|_| unavailable())?;
        // A native pane inherits its caller's environment without creating a session.
        if !cfg.session_id.is_empty() {
            cmd.env("BACKMUX_SESSION_ID", &cfg.session_id);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let cwd = match &request.plan {
            // Creation shares the CLI workdir check inside the worker.
            Plan::Terminate(_) | Plan::Broker(_) | Plan::Create(_) | Plan::Retained { .. } => None,
            Plan::Record { cwd, .. } => cwd.as_deref(),
            Plan::Launch { plan, .. } => plan.cwd.as_deref(),
        };
        if let Some(dir) = cwd.map(Path::new).or(cfg.caller_sandbox.cwd.as_deref()) {
            cmd.current_dir(dir);
        }
        if self.operation.is_some_and(|op| {
            !op.admit_effect(if terminating {
                "terminating"
            } else if action == CREATE {
                "creating"
            } else {
                "launching"
            })
        }) {
            return Err(Reply::fail(
                "cancelled",
                "Cancelled before submission.",
                action,
            ));
        }
        // After admission the worker owns the effect. Interrupting it could
        // strand a launch before publication or lose a shutdown result.
        let child = cmd.spawn().map_err(|error| {
            let mut reply = Reply::fail(
                "command_error",
                "Cannot start the process worker. Check the working directory and its permissions.",
                "prepare",
            );
            reply.body["error"]["errno"] = json!(error.raw_os_error());
            reply
        })?;
        let child = Arc::new(Mutex::new(child));
        let reader = child.clone();
        let operation = self.operation.cloned();
        let (send, receive) = std::sync::mpsc::channel();
        let header = move |bytes: Vec<u8>| {
            let Ok(receipt) = serde_json::from_slice::<R>(&bytes) else {
                return;
            };
            if !verify(&receipt, &request) {
                return;
            }
            if let Some(op) = operation.filter(|_| {
                matches!(
                    action,
                    "process.recall" | "record.launch" | "record.relaunch"
                )
            }) {
                let data = json!(receipt);
                op.update(json!({"phase":"published","execution":data["execution"],"foreground":data["foreground"]}));
                // Foreground publication follows release of the exit writer.
                // Cancellation can now stop the reader without losing the wait reference.
                if data["foreground"] == true {
                    op.on_cancel(move || {
                        let _ = reader.lock().unwrap().kill();
                    });
                }
            }
            let _ = send.send(receipt);
        };
        let result =
            self.communicate_framed(child, Some(bytes), ChildIo::Capture, Some(Box::new(header)));
        let receipt = receive.try_recv().ok();
        let (code, out, err) = match result {
            Ok(result) => result,
            Err(error) => {
                let Some(receipt) = receipt else {
                    return Err(unknown());
                };
                let mut failure = Reply::fail("reader_failed", &error.to_string(), action);
                failure.body["data"] = json!(receipt);
                return Err(failure);
            }
        };
        let masked = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_REQUEST)]);
            self.masker
                .map_or_else(|| text.to_string(), |m| m.mask_str(&text))
        };
        let output = Output {
            code,
            stdout: masked(&out),
            stderr: masked(&err),
            truncated: err.len() > MAX_REQUEST || out.len() > MAX_REQUEST,
            image: None,
            metadata: None,
        };
        if let Some(receipt) = receipt {
            return Ok((receipt, output));
        }
        if !terminating && code > 0 {
            output.checked(action)?;
        }
        Err(unknown())
    }
}
