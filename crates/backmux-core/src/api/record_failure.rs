//! Record services return domain failures. Only the compatibility response
//! translates them into native or Docker exit statuses.
use super::Reply;
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordFailure {
    Running,
    Busy,
    AccessDenied,
    Store,
    NotFound,
    Ambiguous,
    UnknownState,
    InvalidTarget,
    MissingItem,
    Write,
    TerminalWrite,
    ReservedName,
    InvalidName,
    NameTaken,
    Cancelled,
    RunChanged,
    InvalidReceipt,
    InvalidSetting,
    InvalidDirectory,
    InvalidSource,
    InvalidShell,
    RemoteShell,
    ProgramMissing,
    NotExecutable,
}

impl RecordFailure {
    pub(super) fn reply(self, phase: &str) -> Reply {
        let (code, message, status) = match self {
            Self::InvalidSetting => (
                "invalid_setting",
                "Use key=value to set or a key to unset. Check backmux help set.",
                1,
            ),
            Self::InvalidDirectory => (
                "invalid_directory",
                "Choose an existing working directory.",
                5,
            ),
            Self::InvalidSource => ("invalid_source", "Choose an existing source file.", 5),
            Self::InvalidShell => (
                "invalid_shell",
                "Choose an installed shell or use shell=on.",
                127,
            ),
            Self::RemoteShell => (
                "remote_shell",
                "The remote command already runs in the login shell.",
                1,
            ),
            Self::ProgramMissing => (
                "program_not_found",
                "Choose an executable path or a program on PATH.",
                127,
            ),
            Self::NotExecutable => (
                "not_executable",
                "The selected program is not executable.",
                126,
            ),
            Self::Running => ("running", "Stop the process before removing it.", 1),
            Self::Busy => ("busy", "The process is starting or running.", 2),
            Self::AccessDenied => (
                "access_denied",
                "The process store is unavailable to this caller.",
                3,
            ),
            Self::Store => (
                "store_error",
                "Could not access or update the process record.",
                4,
            ),
            Self::NotFound => ("not_found", "No process matches this target.", 5),
            Self::Ambiguous => ("ambiguous", "Use the full process ID.", 6),
            Self::UnknownState => (
                "unknown_state",
                "The process state cannot be determined.",
                1,
            ),
            Self::MissingItem => (
                "missing_item",
                "This record has no matching item. Check record.show.",
                1,
            ),
            Self::InvalidTarget => ("invalid_target", "Provide a process name or ID.", 1),
            Self::Write => ("write_failed", "Could not write the process record.", 1),
            Self::TerminalWrite => (
                "terminal_write_failed",
                "Could not save the terminal state.",
                1,
            ),
            Self::ReservedName => ("reserved_name", "Reserved name. Choose another.", 1),
            Self::InvalidName => (
                "invalid_name",
                "Use letters, digits, underscores or hyphens.",
                5,
            ),
            Self::NameTaken => ("name_taken", "This process name is already in use.", 11),
            Self::RunChanged => (
                "run_changed",
                "The selected execution changed before removal.",
                12,
            ),
            Self::Cancelled => return Reply::fail("cancelled", "Record update cancelled.", phase),
            Self::InvalidReceipt => {
                return Reply::fail(
                    "invalid_receipt",
                    "Check the process record before repeating the update.",
                    phase,
                )
            }
        };
        let mut reply = Reply::fail(code, message, phase);
        reply.body["error"]["cli_status"] = json!(if phase == "process.remove"
            || (phase.starts_with("record.") && status == 4)
        {
            1
        } else {
            status
        });
        reply
    }
}
