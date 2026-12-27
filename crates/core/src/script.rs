//! Runs a script the user registered.
//!
//! The file is started directly. There is no shell in between and nothing is
//! passed to it, so what was said cannot become part of a command.

use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// How much of the output is kept to find its last line in.
const TAIL: usize = 4096;

#[derive(Debug)]
pub enum Refused {
    Missing,
    NotExecutable,
    Other(io::Error),
}

pub struct Script {
    child: Child,
    output: UnixStream,
}

#[derive(Debug, PartialEq)]
pub struct Ended {
    pub ok: bool,
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    pub last_line: String,
}

fn command(path: &Path) -> Result<Command, Refused> {
    let about = path.metadata().ok().filter(|_| path.is_absolute()).ok_or(Refused::Missing)?;
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if matches!(kind.as_str(), "scpt" | "scptd" | "applescript") {
        let mut c = Command::new("/usr/bin/osascript");
        c.arg(path);
        return Ok(c);
    }
    if !about.is_file() || about.permissions().mode() & 0o111 == 0 {
        return Err(Refused::NotExecutable);
    }
    Ok(Command::new(path))
}

/// Starts it in `folder`, or in its own.
pub fn start(path: &Path, folder: Option<&Path>) -> Result<Script, Refused> {
    let mut c = command(path)?;
    // Both streams into one, so that the last line is the last line.
    let (output, theirs) = UnixStream::pair().map_err(Refused::Other)?;
    let theirs = OwnedFd::from(theirs);
    let again = theirs.try_clone().map_err(Refused::Other)?;
    c.stdin(Stdio::null()).stdout(theirs).stderr(again);
    let own = path.parent().unwrap_or(Path::new("/"));
    let folder = folder.map(|f| own.join(f));
    if folder.as_ref().is_some_and(|f| !f.is_dir()) {
        return Err(Refused::Missing);
    }
    c.current_dir(folder.as_deref().unwrap_or(own));
    // An app started from the Dock knows neither Homebrew nor the character
    // set, both of which a Terminal window has.
    let known = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    c.env("PATH", format!("/opt/homebrew/bin:/usr/local/bin:{known}"));
    if ["LANG", "LC_ALL", "LC_CTYPE"].iter().all(|k| std::env::var_os(k).is_none()) {
        c.env("LC_CTYPE", "UTF-8");
    }
    // A group of its own, so that stopping it also stops what it started.
    c.process_group(0);
    let child = c.spawn().map_err(Refused::Other)?;
    Ok(Script { child, output })
}

impl Script {
    /// For [`stop`].
    pub fn group(&self) -> i32 {
        self.child.id() as i32
    }

    /// Waits for the end, however long it takes.
    pub fn wait(mut self) -> Ended {
        let tail = Arc::new(Mutex::new(Vec::new()));
        let (closed, all_read) = mpsc::channel::<()>();
        let (mut output, into) = (self.output, tail.clone());
        // Something the script leaves running in the background may hold on to
        // the output. It is read for as long as that lives, or the background
        // program would fail when it writes; but nobody waits for it.
        let reader = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n @ 1..) = output.read(&mut chunk) {
                let mut t = crate::lock(&into);
                t.extend_from_slice(&chunk[..n]);
                let extra = t.len().saturating_sub(TAIL);
                t.drain(..extra);
            }
            drop(closed);
        });
        let status = self.child.wait();
        if reader.is_ok() {
            let _ = all_read.recv_timeout(Duration::from_millis(300));
        }
        let last_line = last_line(&crate::lock(&tail));
        match status {
            Ok(s) => Ended {
                ok: s.success(),
                code: s.code().filter(|_| s.signal().is_none()),
                last_line,
            },
            Err(e) => Ended { ok: false, code: None, last_line: e.to_string() },
        }
    }
}

/// Asks a script and everything it started to end.
pub fn stop(group: i32) {
    if group > 1 {
        // SAFETY: only sends a signal; a group that is gone is an error we ignore.
        unsafe { libc::kill(-group, libc::SIGTERM) };
    }
}

/// Runs one of the system's own programs and returns what it printed, or `None`
/// when it failed or took too long.
pub fn output_of(program: &str, args: &[&str], limit: Duration) -> Option<Vec<u8>> {
    let (ok, all) = run(program, args, limit, false).ok()?;
    ok.then_some(all)
}

/// The same for a program that has nothing to say unless it fails. The error is
/// the first line of its complaint.
pub fn succeeds(program: &str, args: &[&str], limit: Duration) -> Result<(), String> {
    match run(program, args, limit, true) {
        Ok((true, _)) => Ok(()),
        Ok((false, all)) => {
            Err(String::from_utf8_lossy(&all).lines().next().unwrap_or("").trim().to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Whether it succeeded, and what it wrote to its output (or its error output).
fn run(program: &str, args: &[&str], limit: Duration, errors: bool) -> io::Result<(bool, Vec<u8>)> {
    let when = |on: bool| if on { Stdio::piped() } else { Stdio::null() };
    let mut child = Command::new(program)
        .args(args)
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::null())
        .stdout(when(!errors))
        .stderr(when(errors))
        .spawn()?;
    let from: Option<Box<dyn Read + Send>> = match (child.stdout.take(), child.stderr.take()) {
        (Some(o), _) => Some(Box::new(o)),
        (_, Some(e)) => Some(Box::new(e)),
        _ => None,
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = from.map(|f| f.take(50_000_000).read_to_end(&mut all));
        let _ = tx.send(all);
    });
    let Ok(all) = rx.recv_timeout(limit) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::TimedOut.into());
    };
    Ok((child.wait()?.success(), all))
}

fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let clean = |l: &str| {
        // Colours and the like: ESC [ ... letter
        let mut out = String::new();
        let mut chars = l.chars();
        while let Some(c) = chars.next() {
            if c == '\u{1b}' {
                let _ = chars.by_ref().skip(1).find(char::is_ascii_alphabetic);
            } else if !c.is_control() {
                out.push(c);
            }
        }
        out.trim().chars().take(200).collect::<String>()
    };
    text.split(['\n', '\r']).rev().map(clean).find(|l| !l.is_empty()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::temp_dir;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Instant;

    fn script(name: &str, text: &str) -> PathBuf {
        let p = temp_dir(name).join("it's a; $(touch x) script.sh");
        fs::write(&p, text).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn run(name: &str, text: &str) -> Ended {
        start(&script(name, text), None).unwrap().wait()
    }

    #[test]
    fn tells_how_it_ended() {
        let e = run("sc1", "#!/bin/sh\necho one\nprintf '\\033[32m終わり %s\\033[0m\\n\\n' $#\n");
        assert_eq!(e, Ended { ok: true, code: Some(0), last_line: "終わり 0".into() });
        let e = run("sc2", "#!/bin/sh\necho fine\necho 'no disk' >&2\nexit 3\n");
        assert_eq!(e, Ended { ok: false, code: Some(3), last_line: "no disk".into() });
    }

    #[test]
    fn starts_in_its_own_folder_with_homebrew_in_reach_and_no_input() {
        let e = run("sc3", "#!/bin/sh\nread x; echo \"$(ls | wc -l | tr -d ' ') $PATH\"\n");
        assert!(e.last_line.starts_with("1 /opt/homebrew/bin:/usr/local/bin:/"), "{e:?}");
        let p = script("sc9", "#!/bin/sh\npwd\n");
        let e = start(&p, Some(Path::new("/usr"))).unwrap().wait();
        assert_eq!(e.last_line, "/usr");
        assert!(matches!(start(&p, Some(Path::new("/no/such"))), Err(Refused::Missing)));
    }

    #[test]
    fn a_flood_of_output_and_a_program_left_behind_hold_nothing_up() {
        let e = run("sc4", "#!/bin/sh\nhead -c 5000000 /dev/zero | tr '\\0' 'a'\necho; echo end\n");
        assert_eq!(e.last_line, "end");
        let begun = Instant::now();
        let e = run("sc5", "#!/bin/sh\nsleep 3 &\necho started\n");
        assert_eq!((e.ok, e.last_line.as_str()), (true, "started"));
        assert!(begun.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn stops_with_everything_it_started() {
        let s = start(&script("sc6", "#!/bin/sh\nsleep 30 | sleep 30\n"), None).unwrap();
        let group = s.group();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stop(group);
        });
        let begun = Instant::now();
        let e = s.wait();
        assert_eq!((e.ok, e.code), (false, None));
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn refuses_what_it_cannot_run() {
        let p = script("sc7", "echo x");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(start(&p, None), Err(Refused::NotExecutable)));
        assert!(matches!(start(p.parent().unwrap(), None), Err(Refused::NotExecutable)));
        assert!(matches!(start(&p.with_extension("gone"), None), Err(Refused::Missing)));
        assert!(matches!(start(Path::new("rm"), None), Err(Refused::Missing)));
        assert!(matches!(start(Path::new(""), None), Err(Refused::Missing)));
        let p = script("sc8", "#!/no/such/interpreter\n");
        assert!(matches!(start(&p, None), Err(Refused::Other(_))));
    }

    #[test]
    fn a_program_that_hangs_is_given_up() {
        let run = |args: &[&str]| output_of("/bin/sh", args, Duration::from_millis(500));
        assert_eq!(run(&["-c", "printf a"]), Some(b"a".to_vec()));
        assert_eq!(run(&["-c", "exit 1"]), None);
        let begun = Instant::now();
        assert_eq!(run(&["-c", "exec sleep 20"]), None);
        assert!(begun.elapsed() < Duration::from_secs(3));
        let run = |s: &str| succeeds("/bin/sh", &["-c", s], Duration::from_millis(500));
        assert_eq!(run("echo fine"), Ok(()));
        assert_eq!(run("echo bad >&2; echo more >&2; exit 1"), Err("bad".into()));
        assert!(run("exec sleep 20").is_err());
        assert!(begun.elapsed() < Duration::from_secs(4));
    }
}
