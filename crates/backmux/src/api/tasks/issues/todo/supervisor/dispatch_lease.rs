//! Store-wide dispatch exclusion, independent of project journals and personas.
use super::*;
use crate::api::ExecutionRef;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

pub(super) struct Lease {
    lock: File,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A concurrent fork can retain this open file description until exec.
        // Unlock explicitly so those copies cannot extend a completed attempt.
        let _ = self.lock.unlock();
    }
}

fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(error)?;
    let meta = path.symlink_metadata().map_err(error)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(error("Dispatch leases require a private task directory."));
    }
    Ok(())
}

/// A peer's observed store identity canonicalizes host aliases. Launch ID is
/// deliberately excluded: a recalled process still owns one persistent pane.
/// The kernel releases this lock on descriptor closure or supervisor death.
/// Keep the sidecar inode after release so concurrent openers cannot split locks.
pub(super) fn acquire(store: &Path, execution: &ExecutionRef) -> Result<Lease> {
    if !store.is_absolute() {
        return Err(error("Dispatch leases require an absolute Backmux store."));
    }
    let tasks = store.join("tasks");
    private_dir(&tasks)?;
    let dir = tasks.join("dispatch-leases");
    private_dir(&dir)?;
    let path = dir.join(format!(
        "{}-{}.lock",
        execution.store.id(),
        execution.process.id()
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(error)?;
    let meta = file.metadata().map_err(error)?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(error("Dispatch lease must be a private regular file."));
    }
    match file.try_lock() {
        Ok(()) => Ok(Lease { lock: file }),
        Err(TryLockError::WouldBlock) => Err(Reply::fail(
            "todo_agent_busy",
            "Another project attempt owns this persistent agent. No assignment was delivered.",
            "todo.run",
        )),
        Err(TryLockError::Error(e)) => Err(error(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, Read, Write},
        process::{Command, Stdio},
    };

    fn execution(store: &str, process: &str, launch: &str) -> ExecutionRef {
        serde_json::from_value(json!({"store":store,"process":process,"id":launch})).unwrap()
    }

    fn target() -> ExecutionRef {
        execution(
            "1111111111111111",
            "0123456789ab",
            "11111111111111111111111111111111",
        )
    }

    #[test]
    fn different_project_journals_share_one_process_lease() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for project in ["alpha", "beta"] {
            drop(open(&root.join("tasks").join(format!("{project}.sqlite")), true).unwrap());
        }
        let first = acquire(&root, &target()).unwrap();
        let result = std::thread::scope(|scope| {
            scope
                .spawn(|| acquire(&root, &target()).err().unwrap())
                .join()
                .unwrap()
        });
        assert_eq!(result.body["error"]["code"], "todo_agent_busy");
        // A new execution ID or a different display/peer alias cannot bypass it.
        let recalled = execution(
            "1111111111111111",
            "0123456789ab",
            "22222222222222222222222222222222",
        );
        assert!(acquire(&root, &recalled).is_err());
        let other_host = execution(
            "2222222222222222",
            "0123456789ab",
            "11111111111111111111111111111111",
        );
        let other_process = execution(
            "1111111111111111",
            "abcdef012345",
            "11111111111111111111111111111111",
        );
        let _remote = acquire(&root, &other_host).unwrap();
        let _other = acquire(&root, &other_process).unwrap();
        drop(first);
        assert!(acquire(&root, &target()).is_ok());
    }

    const CHILD_STORE: &str = "BACKMUX_TEST_DISPATCH_LEASE_STORE";

    #[test]
    fn descriptor_copy_does_not_extend_finished_attempt_lease() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let lease = acquire(&root, &target()).unwrap();
        // dup shares the open file description just as an inherited fork FD does.
        let inherited = lease.lock.try_clone().unwrap();
        assert!(acquire(&root, &target()).is_err());
        drop(lease);
        let next = acquire(&root, &target()).unwrap();
        drop(inherited);
        assert!(acquire(&root, &target()).is_err());
        drop(next);
        assert!(acquire(&root, &target()).is_ok());
    }

    #[test]
    fn lease_crash_child() {
        let Some(store) = std::env::var_os(CHILD_STORE) else {
            return;
        };
        let _lease = acquire(Path::new(&store), &target()).unwrap();
        println!("dispatch-lease-ready");
        std::io::stdout().flush().unwrap();
        // Parent uses a pipe for readiness and SIGKILL to exercise kernel release.
        let mut byte = [0];
        let _ = std::io::stdin().read(&mut byte);
    }

    #[test]
    fn supervisor_crash_releases_process_lease() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "api::tasks::issues::todo::supervisor::interactive::dispatch_lease::tests::lease_crash_child", "--nocapture"])
            .env(CHILD_STORE, &root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                output.read_line(&mut line).unwrap(),
                0,
                "lease child exited before readiness"
            );
            if line.contains("dispatch-lease-ready") {
                break;
            }
        }
        assert!(acquire(&root, &target()).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(acquire(&root, &target()).is_ok());
    }

    #[test]
    fn lease_directory_cannot_be_redirected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        private_dir(&root.join("tasks")).unwrap();
        private_dir(&root.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("tasks/dispatch-leases"))
            .unwrap();
        assert!(acquire(&root, &target()).is_err());
    }
}
