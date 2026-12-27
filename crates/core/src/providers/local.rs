//! Runs `voice-in-whisper`, a separate program that holds the model only while
//! it works. The app itself stays small, and all the model's memory is returned
//! to the system after every recording.

use super::{Job, LocalSetup};
use crate::session::Transcript;
use std::io::{self, Read, Write};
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
        let mut bytes = Vec::with_capacity(pcm.len() * 2);
        pcm.iter().for_each(|s| bytes.extend_from_slice(&s.to_le_bytes()));
        let sent = stdin.write_all(&bytes);
        drop(stdin);
        drop(bytes);

        let pid = self.child.id() as libc::pid_t;
        let (done, wait) = mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if wait.recv_timeout(LONGEST) == Err(mpsc::RecvTimeoutError::Timeout) {
                // SAFETY: the child has not been waited for yet, so its number
                // cannot belong to another process.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
        let (mut text, mut err) = (String::new(), String::new());
        let read = self.child.stdout.take().ok_or("no stdout")?.read_to_string(&mut text);
        if let Some(mut e) = self.child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        drop(done);
        let _ = watchdog.join();
        let status = self.child.wait().map_err(|e| e.to_string())?;
        if status.success() && sent.is_ok() && read.is_ok() {
            return Ok(text.trim().to_string());
        }
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        Err(if last.is_empty() { status.to_string() } else { last.to_string() })
    }
}

impl Drop for LocalRun {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) fn transcribe(
    job: &Job,
    pcm: &[i16],
    prepared: Option<LocalRun>,
) -> Result<Transcript, String> {
    let s = &job.local;
    if !s.helper.is_file() {
        return Err(job.msg("err_no_helper", &[]));
    }
    if !s.model.is_file() {
        return Err(job.msg("err_no_model", &[]));
    }
    let fail = |e: String| job.msg("err_local", &[("error", &e)]);
    let run = match prepared {
        Some(r) => r,
        None => LocalRun::start(s, &job.prompts.whisper).map_err(|e| fail(e.to_string()))?,
    };
    Ok(Transcript { text: run.finish(pcm).map_err(fail)?, ..Default::default() })
}
