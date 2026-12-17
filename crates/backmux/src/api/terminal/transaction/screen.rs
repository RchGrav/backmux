use super::*;

impl Transaction<'_> {
    pub(super) fn wait(&mut self, mut when: Condition) -> Result<(), Reply> {
        let timeout_ms = when.timeout_ms.filter(|&ms| ms != 0);
        let duration = timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(self.limit.duration)
            .min(self.limit.duration);
        if !when.is_screen() {
            let wanted = self.plan.target.execution.as_ref().ok_or_else(|| {
                invalid("This process has no execution reference for the exit wait.")
            })?;
            let done = self.runner.wait_execution(wanted, duration, None)?;
            self.result.condition = Some(Reason::Exit);
            self.result.exit_code = Some(done.exit_code);
            return Ok(());
        }
        when.since = self.result.before_seq.or(when.since);
        let start = Instant::now();
        if !stopped(&self.plan.target) {
            let request = protocol::wait(&when).map_err(invalid)?;
            match self.endpoint.exchange(request.as_bytes(), self.limit) {
                Err(e) if closed(&e.error) => {}
                Err(e) => return Err(io_failure(e.error, "wait")),
                Ok(wire) => {
                    let answer = self.answer(wire.as_ref().as_ref(), "wait")?;
                    self.result.after_seq = answer.sequence;
                    self.result.condition = answer.reason;
                    self.result.exit_code = answer.exit_code;
                    match answer.status {
                        Status::Closed => {}
                        Status::Timeout => return Err(timeout("wait")),
                        Status::Ended => return Err(ended("wait")),
                        Status::Ok if answer.sequence.is_some() && answer.reason.is_some() => {
                            return Ok(())
                        }
                        _ => {
                            return Err(failure(
                                "invalid_output",
                                "Incomplete wait response.",
                                "wait",
                                3,
                            ))
                        }
                    }
                }
            }
        }
        let remaining = duration
            .checked_sub(start.elapsed())
            .ok_or_else(|| timeout("wait"))?;
        self.final_condition(&when, remaining)
    }

    fn final_condition(&mut self, when: &Condition, duration: Duration) -> Result<(), Reply> {
        let target = &self.plan.target;
        let current = self.runner.process(target.id.id(), "wait")?.observed;
        if current.store != target.store
            || current.execution != target.execution
            || current.broker_pid != target.broker_pid
        {
            return Err(io_failure(
                io::Error::from_raw_os_error(libc::ESTALE),
                "wait",
            ));
        }
        let limit = Limit {
            duration,
            ..self.limit
        };
        let exited = current.state == ProcessState::Exited;
        match self.endpoint.saved(when, limit) {
            Ok(saved) => {
                self.result.after_seq = Some(saved.sequence);
                if saved.matched {
                    self.result.condition = Some(Reason::Match);
                    return Ok(());
                }
                self.result.exit_code = saved.exit_code;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_failure(e, "wait")),
        }
        if exited {
            self.result.condition = Some(Reason::Exit);
            self.result.exit_code = self.result.exit_code.or(current.exit_code);
            if when.exit {
                return Ok(());
            }
        }
        if current.state == ProcessState::Unknown {
            return Err(failure(
                "console_error",
                "The console is unavailable. The process state is unknown.",
                "wait",
                3,
            ));
        }
        Err(ended("wait"))
    }

    pub(super) fn capture(&self, capture: &Capture) -> Result<Frame, Reply> {
        let mut live = None;
        if !stopped(&self.plan.target) {
            let request = if capture.last_alt {
                "peek alt=1"
            } else {
                "peek"
            };
            match self.endpoint.exchange(request.as_bytes(), self.limit) {
                Err(e) if closed(&e.error) => {}
                Err(e) => return Err(io_failure(e.error, "observe")),
                Ok(data) => {
                    let bytes = data.as_ref().as_ref();
                    if bytes.starts_with(b"ok\n") {
                        live = Some(data);
                    } else if self.answer(bytes, "observe")?.status != Status::Closed {
                        return Err(failure(
                            "invalid_output",
                            "The broker supplied no screen.",
                            "observe",
                            3,
                        ));
                    }
                }
            }
        }
        let wire = live.as_ref().map(|data| &data.as_ref().as_ref()[3..]);
        let masker = self.runner.stream_masker.ok_or_else(|| {
            Reply::fail(
                "mask_unavailable",
                "This host cannot mask a screen capture.",
                "observe",
            )
        })?;
        let mut frame = self
            .endpoint
            .capture(wire, capture, masker, self.limit)
            .map_err(|e| io_failure(e, "observe"))?;
        if !masker.is_empty() {
            frame.title = masker.mask_str(&frame.title);
            if let Some(lines) = &mut frame.lines {
                for line in lines {
                    *line = masker.mask_str(line);
                }
            }
            if let Some(text) = &mut frame.text {
                *text = masker.mask_str(text);
            }
        }
        Ok(frame)
    }
}
