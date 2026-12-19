use super::{
    protocol::{self, Answer, Status},
    Capture, Condition, Delivery, Endpoint, ExchangeError, Frame, Input, Limit, Outcome, Reason,
    Reply, Step,
};
use crate::{
    api::{native::Runner, Host, ProcessObservation, ProcessState, MAX_CALL_TIMEOUT},
    events::Notification,
};
use serde_json::{json, Value};
use std::{
    io,
    os::fd::AsFd,
    time::{Duration, Instant},
};

mod screen;

pub(in crate::api) struct Plan {
    request: Step,
    pub(in crate::api) target: ProcessObservation,
    resize: Option<(u16, u16)>,
    input: Option<String>,
    canonical: bool,
}

fn failure(code: &str, message: &str, phase: &str, status: u8) -> Reply {
    let mut reply = Reply::fail(code, message, phase);
    reply.body["error"]["cli_status"] = json!(status);
    reply
}

fn invalid(message: &str) -> Reply {
    failure("invalid_operand", message, "validate", 2)
}

fn ended(phase: &str) -> Reply {
    failure(
        "ended",
        "The terminal closed before the operation completed.",
        phase,
        8,
    )
}

fn timeout(phase: &str) -> Reply {
    failure("timeout", "The terminal operation timed out.", phase, 7)
}

fn io_failure(error: io::Error, phase: &str) -> Reply {
    match error.raw_os_error() {
        Some(libc::ECANCELED) => Reply::fail("cancelled", "The operation was cancelled.", phase),
        Some(libc::ETIMEDOUT) => timeout(phase),
        Some(libc::ESTALE) => failure(
            "run_changed",
            "The console changed during the operation.",
            phase,
            11,
        ),
        Some(libc::ENOENT) => failure(
            "not_found",
            "The requested process or screen is unavailable.",
            phase,
            5,
        ),
        Some(libc::EFBIG) => failure("output_limit", "The capture exceeded 8 MiB.", phase, 3),
        Some(libc::EACCES) if phase == "observe" => failure(
            "mask_unavailable",
            "Cannot mask the screen. Check the credential vault.",
            phase,
            3,
        ),
        _ => failure(
            "console_error",
            &format!("Cannot access the console. {error}"),
            phase,
            3,
        ),
    }
}

fn closed(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOENT | libc::ECONNRESET | libc::ECONNREFUSED | libc::EPIPE | libc::ENXIO)
    )
}

fn stopped(record: &ProcessObservation) -> bool {
    matches!(
        record.state,
        ProcessState::Exited | ProcessState::Failed | ProcessState::Lost
    )
}

impl Host {
    /// Send one ordered batch to a local terminal. A completed send
    /// remains visible if a later wait or observation fails.
    pub fn step(&mut self, step: Step) -> Result<Outcome, Reply> {
        self.refresh_mask()?;
        let mut runner = Runner::new(&self.config, Some(&self.masker));
        runner.stream_masker = Some(&self.masker);
        if let Some(timeout) = step.when.as_ref().and_then(|w| w.timeout_ms) {
            runner.timeout = runner
                .timeout
                .max(Duration::from_millis(timeout.saturating_add(2000)));
        }
        let plan = runner.plan(step, "send", None)?;
        if plan.target.execution.is_none()
            && plan.request.when.as_ref().is_some_and(|w| !w.is_screen())
        {
            return Err(invalid(
                "A step with an exit wait requires an execution reference.",
            ));
        }
        let done = runner.transaction(&plan)?;
        self.output_guard().check()?;
        Ok(done)
    }
}

impl Runner<'_> {
    pub(in crate::api) fn local_plan(
        &self,
        name: &str,
        args: &Value,
    ) -> Result<Option<Plan>, Reply> {
        let Some(token) = args["target"].as_str() else {
            return Ok(None);
        };
        if self.local_processes(token).is_none()
            || args["machine"].as_str().is_some_and(|m| m != "local")
        {
            return Ok(None);
        }
        let parse = |_| invalid("Check the terminal request and its numeric limits.");
        let resize = (name == "resize").then(|| {
            (
                args["cols"].as_u64().unwrap_or(0) as u16,
                args["rows"].as_u64().unwrap_or(0) as u16,
            )
        });
        let request = match name {
            "step" | "send" => serde_json::from_value(args.clone()).map_err(parse)?,
            "screenshot" => Step {
                target: token.into(),
                events: vec![],
                when: None,
                observe: Some(serde_json::from_value(args.clone()).map_err(parse)?),
            },
            "resize" => Step {
                target: token.into(),
                events: vec![],
                when: None,
                observe: None,
            },
            "wait" => {
                let when: Option<Condition> =
                    serde_json::from_value(args["when"].clone()).map_err(parse)?;
                if !when.as_ref().is_some_and(Condition::is_screen) {
                    return Ok(None);
                }
                Step {
                    target: token.into(),
                    events: vec![],
                    when,
                    observe: None,
                }
            }
            _ => return Ok(None),
        };
        if request
            .events
            .iter()
            .any(|e| matches!(e,Input::Paste{paste} if paste=="-"))
        {
            return Err(Reply::fail(
                "invalid_paste",
                "The native paste command reserves - for standard input.",
                "validate",
            ));
        }
        let verb = if name == "step" { "send" } else { name };
        match self.plan(request, verb, resize) {
            Ok(p)
                if p.target.execution.is_none()
                    && p.request.when.as_ref().is_some_and(|w| !w.is_screen()) =>
            {
                Ok(None)
            }
            Ok(mut p) => {
                p.canonical = name == "step";
                Ok(Some(p))
            }
            // The command adapter can resolve public records in the system store.
            Err(err) if err.body["error"]["code"] == "not_found" => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn plan(&self, request: Step, verb: &str, resize: Option<(u16, u16)>) -> Result<Plan, Reply> {
        if verb == "send" && request.events.is_empty() {
            return Err(invalid("Provide at least one input event."));
        }
        if request
            .observe
            .as_ref()
            .and_then(|v| v.scale)
            .is_some_and(|s| !(1..=4).contains(&s))
        {
            return Err(invalid("Use a scale from 1 through 4."));
        }
        let target = self.process(&request.target, verb)?.observed;
        if !target.console {
            return Err(failure(
                "no_console",
                "This process has no terminal. Read its logs instead.",
                verb,
                10,
            ));
        }
        if let Some(condition) = &request.when {
            self.authorize_process("wait", target.id.id())?;
            let mut check = condition.clone();
            // Reserve space for the broker's counter before sending any input.
            if !request.events.is_empty() {
                if condition.since.is_some() {
                    return Err(invalid(
                        "A step uses the output counter before its input. Use since with wait.",
                    ));
                }
                check.since = Some(u64::MAX);
            }
            protocol::wait(&check).map_err(invalid)?;
            if check
                .regex
                .as_deref()
                .is_some_and(|p| !protocol::valid_regex(p))
            {
                let mut error = invalid("Invalid extended regular expression.");
                if !request.events.is_empty() {
                    error.body["data"] =
                        json!({"target":target.id,"delivery":Delivery::Undelivered});
                }
                return Err(error);
            }
        }
        if request.observe.is_some() {
            self.authorize_process("screenshot", target.id.id())?;
        }
        let input = if request.events.is_empty() {
            None
        } else {
            Some(protocol::input(&request.events).map_err(invalid)?)
        };
        Ok(Plan {
            request,
            target,
            resize,
            input,
            canonical: true,
        })
    }

    pub(in crate::api) fn execute_terminal(&self, plan: Plan) -> Result<Reply, Reply> {
        let result = self.transaction(&plan)?;
        let target = if plan.canonical {
            plan.target.id.id()
        } else {
            &plan.request.target
        };
        Ok(result.into_reply(target, plan.resize))
    }

    fn transaction(&self, plan: &Plan) -> Result<Outcome, Reply> {
        let target = &plan.target;
        let id = target.id.id();
        let source = self
            .local_processes(id)
            .ok_or_else(|| invalid("A local process store is required."))?;
        let endpoint = source
            .terminal(&self.process_directory(source, &target.store)?, target)
            .map_err(|e| io_failure(e, "resolve"))?;
        let cancel = Notification::new().map_err(|e| io_failure(e, "resolve"))?;
        if let Some(op) = self.operation {
            let signal = cancel.sender();
            op.on_cancel(move || signal.wake());
        }
        let max = if self.operation.is_some() {
            self.timeout
        } else {
            self.timeout.min(MAX_CALL_TIMEOUT)
        };
        let mut tx = Transaction {
            runner: self,
            plan,
            endpoint: &*endpoint,
            limit: Limit {
                duration: max,
                cancel: cancel.as_fd(),
            },
            result: Outcome {
                process: target.id.clone(),
                name: target.name.clone(),
                execution: target.execution.clone(),
                delivery: None,
                before_seq: None,
                after_seq: None,
                condition: None,
                exit_code: None,
                frame: None,
                error: None,
                observation_error: None,
                mouse_clamped: false,
            },
        };
        if let Some((cols, rows)) = plan.resize {
            tx.resize(cols, rows)?;
        }
        if let Some(input) = &plan.input {
            if let Err(error) = tx.send(input) {
                tx.result.error = Some(error);
                return Ok(tx.result);
            }
        }
        if let Some(when) = &plan.request.when {
            tx.result.error = tx.wait(when.clone()).err();
        }
        if let Some(capture) = &plan.request.observe {
            if let Some(op) = self.operation {
                // An exit wait uses its own event descriptor.
                let signal = cancel.sender();
                op.on_cancel(move || signal.wake());
            }
            if !self.operation.is_some_and(|op| op.cancelled()) {
                match tx.capture(capture) {
                    Ok(frame) => tx.result.frame = Some(frame),
                    Err(e) => tx.result.observation_error = Some(e),
                }
            }
        }
        Ok(tx.result)
    }
}

struct Transaction<'a> {
    runner: &'a Runner<'a>,
    plan: &'a Plan,
    endpoint: &'a dyn Endpoint,
    limit: Limit<'a>,
    result: Outcome,
}

impl Transaction<'_> {
    fn answer(&self, wire: &[u8], phase: &str) -> Result<Answer, Reply> {
        let answer = Answer::parse(wire);
        match answer.status {
            Status::Busy => Err(failure("busy", "The console is busy.", phase, 3)),
            Status::Error => {
                let text = String::from_utf8_lossy(wire);
                let message = text.trim().strip_prefix("error ").unwrap_or(text.trim());
                let message = self
                    .runner
                    .masker
                    .map_or_else(|| message.to_owned(), |m| m.mask_str(message));
                Err(failure("command_failed", &message, phase, 1))
            }
            Status::Invalid => Err(failure(
                "invalid_output",
                "Invalid console response.",
                phase,
                3,
            )),
            _ => Ok(answer),
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), Reply> {
        if stopped(&self.plan.target) {
            return Err(ended("resize"));
        }
        let request = format!("resize rows={rows} cols={cols}");
        let wire = self
            .endpoint
            .exchange(request.as_bytes(), self.limit)
            .map_err(|e| io_failure(e.error, "resize"))?;
        let answer = self.answer(wire.as_ref().as_ref(), "resize")?;
        if answer.status != Status::Ok {
            return Err(ended("resize"));
        }
        Ok(())
    }

    fn send(&mut self, request: &str) -> Result<(), Reply> {
        let events = &self.plan.request.events;
        self.result.delivery = Some(Delivery::Undelivered);
        if stopped(&self.plan.target) {
            return Err(ended("send"));
        }
        let keys: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Input::Key { key } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        self.endpoint
            .keys(&keys)
            .map_err(|_| invalid("Unknown key. Use a key name such as Enter, Tab or Up."))?;
        let wire = match self.endpoint.exchange(request.as_bytes(), self.limit) {
            Ok(data) => data,
            Err(ExchangeError { error, submitted }) => {
                if submitted {
                    self.result.delivery = Some(Delivery::Unknown);
                }
                return Err(io_failure(error, "send"));
            }
        };
        let bytes = wire.as_ref().as_ref();
        let ack = self.answer(bytes, "send").inspect_err(|error| {
            if error.body["error"]["code"] != "busy" {
                self.result.delivery = Some(Delivery::Unknown);
            }
        })?;
        self.result.delivery = Some(ack.delivery(events));
        self.result.before_seq = ack.sequence;
        self.result.mouse_clamped = ack.clamped;
        if ack.status == Status::Closed {
            return Err(ended("send"));
        }
        if ack.status != Status::Ok || ack.sequence.is_none() {
            return Err(failure(
                "invalid_output",
                "Incomplete input acknowledgement. Inspect the screen before repeating input.",
                "send",
                3,
            ));
        }
        if ack.mouse_off {
            let mut err = failure(
                "mouse_disabled",
                "Mouse reporting is off. The mouse event was not delivered.",
                "send",
                9,
            );
            err.body["next"] = json!({"action":"send","note":"Use a key event."});
            if self.result.delivery == Some(Delivery::Partial) {
                err.body["status"] = json!("partial");
            }
            return Err(err);
        }
        if ack.sequence.is_none() {
            return Err(Reply::fail(
                "missing_counter",
                "Input was sent. The pre-input counter is unavailable.",
                "send",
            ));
        }
        Ok(())
    }
}
