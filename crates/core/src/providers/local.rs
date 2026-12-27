//! Runs `voice-in-whisper`, a separate program that holds the model only while
//! it works. The app itself stays small, and all the model's memory is returned
//! to the system after every recording.

use super::{Job, LocalSetup};
use crate::i18n::t;
use crate::session::Transcript;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const LONGEST: Duration = Duration::from_secs(15 * 60);

pub struct LocalRun {
    child: Child,
}

impl LocalRun {
    /// Starts loading the model. The audio follows through [`Self::finish`].
    pub fn start(s: &LocalSetup, hint: &str) -> io::Result<Self> {
        if !s.model.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let child = Command::new(&s.helper)
            .arg("transcribe")
            .arg("--model")
            .arg(&s.model)
            .args(["--gpu", if s.gpu { "1" } else { "0" }])
            .args(["--language", "ja", "--prompt", hint])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self { child })
    }

    fn finish(mut self, pcm: &[i16]) -> Result<String, String> {
        let mut stdin = self.child.stdin.take().ok_or("no stdin")?;
        let mut stdout = self.child.stdout.take().ok_or("no stdout")?;
        let stderr = self.child.stderr.take();
        let mut bytes = Vec::with_capacity(pcm.len() * 2);
        pcm.iter().for_each(|s| bytes.extend_from_slice(&s.to_le_bytes()));

        // From here on nothing may wait without an end: neither for a helper
        // that stops reading, nor for one stuck on messages nobody takes.
        let pid = self.child.id() as libc::pid_t;
        let (done, wait) = mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if wait.recv_timeout(LONGEST) == Err(mpsc::RecvTimeoutError::Timeout) {
                // SAFETY: the child has not been waited for yet, so its number
                // cannot belong to another process.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
        let messages = std::thread::spawn(move || last_line(stderr));
        let sent = stdin.write_all(&bytes);
        drop(stdin);
        drop(bytes);
        let mut text = String::new();
        let read = stdout.read_to_string(&mut text);
        let last = messages.join().unwrap_or_default();
        drop(done);
        let _ = watchdog.join();
        let status = self.child.wait().map_err(|e| e.to_string())?;
        if status.success() && sent.is_ok() && read.is_ok() {
            return Ok(text.trim().to_string());
        }
        Err(if last.is_empty() { status.to_string() } else { last })
    }
}

/// Reads to the end, keeping only the last line that says something.
fn last_line(from: Option<impl Read>) -> String {
    let mut last = String::new();
    let lines = from.into_iter().flat_map(|f| BufReader::new(f).split(b'\n'));
    for line in lines.map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line).trim().chars().take(300).collect::<String>();
        if !line.is_empty() {
            last = line;
        }
    }
    last
}

impl Drop for LocalRun {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Whether the helper and the model are there.
pub(super) fn is_ready(job: &Job) -> Result<(), String> {
    let missing = if !job.local.helper.is_file() {
        "err_no_helper"
    } else if !job.local.model.is_file() {
        "err_no_model"
    } else {
        return Ok(());
    };
    Err(t(&job.lang, missing, &[]))
}

pub(super) fn transcribe(
    job: &Job,
    pcm: &[i16],
    prepared: Option<LocalRun>,
) -> Result<Transcript, String> {
    is_ready(job)?;
    let fail = |e: String| t(&job.lang, "err_local", &[("error", &e)]);
    let run = match prepared {
        Some(r) => r,
        None => {
            LocalRun::start(&job.local, &job.prompts.whisper).map_err(|e| fail(e.to_string()))?
        }
    };
    Ok(Transcript { text: run.finish(pcm).map_err(fail)?, ..Default::default() })
}
