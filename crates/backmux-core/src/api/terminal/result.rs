use super::{Outcome, Reply};
use serde_json::{json, Value};

impl Outcome {
    pub(super) fn into_reply(self, target: &str, resize: Option<(u16, u16)>) -> Reply {
        let mut data = json!({"target":target});
        if let Some(execution) = self.execution {
            data["execution"] = json!(execution);
        }
        let mut reply = match (self.error, self.observation_error) {
            (Some(err), observation) => {
                if let Some(obs) = observation {
                    data["observation_error"] = obs.body["error"].clone();
                }
                err
            }
            (None, Some(mut err)) => {
                if self.delivery.is_some() {
                    err.body["status"] = json!("partial");
                }
                err
            }
            (None, None) => Reply::ok(Value::Null),
        };
        if let Some(delivery) = self.delivery {
            data["delivery"] = json!(delivery);
            data["before_seq"] = json!(self.before_seq);
        }
        if let Some(seq) = self.after_seq {
            data["after_seq"] = json!(seq);
        }
        if let Some(reason) = self.condition {
            data["condition"] = json!(reason);
        }
        if let Some(exit) = self.exit_code {
            data["exit_code"] = json!(exit);
        }
        if self.mouse_clamped {
            data["mouse_clamped"] = json!(true);
        }
        if let Some((cols, rows)) = resize {
            data["cols"] = json!(cols);
            data["rows"] = json!(rows);
        }
        if let Some(frame) = self.frame {
            let mut fields = json!(frame);
            // A capture of a still-closing broker can lack an exit stamp.
            // Retain a known result from the wait in that case.
            if self.exit_code.is_some() {
                fields.as_object_mut().unwrap().remove("exit_code");
            }
            data.as_object_mut()
                .unwrap()
                .append(fields.as_object_mut().unwrap());
            data["target"] = json!(self.process);
            data["process"] = json!(self.process);
            data["name"] = json!(self.name);
            data["space"] = json!("process");
            reply.image = frame.image;
        }
        reply.body["data"] = data;
        reply
    }
}
