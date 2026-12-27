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

/// What becomes of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Use {
    /// What was said, to be typed for the user.
    #[default]
    Dictated,
    /// Written by the AI on request.
    Written,
    /// Written by the AI, but left on the clipboard because the request also
    /// brought another app to the front.
    Copied,
    /// Not for typing: it says what was done.
    Told,
}

/// What an engine produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub used_for: Use,
    /// Something the user should know although it worked.
    pub note: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Timer {
    /// The longest allowed recording is over.
    MaxLength,
    /// The microphone should have handed over the recording long ago.
    Stuck,
    /// The green or red state has been shown long enough.
    Reset,
}

pub const RESULT_SHOWN_MS: u64 = 1000;
pub const HANDOVER_MS: u64 = 5000;

pub trait Host {
    /// Starts capturing. Failure may also arrive later through
    /// [`Session::recording_failed`].
    fn start_recording(&mut self);
    /// Ends the recording without waiting for it, because a sound driver (or
    /// the system's question about the microphone) can take its time. The
    /// recording goes to [`Session::recorded`] with the same number.
    fn stop_recording(&mut self, take: u64);
    fn silence_rule(&self) -> SilenceRule;
    fn max_record_ms(&self) -> u64;
    /// Starts the engine in the background; the answer goes to
    /// [`Session::finished`] with the same number.
    fn transcribe(&mut self, job: u64, recording: Recording);
    /// The recording was dropped, so nothing prepared for it is needed.
    fn discard(&mut self, recording: &Recording);
    fn deliver(&mut self, transcript: &Transcript);
    fn failed(&mut self, message: &str);
    /// The message for a microphone that does not answer.
    fn stuck_message(&self) -> String;
    fn show(&mut self, status: Status);
    fn schedule(&mut self, after_ms: u64, timer: Timer, generation: u64);
}

pub struct Session {
    status: Status,
    /// Goes up with every state change that makes older timers and answers stale.
    generation: u64,
    /// The key is up, and the recording is on its way.
    stopping: bool,
    /// The recording is on its way, but nobody wants it any more.
    cancelled: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub const fn new() -> Self {
        Self { status: Status::Idle, generation: 0, stopping: false, cancelled: false }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    fn enter(&mut self, host: &mut dyn Host, status: Status) {
        self.status = status;
        self.generation += 1;
        self.stopping = false;
        self.cancelled = false;
        host.show(status);
    }

    /// Whether the previous recording is still being dealt with.
    pub fn is_busy(&self) -> bool {
        matches!(self.status, Status::Recording | Status::Processing)
    }

    /// `false` when busy.
    pub fn press(&mut self, host: &mut dyn Host) -> bool {
        if self.is_busy() {
            return false;
        }
        host.start_recording();
        self.enter(host, Status::Recording);
        host.schedule(host.max_record_ms(), Timer::MaxLength, self.generation);
        true
    }

    pub fn release(&mut self, host: &mut dyn Host) {
        if self.status != Status::Recording || self.stopping {
            return;
        }
        self.stopping = true;
        host.stop_recording(self.generation);
        host.schedule(HANDOVER_MS, Timer::Stuck, self.generation);
    }

    /// Ends the recording and throws it away.
    pub fn cancel(&mut self, host: &mut dyn Host) {
        if self.status == Status::Recording && !self.stopping {
            self.cancelled = true;
            self.release(host);
        }
    }

    pub fn recorded(&mut self, host: &mut dyn Host, take: u64, recording: Recording) {
        if !self.stopping || take != self.generation {
            return;
        }
        if self.cancelled || recording.is_silence(&host.silence_rule()) {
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
        if !self.stopping {
            host.stop_recording(self.generation);
        }
        host.discard(&Recording::default());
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
            Timer::Stuck => {
                let message = host.stuck_message();
                self.recording_failed(host, &message);
            }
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
        take: u64,
        quiet: bool,
    }

    impl Host for Fake {
        fn start_recording(&mut self) {
            self.log.push("start".into());
        }
        fn stop_recording(&mut self, take: u64) {
            self.log.push("stop".into());
            self.take = take;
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
        fn stuck_message(&self) -> String {
            "stuck".into()
        }
        fn show(&mut self, s: Status) {
            self.log.push(format!("{s:?}"));
        }
        fn schedule(&mut self, _: u64, t: Timer, g: u64) {
            self.timers.push((t, g));
        }
    }

    impl Fake {
        fn log(&mut self) -> String {
            std::mem::take(&mut self.log).join(",")
        }
    }

    /// Lets the key go and has the microphone answer at once.
    fn release(s: &mut Session, h: &mut Fake) {
        let before = h.take;
        s.release(h);
        if h.take != before {
            hand_over(s, h);
        }
    }

    fn hand_over(s: &mut Session, h: &mut Fake) {
        let peak = if h.quiet { 0.001 } else { 0.5 };
        let stats = Stats { peak, rms: peak / 2.0, seconds: 1.0 };
        let take = h.take;
        s.recorded(h, take, Recording { pcm: vec![1; 16_000], stats });
    }

    fn text(s: &str) -> Result<Transcript, String> {
        Ok(Transcript { text: s.into(), ..Default::default() })
    }

    #[test]
    fn hold_speak_release_paste() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        assert!(s.press(&mut h));
        assert!(!s.press(&mut h)); // key repeat
        release(&mut s, &mut h);
        assert_eq!(h.log(), "start,Recording,stop,Processing,transcribe");
        assert!(!s.press(&mut h)); // busy
        release(&mut s, &mut h);
        assert_eq!(h.log(), "");
        let job = h.job;
        s.finished(&mut h, job, text("こんにちは"));
        assert_eq!(h.log(), "deliver こんにちは,Success");
        let (t, g) = *h.timers.last().unwrap();
        s.timer(&mut h, t, g);
        assert_eq!((h.log().as_str(), s.status()), ("Idle", Status::Idle));
    }

    #[test]
    fn silence_is_dropped() {
        let (mut s, mut h) = (Session::new(), Fake { quiet: true, ..Default::default() });
        s.press(&mut h);
        release(&mut s, &mut h);
        assert_eq!(h.log(), "start,Recording,stop,discard,Idle");
    }

    #[test]
    fn longest_recording_stops_once() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        let (t, g) = h.timers[0];
        s.timer(&mut h, t, g);
        hand_over(&mut s, &mut h);
        release(&mut s, &mut h); // the key comes up afterwards
        assert_eq!(h.log(), "start,Recording,stop,Processing,transcribe");
    }

    #[test]
    fn errors_show_and_recover() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        s.recording_failed(&mut h, "no mic");
        release(&mut s, &mut h);
        assert_eq!(h.log(), "start,Recording,stop,discard,failed no mic,Error");
        s.press(&mut h);
        release(&mut s, &mut h);
        let job = h.job;
        s.finished(&mut h, job, Err("no key".into()));
        assert!(h.log().ends_with("failed no key,Error"));
        assert_eq!(s.status(), Status::Error);
    }

    #[test]
    fn a_new_recording_can_start_while_the_result_shows() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        release(&mut s, &mut h);
        let job = h.job;
        s.finished(&mut h, job, text("a"));
        let (old, g) = *h.timers.last().unwrap();
        let old_job = h.job;
        s.press(&mut h);
        s.timer(&mut h, old, g); // the earlier reset must not end this one
        assert_eq!(s.status(), Status::Recording);
        release(&mut s, &mut h);
        h.log();
        s.finished(&mut h, old_job, text("late"));
        assert_eq!((h.log().as_str(), s.status()), ("", Status::Processing));
    }

    #[test]
    fn a_microphone_that_never_answers_is_given_up() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        s.release(&mut h);
        assert!(!s.press(&mut h)); // still waiting for the first one
        let (t, g) = *h.timers.last().unwrap();
        assert_eq!(t, Timer::Stuck);
        s.timer(&mut h, t, g);
        assert_eq!(h.log(), "start,Recording,stop,discard,failed stuck,Error");
        let late = h.take;
        s.press(&mut h);
        s.recorded(&mut h, late, Recording::default()); // belongs to the first one
        assert_eq!(s.status(), Status::Recording);
    }

    #[test]
    fn an_answer_in_time_stops_the_clock() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.press(&mut h);
        release(&mut s, &mut h);
        let (t, g) = *h.timers.last().unwrap();
        s.timer(&mut h, t, g);
        assert_eq!(s.status(), Status::Processing);
    }

    #[test]
    fn a_cancelled_recording_is_thrown_away_and_the_next_one_counts() {
        let (mut s, mut h) = (Session::new(), Fake::default());
        s.cancel(&mut h);
        assert!(s.press(&mut h) && s.is_busy());
        s.cancel(&mut h);
        s.cancel(&mut h);
        hand_over(&mut s, &mut h);
        assert_eq!(h.log(), "start,Recording,stop,discard,Idle");
        assert!(!s.is_busy() && s.press(&mut h));
        release(&mut s, &mut h);
        assert_eq!(h.log(), "start,Recording,stop,Processing,transcribe");
        s.cancel(&mut h);
        assert_eq!(h.log(), "");
    }
}
