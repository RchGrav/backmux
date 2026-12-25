//! Puts a clipboard image on the machine where the program runs, and
//! answers its path there.
use super::ssh;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Bounds one copy, so a machine that stops answering ends the paste.
const DEADLINE: Duration = Duration::from_secs(60);
const REPLY_MAX: usize = 64 << 10;
const MARK: &str = "backmux-image:";

pub enum Carrier {
    /// The program reads this machine's files.
    Here,
    /// A command that runs one more word, a shell script, on the machine.
    Shell(Vec<OsString>),
    /// backmux remote _files, for a machine reached only over its link
    /// (src/runtime/linked_files.c).
    Link(Vec<OsString>),
}

/// The script needs only sh there, not backmux. It accepts only a private
/// folder of its own user, removes images a day old, and prints the path
/// after MARK, which tells it from what a login script prints.
fn script(name: &str, len: usize) -> String {
    format!(
        "exec sh -c 'umask 077; d=/tmp/backmux-clipboard-$(id -u); mkdir \"$d\" 2>/dev/null; \
         [ -d \"$d\" ] && [ ! -L \"$d\" ] && [ -O \"$d\" ] && chmod 700 \"$d\" || exit 1; \
         find \"$d\" -type f -name \"paste-*\" -mmin +1440 -exec rm -f {{}} \\; 2>/dev/null; \
         f=\"$d/{name}\"; set -C; cat >\"$f\" && [ $(wc -c <\"$f\") -eq {len} ] && \
         echo \"{MARK}$f\"'"
    )
}

fn path_in(line: &str) -> io::Result<String> {
    let ok = line.starts_with('/') && line.ends_with(".png") && !line.contains(char::is_control);
    if ok {
        Ok(line.to_owned())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Sends input, and reads lines until answer accepts one. Standard input
/// closes after the input only when close is set: a link ends with it.
fn ask(
    command: &mut Command,
    input: &[&[u8]],
    close: bool,
    answer: impl Fn(&str) -> Option<io::Result<String>>,
) -> io::Result<String> {
    let until = Instant::now() + DEADLINE;
    // A process group of its own: keys typed here never signal it.
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let (Some(mut stdin), Some(mut stdout)) = (stdin, stdout) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let sent = input.iter().try_for_each(|part| stdin.write_all(part));
            (sent.is_ok() && !close).then_some(stdin)
        });
        let result = read_answer(&mut stdout, until, answer);
        // Also releases a writer whose machine stopped reading.
        if result.is_err() || !close {
            let _ = child.kill();
        }
        drop(writer.join());
        let _ = child.wait();
        result
    })
}

fn read_answer(
    stdout: &mut (impl Read + AsRawFd),
    until: Instant,
    answer: impl Fn(&str) -> Option<io::Result<String>>,
) -> io::Result<String> {
    let (mut seen, mut line) = (0, Vec::new());
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let mut fd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        match unsafe { libc::poll(&mut fd, 1, left.as_millis() as i32) } {
            0 => return Err(io::ErrorKind::TimedOut.into()),
            n if n < 0 => {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            _ => {}
        }
        let mut buf = [0; 4096];
        let n = stdout.read(&mut buf)?;
        seen += n;
        if n == 0 || seen > REPLY_MAX {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        for byte in &buf[..n] {
            if *byte != b'\n' {
                line.push(*byte);
                continue;
            }
            if let Some(result) = answer(String::from_utf8_lossy(&line).trim_end_matches('\r')) {
                return result;
            }
            line.clear();
        }
    }
}

/// The path of the image on the carrier's machine. Not for Here.
pub fn send(carrier: &Carrier, name: &str, png: &[u8]) -> io::Result<String> {
    match carrier {
        Carrier::Here => Err(io::ErrorKind::Unsupported.into()),
        Carrier::Shell(argv) => {
            let (program, words) = argv.split_first().ok_or(io::ErrorKind::InvalidInput)?;
            let mut command = Command::new(program);
            if ssh::is_ssh(program) {
                command.args(["-oBatchMode=yes", "-oConnectTimeout=10"]);
            }
            command.args(words).arg(script(name, png.len()));
            ask(&mut command, &[png], true, |line| {
                line.strip_prefix(MARK).map(path_in)
            })
        }
        Carrier::Link(argv) => {
            let (program, words) = argv.split_first().ok_or(io::ErrorKind::InvalidInput)?;
            let head = format!("w {}\n", png.len());
            // An older backmux there answers n.
            ask(
                Command::new(program).args(words),
                &[head.as_bytes(), png],
                false,
                |line| Some(path_in(line.strip_prefix("p ").unwrap_or_default())),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn shell(words: &[&str]) -> Carrier {
        Carrier::Shell(words.iter().map(OsString::from).collect())
    }

    #[test]
    fn a_shell_stores_the_image_and_answers_its_path() {
        let data = vec![0x5a; 300_000]; // more than a pipe holds
        let name = format!("paste-deliver-{}.png", std::process::id());
        let path = send(&shell(&["sh", "-c"]), &name, &data).unwrap();
        assert!(path.ends_with(&name));
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), data);
        // A name is written once.
        assert!(send(&shell(&["sh", "-c"]), &name, &data).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn login_output_is_not_the_path() {
        let name = format!("paste-login-{}.png", std::process::id());
        let wrap = "echo Welcome; echo /tmp/fake.png; eval \"$0\"";
        let path = send(&shell(&["sh", "-c", wrap]), &name, b"image").unwrap();
        assert!(path.ends_with(&name));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_machine_that_fails_is_an_error() {
        for words in [&["false"][..], &["/nonexistent/program"], &["echo"]] {
            assert!(send(&shell(words), "paste-none.png", &[0; 300_000]).is_err());
        }
    }

    #[test]
    fn a_link_answers_before_its_input_ends() {
        let link = |reply: &str| {
            let read = "read -r w n; head -c \"$n\" >/dev/null; echo \"$0\"; cat >/dev/null";
            Carrier::Link(["sh", "-c", read, reply].map(OsString::from).to_vec())
        };
        let ok = send(&link("p /tmp/a.png"), "", &[1; 200_000]).unwrap();
        assert_eq!(ok, "/tmp/a.png");
        for refused in ["n", "p relative.png", "p /tmp/a\x1b.png"] {
            assert!(send(&link(refused), "", b"image").is_err());
        }
    }
}
