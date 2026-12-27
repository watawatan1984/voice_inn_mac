//! Turns whatever the microphone delivers into 16 kHz mono, which is what
//! every engine converts to anyway. That makes a recording a third to a sixth
//! of its former size, so it stays in memory (no temporary file) and uploads
//! faster.

pub const RATE: u32 = 16_000;

/// Blackman-windowed sinc resampler for one channel, usable on a live stream.
struct Resampler {
    /// Input and output rates with their common factor removed.
    step: usize,
    phases: usize,
    taps: usize,
    /// `phases` rows of `taps` coefficients.
    table: Vec<f32>,
    /// Input still needed, starting `taps / 2` zeros before the first sample.
    buf: Vec<f32>,
    /// Position of the next output, in 1/phases of an input sample.
    pos: usize,
}

impl Resampler {
    fn new(input: u32, output: u32) -> Self {
        let g = gcd(input, output);
        let (step, phases) = ((input / g) as usize, (output / g) as usize);
        // Cut just below the lower of the two Nyquist frequencies.
        let cutoff = 0.46 * (output.min(input) as f64) / input as f64;
        let half = (16.0 / (2.0 * cutoff)).ceil() as usize;
        let taps = 2 * half;
        let mut table = Vec::with_capacity(phases * taps);
        for p in 0..phases {
            let frac = p as f64 / phases as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half as f64 - 1.0) - frac;
                    let w = x / half as f64;
                    if w.abs() >= 1.0 {
                        return 0.0;
                    }
                    let pi = std::f64::consts::PI;
                    let window = 0.42 + 0.5 * (pi * w).cos() + 0.08 * (2.0 * pi * w).cos();
                    let s = 2.0 * cutoff * x;
                    let sinc = if s == 0.0 { 1.0 } else { (pi * s).sin() / (pi * s) };
                    sinc * window
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        Self { step, phases, taps, table, buf: vec![0.0; half - 1], pos: 0 }
    }

    fn push(&mut self, input: &[f32], mut out: impl FnMut(f32)) {
        self.buf.extend_from_slice(input);
        loop {
            let start = self.pos / self.phases;
            let Some(window) = self.buf.get(start..start + self.taps) else { break };
            let row = &self.table[(self.pos % self.phases) * self.taps..][..self.taps];
            out(window.iter().zip(row).map(|(a, b)| a * b).sum());
            self.pos += self.step;
        }
        let used = (self.pos / self.phases).min(self.buf.len());
        self.buf.drain(..used);
        self.pos -= used * self.phases;
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub peak: f32,
    pub rms: f32,
    pub seconds: f64,
}

/// Collects one recording. Created when recording starts, fed from the audio
/// thread, and finished when the key is released.
pub struct Capture {
    channels: usize,
    rate: u32,
    gain: f32,
    /// Channels that carried anything so far. An interface with a microphone on
    /// one of its inputs would otherwise be averaged with silence.
    live: Vec<bool>,
    resampler: Option<Resampler>,
    mono: Vec<f32>,
    pcm: Vec<i16>,
    max_samples: usize,
    peak: f32,
    sum_sq: f64,
    samples: u64,
    frames: u64,
}

impl Capture {
    pub fn new(channels: u16, rate: u32, gain_db: f64, max_seconds: u32) -> Self {
        let rate = rate.max(1);
        Self {
            channels: channels.max(1) as usize,
            rate,
            gain: 10f64.powf(gain_db / 20.0) as f32,
            live: vec![false; channels.max(1) as usize],
            resampler: (rate != RATE).then(|| Resampler::new(rate, RATE)),
            mono: Vec::with_capacity(4096),
            pcm: Vec::with_capacity(RATE as usize * 15),
            // The timer stops a recording; this only bounds memory if it is late.
            max_samples: RATE as usize * (max_seconds as usize + 5),
            peak: 0.0,
            sum_sq: 0.0,
            samples: 0,
            frames: 0,
        }
    }

    /// Takes interleaved samples in -1.0..=1.0.
    pub fn push(&mut self, data: &[f32]) {
        self.mono.clear();
        for frame in data.chunks_exact(self.channels) {
            let mut sum = 0.0f32;
            for (s, live) in frame.iter().zip(&mut self.live) {
                let s = if s.is_finite() { (s * self.gain).clamp(-1.0, 1.0) } else { 0.0 };
                *live |= s != 0.0;
                self.peak = self.peak.max(s.abs());
                self.sum_sq += f64::from(s) * f64::from(s);
                sum += s;
            }
            self.mono.push(sum);
        }
        let live = self.live.iter().filter(|l| **l).count().max(1);
        let scale = 1.0 / live as f32;
        self.mono.iter_mut().for_each(|s| *s *= scale);
        self.frames += self.mono.len() as u64;
        self.samples += (self.mono.len() * live) as u64;

        if self.pcm.len() >= self.max_samples {
            return;
        }
        let pcm = &mut self.pcm;
        match &mut self.resampler {
            Some(r) => r.push(&self.mono, |s| pcm.push(to_i16(s))),
            None => pcm.extend(self.mono.iter().map(|s| to_i16(*s))),
        }
    }

    pub fn stats(&self) -> Stats {
        let rms = if self.samples > 0 { (self.sum_sq / self.samples as f64).sqrt() } else { 0.0 };
        Stats {
            peak: self.peak,
            rms: rms as f32,
            seconds: self.frames as f64 / f64::from(self.rate),
        }
    }

    pub fn finish(mut self) -> Recording {
        let stats = self.stats();
        if let Some(r) = &mut self.resampler {
            // Push the filter's tail out so the last few milliseconds survive.
            let tail = vec![0.0; r.taps / 2];
            let pcm = &mut self.pcm;
            r.push(&tail, |s| pcm.push(to_i16(s)));
        }
        Recording { pcm: self.pcm, stats }
    }
}

fn to_i16(s: f32) -> i16 {
    (s * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

#[derive(Debug, Default)]
pub struct Recording {
    pub pcm: Vec<i16>,
    pub stats: Stats,
}

#[derive(Clone, Copy, Debug)]
pub struct SilenceRule {
    pub energy: f64,
    pub peak: f64,
    pub min_seconds: f64,
}

impl Recording {
    /// Too short, or too quiet by both measures: the recording is dropped.
    pub fn is_silence(&self, r: &SilenceRule) -> bool {
        let s = &self.stats;
        s.seconds < r.min_seconds || (f64::from(s.peak) < r.peak && f64::from(s.rms) < r.energy)
    }

    /// macOS delivers pure zeros, not an error, while microphone access is denied.
    pub fn is_digital_zero(&self) -> bool {
        self.stats.seconds > 0.0 && self.stats.peak == 0.0
    }
}

/// A complete WAV file for 16 kHz mono PCM.
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let len = (pcm.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + pcm.len() * 2);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&len.to_le_bytes());
    pcm.iter().for_each(|s| v.extend_from_slice(&s.to_le_bytes()));
    v
}

/// Splits a long recording into parts of at most `max` samples, each cut at the
/// quietest moment in the last fifth of the part.
pub fn split(pcm: &[i16], max: usize) -> Vec<&[i16]> {
    const WIN: usize = RATE as usize / 5;
    let mut parts = Vec::new();
    let mut rest = pcm;
    while rest.len() > max && max > WIN * 2 {
        let from = max - max / 5;
        let energy = |i: usize| -> u64 {
            rest[i..i + WIN].iter().map(|s| u64::from(s.unsigned_abs()).pow(2)).sum()
        };
        let cut = (from.min(max - WIN)..=max - WIN)
            .step_by(WIN / 4)
            .min_by_key(|i| energy(*i))
            .map_or(max, |i| i + WIN / 2);
        let (a, b) = rest.split_at(cut);
        parts.push(a);
        rest = b;
    }
    parts.push(rest);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, secs: f64, amp: f64) -> Vec<f32> {
        let w = 2.0 * std::f64::consts::PI * hz / f64::from(rate);
        (0..(f64::from(rate) * secs) as usize)
            .map(|i| (amp * (w * i as f64).sin()) as f32)
            .collect()
    }

    fn rms(pcm: &[i16]) -> f64 {
        let mid = &pcm[pcm.len() / 4..pcm.len() * 3 / 4];
        (mid.iter().map(|s| (f64::from(*s) / 32767.0).powi(2)).sum::<f64>() / mid.len() as f64)
            .sqrt()
    }

    fn capture(rate: u32, data: &[f32], channels: u16, chunk: usize) -> Recording {
        let mut c = Capture::new(channels, rate, 0.0, 60);
        data.chunks(chunk * channels as usize).for_each(|d| c.push(d));
        c.finish()
    }

    #[test]
    fn keeps_speech_and_removes_what_would_alias() {
        for rate in [8_000, 16_000, 22_050, 24_000, 44_100, 48_000, 96_000] {
            let r = capture(rate, &tone(rate, 1000.0, 1.0, 0.5), 1, 480);
            assert!((rms(&r.pcm) - 0.3535).abs() < 0.004, "{rate}: {}", rms(&r.pcm));
            assert!((r.pcm.len() as i64 - 16_000).abs() <= 2, "{rate}: {}", r.pcm.len());
            assert!((r.stats.seconds - 1.0).abs() < 1e-6);
        }
        // 6 kHz stays, 10 kHz would fold back to 6 kHz and has to be gone.
        assert!(rms(&capture(48_000, &tone(48_000, 6000.0, 1.0, 0.5), 1, 480).pcm) > 0.33);
        for (rate, hz) in [(48_000, 10_000.0), (44_100, 9_500.0), (96_000, 20_000.0)] {
            let r = rms(&capture(rate, &tone(rate, hz, 1.0, 0.5), 1, 480).pcm);
            assert!(r < 0.0005, "{rate} {hz}: {r}");
        }
    }

    #[test]
    fn block_size_does_not_change_the_result() {
        let t = tone(44_100, 440.0, 0.5, 0.3);
        let a = capture(44_100, &t, 1, 7);
        let b = capture(44_100, &t, 1, 4096);
        assert_eq!(a.pcm, b.pcm);
    }

    #[test]
    fn a_microphone_on_one_channel_keeps_its_level() {
        let m = tone(48_000, 500.0, 1.0, 0.5);
        let one: Vec<f32> = m.iter().flat_map(|s| [*s, 0.0]).collect();
        let both: Vec<f32> = m.iter().flat_map(|s| [*s, *s]).collect();
        for data in [one, both] {
            let r = capture(48_000, &data, 2, 512);
            assert!((rms(&r.pcm) - 0.3535).abs() < 0.004);
            assert!((r.stats.rms - 0.3535).abs() < 0.004);
            assert!((r.stats.seconds - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn silence_rule_is_the_original_one() {
        let rule = SilenceRule { energy: 0.005, peak: 0.02, min_seconds: 0.2 };
        let r = |amp, secs| capture(48_000, &tone(48_000, 300.0, secs, amp), 1, 480);
        assert!(r(0.5, 0.1).is_silence(&rule), "short press");
        assert!(r(0.004, 1.0).is_silence(&rule), "quiet");
        assert!(!r(0.03, 1.0).is_silence(&rule), "loud enough");
        assert!(r(0.0, 1.0).is_digital_zero() && !r(0.001, 1.0).is_digital_zero());
        assert!(Recording::default().is_silence(&rule) && !Recording::default().is_digital_zero());
    }

    #[test]
    fn gain_is_applied_and_cannot_overflow() {
        let t = tone(16_000, 300.0, 1.0, 0.1);
        let run = |db| {
            let mut c = Capture::new(1, 16_000, db, 60);
            c.push(&t);
            c.finish()
        };
        assert!((rms(&run(6.0206).pcm) / rms(&run(0.0).pcm) - 2.0).abs() < 0.01);
        let loud = run(30.0);
        assert_eq!(loud.pcm.iter().max(), Some(&32767));
        let mut c = Capture::new(1, 16_000, 0.0, 60);
        c.push(&[f32::NAN, f32::INFINITY, 0.5]);
        assert_eq!(c.finish().pcm[..2], [0, 0]);
    }

    #[test]
    fn wav_header_is_correct() {
        let w = wav(&[1, -1]);
        assert_eq!(w.len(), 48);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 40);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&w[44..], [1, 0, 255, 255]);
    }

    #[test]
    fn long_recordings_are_cut_in_a_pause() {
        let sec = RATE as usize;
        let mut pcm = vec![1000i16; sec * 10];
        pcm[sec * 9 / 2..sec * 9 / 2 + sec / 2].fill(0);
        let parts = split(&pcm, sec * 5);
        assert_eq!(parts.iter().map(|p| p.len()).sum::<usize>(), pcm.len());
        assert!(parts.iter().all(|p| p.len() <= sec * 5));
        assert!((sec * 9 / 2..=sec * 5).contains(&parts[0].len()));
        assert_eq!(split(&pcm, sec * 20).len(), 1);
    }
}
