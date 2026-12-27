//! What happens between pressing the key and the text arriving.
//!
//! The session knows nothing about macOS, keys or pasting. It is told what
//! happened (`press`, `release`, ...) and tells a [`Host`] what to do. The
//! hotkey is one caller; another program could be a second one later. In the
//! same way `Host::deliver` decides what a finished text is used for.

use crate::audio::{Recording, SilenceRule};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Idle,
    Recording,
    Processing,
    Success,
    Error,
}

/// What an engine produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub text: String,
    /// Something the user should know although it worked.
    pub note: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Timer {
    /// The longest allowed recording is over.
    MaxLength,
    /// The green or red state has been shown long enough.
    Reset,
}

pub const RESULT_SHOWN_MS: u64 = 1000;

pub trait Host {
    /// Starts capturing. Failure may also arrive later through
    /// [`Session::recording_failed`].
    fn start_recording(&mut self);
    fn stop_recording(&mut self) -> Recording;
    fn silence_rule(&self) -> SilenceRule;
    fn max_record_ms(&self) -> u64;
    /// Starts the engine in the background; the answer goes to
    /// [`Session::finished`] with the same number.
    fn transcribe(&mut self, job: u64, recording: Recording);
    /// The recording was dropped, so nothing prepared for it is needed.
    fn discard(&mut self, recording: &Recording);
    fn deliver(&mut self, transcript: &Transcript);
    fn failed(&mut self, message: &str);
    fn show(&mut self, status: Status);
    fn schedule(&mut self, after_ms: u64, timer: Timer, generation: u64);
}

pub struct Session {
    status: Status,
    /// Goes up with every state change that makes older timers and answers stale.
    generation: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub const fn new() -> Self {
        Self { status: Status::Idle, generation: 0 }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    fn enter(&mut self, host: &mut dyn Host, status: Status) {
        self.status = status;
        self.generation += 1;
        host.show(status);
    }

    pub fn press(&mut self, host: &mut dyn Host) {
        if matches!(self.status, Status::Recording | Status::Processing) {
            return;
        }
        host.start_recording();
        self.enter(host, Status::Recording);
        host.schedule(host.max_record_ms(), Timer::MaxLength, self.generation);
    }

    pub fn release(&mut self, host: &mut dyn Host) {
        if self.status != Status::Recording {
            return;
        }
        let recording = host.stop_recording();
        if recording.is_silence(&host.silence_rule()) {
            host.discard(&recording);
            self.enter(host, Status::Idle);
            return;
        }
        self.enter(host, Status::Processing);
        host.transcribe(self.generation, recording);
    }

    pub fn recording_failed(&mut self, host: &mut dyn Host, message: &str) {
        if self.status != Status::Recording {
            return;
        }
        let recording = host.stop_recording();
        host.discard(&recording);
        host.failed(message);
        self.end(host, Status::Error);
    }

    pub fn finished(&mut self, host: &mut dyn Host, job: u64, result: Result<Transcript, String>) {
        if self.status != Status::Processing || job != self.generation {
            return;
        }
        match result {
            Ok(t) => {
                host.deliver(&t);
                self.end(host, Status::Success);
            }
            Err(e) => {
                host.failed(&e);
                self.end(host, Status::Error);
            }
        }
    }

    pub fn timer(&mut self, host: &mut dyn Host, timer: Timer, generation: u64) {
        if generation != self.generation {
            return;
        }
        match timer {
            Timer::MaxLength => self.release(host),
            Timer::Reset => self.enter(host, Status::Idle),
        }
    }

    fn end(&mut self, host: &mut dyn Host, status: Status) {
        self.enter(host, status);
        host.schedule(RESULT_SHOWN_MS, Timer::Reset, self.generation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Stats;

    #[derive(Default)]
    struct Fake {
        log: Vec<String>,
        timers: Vec<(Timer, u64)>,
        job: u64,
        quiet: bool,
    }

    impl Host for Fake {
        fn start_recording(&mut self) {
            self.log.push("start".into());
        }
        fn stop_recording(&mut self) -> Recording {
            self.log.push("stop".into());
            let peak = if self.quiet { 0.001 } else { 0.5 };
            Recording { pcm: vec![1; 16_000], stats: Stats { peak, rms: peak / 2.0, seconds: 1.0 } }
        }
        fn silence_rule(&self) -> SilenceRule {
            SilenceRule { energy: 0.005, peak: 0.02, min_seconds: 0.2 }
        }
        fn max_record_ms(&self) -> u64 {
            60_000
        }
        fn transcribe(&mut self, job: u64, _: Recording) {
            self.job = job;
            self.log.push("transcribe".into());
        }
        fn discard(&mut self, _: &Recording) {
            self.log.push("discard".into());
        }
        fn deliver(&mut self, t: &Transcript) {
            self.log.push(format!("deliver {}", t.text));
        }
        fn failed(&mut self, m: &str) {
            self.log.push(format!("failed {m}"));
        }
        fn show(&mut self, s: Status) {
            self.log.push(format!("{s:?}"));
        }
        fn schedule(&mut self, _: u64, t: Timer, g: u64) {
            self.timers.push((t, g));
        }
    }

    impl Fake {
        fn take(&mut self) -> String {
            std::mem::take(&mut self.log).join(",")
        }
    }

    fn text(s: &str) -> Result<Transcript, String> {
        Ok(Transcript { text: s.into(), note: None })
    }

    #[test]
    fn hold_speak_release_paste() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        s.press(&mut h); // key repeat
        s.release(&mut h);
        assert_eq!(h.take(), "start,Recording,stop,Processing,transcribe");
        s.press(&mut h); // busy
        s.release(&mut h);
        assert_eq!(h.take(), "");
        let job = h.job;
        s.finished(&mut h, job, text("こんにちは"));
        assert_eq!(h.take(), "deliver こんにちは,Success");
        let (t, g) = *h.timers.last().unwrap();
        s.timer(&mut h, t, g);
        assert_eq!((h.take().as_str(), s.status()), ("Idle", Status::Idle));
    }

    #[test]
    fn silence_is_dropped() {
        let (mut s, mut h) = (Session::new(), Fake { quiet: true, ..Default::default() });
        s.press(&mut h);
        s.release(&mut h);
        assert_eq!(h.take(), "start,Recording,stop,discard,Idle");
    }

    #[test]
    fn longest_recording_stops_once() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        let (t, g) = h.timers[0];
        s.timer(&mut h, t, g);
        s.release(&mut h); // the key comes up afterwards
        assert_eq!(h.take(), "start,Recording,stop,Processing,transcribe");
    }

    #[test]
    fn errors_show_and_recover() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        s.recording_failed(&mut h, "no mic");
        s.release(&mut h);
        assert_eq!(h.take(), "start,Recording,stop,discard,failed no mic,Error");
        s.press(&mut h);
        s.release(&mut h);
        let job = h.job;
        s.finished(&mut h, job, Err("no key".into()));
        assert!(h.take().ends_with("failed no key,Error"));
        assert_eq!(s.status(), Status::Error);
    }

    #[test]
    fn a_new_recording_can_start_while_the_result_shows() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        s.release(&mut h);
        let job = h.job;
        s.finished(&mut h, job, text("a"));
        let (old, g) = *h.timers.last().unwrap();
        let old_job = h.job;
        s.press(&mut h);
        s.timer(&mut h, old, g); // the earlier reset must not end this one
        assert_eq!(s.status(), Status::Recording);
        s.release(&mut h);
        h.take();
        s.finished(&mut h, old_job, text("late"));
        assert_eq!((h.take().as_str(), s.status()), ("", Status::Processing));
    }
}
