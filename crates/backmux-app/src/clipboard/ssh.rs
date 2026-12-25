//! The ssh command that reaches the host of an ssh session a person typed:
//! the same destination and connection options, without its terminal,
//! forwards and remote command.
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// Options that choose how to connect, kept: flags, then those with a value.
const KEEP: &[u8] = b"46aCKk";
const KEEP_VALUE: &[u8] = b"BbcFIiJlmopPS";
/// Options with a value that belong to that session only.
const DROP_VALUE: &[u8] = b"DEeLRw";
/// Not a session on the host: no shell there, or no connection at all.
const NO_SESSION: &[u8] = b"GNOQsVW";

/// ssh takes the first value it reads for an option, so these come first.
/// ControlMaster=no still uses a connection that is already shared.
const OURS: [&str; 7] = [
    "-oBatchMode=yes",
    "-oConnectTimeout=10",
    "-oClearAllForwardings=yes",
    "-oControlMaster=no",
    "-oPermitLocalCommand=no",
    "-oRemoteCommand=none",
    "-oRequestTTY=no",
];

pub fn is_ssh(program: &OsStr) -> bool {
    program.as_bytes().rsplit(|b| *b == b'/').next() == Some(b"ssh")
}

/// None when argv is not an ssh session, or its destination is not clear.
pub fn reach(argv: &[OsString]) -> Option<Vec<OsString>> {
    let (program, words) = argv.split_first()?;
    if !is_ssh(program) {
        return None;
    }
    let mut out = vec![program.clone()];
    out.extend(OURS.map(OsString::from));
    let mut destination = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        if bytes.first() != Some(&b'-') || bytes.len() < 2 {
            if destination.is_some() {
                break; // the remote command
            }
            destination = Some(word.clone());
            continue;
        }
        if bytes == b"--" {
            if destination.is_none() {
                destination = words.next().cloned();
            }
            break;
        }
        for (at, flag) in bytes.iter().enumerate().skip(1) {
            if NO_SESSION.contains(flag) {
                return None;
            }
            let keep = KEEP_VALUE.contains(flag);
            if keep || DROP_VALUE.contains(flag) {
                // The value is the rest of this word, or the next word.
                let value = match &bytes[at + 1..] {
                    [] => words.next()?.as_bytes(),
                    rest => rest,
                };
                if keep {
                    out.push(OsString::from_vec([b"-", &[*flag][..], value].concat()));
                }
                break;
            }
            if KEEP.contains(flag) {
                out.push(OsString::from_vec(vec![b'-', *flag]));
            }
        }
    }
    out.push(destination?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<OsString> {
        line.split(' ').map(OsString::from).collect()
    }

    fn kept(line: &str) -> Option<String> {
        let out = reach(&words(line))?;
        assert_eq!(out[1..=OURS.len()], OURS.map(OsString::from));
        let rest: Vec<_> = out[OURS.len() + 1..]
            .iter()
            .map(|w| w.to_str().unwrap())
            .collect();
        Some(rest.join(" "))
    }

    #[test]
    fn keeps_how_to_connect() {
        assert_eq!(kept("ssh pi"), Some("pi".into()));
        assert_eq!(
            kept("/usr/bin/ssh -4C -p 2222 -i key -Jhop -o User=rich pi@box"),
            Some("-4 -C -p2222 -ikey -Jhop -oUser=rich pi@box".into())
        );
        // ssh reads options after the destination too, up to the command.
        assert_eq!(kept("ssh box -tp 22 claude -p hi"), Some("-p22 box".into()));
        assert_eq!(kept("ssh -t -- box tmux"), Some("box".into()));
    }

    #[test]
    fn drops_the_session() {
        assert_eq!(
            kept("ssh -tt -A -L 8080:localhost:80 -R9:x:9 -D 1080 -e none box"),
            Some("box".into())
        );
    }

    #[test]
    fn refuses_what_is_not_a_session() {
        for line in [
            "ssh",
            "ssh -N box",
            "ssh -W host:22 box",
            "ssh -V",
            "ssh -p",
            "sshd box",
            "mosh box",
        ] {
            assert_eq!(kept(line), None, "{line}");
        }
    }
}
