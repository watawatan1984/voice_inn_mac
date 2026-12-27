//! Microphone input. One thread owns the audio stream, so opening a device
//! (which can take a while, above all with Bluetooth) never blocks the screen.

use crate::log::{info, warning};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use voice_in_core::audio::{Capture, Recording};
use voice_in_core::config::InputDevice;
use voice_in_core::lock;

#[derive(Clone, Debug)]
pub struct Input {
    pub device: InputDevice,
    pub gain_db: f64,
}

enum Cmd {
    Start(Input, u32, Instant),
    Stop(Box<dyn FnOnce(Recording) + Send>),
    MeterOn(Input),
    MeterOff,
}

/// Told about trouble with the stream: `true` when it never started.
type OnError = Arc<dyn Fn(bool, String) + Send + Sync>;

pub struct Recorder {
    tx: Sender<Cmd>,
    /// Loudness for the microphone test, as `f32` bits.
    level: Arc<AtomicU32>,
}

impl Recorder {
    pub fn new(on_error: impl Fn(bool, String) + Send + Sync + 'static) -> Self {
        let (tx, rx) = channel();
        let level = Arc::new(AtomicU32::new(0));
        let meter_level = level.clone();
        let on_error: OnError = Arc::new(on_error);
        std::thread::Builder::new()
            .name("audio".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let mut recording: Option<(Stream, Sink)> = None;
                let mut meter: Option<Stream> = None;
                for cmd in rx {
                    match cmd {
                        Cmd::Start(input, max, asked) => {
                            recording = match start(&input, max, &on_error) {
                                Ok(r) => {
                                    info!(
                                        "microphone open after {} ms",
                                        asked.elapsed().as_millis()
                                    );
                                    Some(r)
                                }
                                Err(e) => {
                                    warning!("recording did not start: {e}");
                                    on_error(true, e);
                                    None
                                }
                            };
                        }
                        Cmd::Stop(done) => {
                            // Hand over first. Closing the device can take a
                            // while, and nobody should wait for that.
                            let (stream, r) = match recording.take() {
                                Some((stream, sink)) => (Some(stream), lock(&sink).take()),
                                None => (None, None),
                            };
                            done(r.map(Capture::finish).unwrap_or_default());
                            drop(stream);
                        }
                        Cmd::MeterOn(input) => {
                            meter = open_meter(&input, &meter_level)
                                .map_err(|e| on_error(true, e))
                                .ok();
                        }
                        Cmd::MeterOff => {
                            meter = None;
                            meter_level.store(0, Ordering::Relaxed);
                        }
                    }
                }
                drop(meter);
            })
            .expect("the system can start a thread");
        Self { tx, level }
    }

    pub fn start(&self, input: Input, max_seconds: u32) {
        let _ = self.tx.send(Cmd::Start(input, max_seconds, Instant::now()));
    }

    /// Ends the recording and hands it to `done` on the audio thread. Empty if
    /// none was running.
    pub fn stop(&self, done: impl FnOnce(Recording) + Send + 'static) {
        let _ = self.tx.send(Cmd::Stop(Box::new(done)));
    }

    pub fn meter_on(&self, input: Input) {
        let _ = self.tx.send(Cmd::MeterOn(input));
    }

    pub fn meter_off(&self) {
        let _ = self.tx.send(Cmd::MeterOff);
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

/// `(identifier, name)` of every microphone.
pub fn devices() -> Vec<(String, String)> {
    let Ok(all) = cpal::default_host().input_devices() else { return Vec::new() };
    all.filter_map(|d| Some((d.id().ok()?.to_string(), d.description().ok()?.name().to_string())))
        .collect()
}

/// The identifier behind a position saved by the Python version.
pub fn id_of_index(index: usize) -> Option<String> {
    devices().into_iter().nth(index).map(|(id, _)| id)
}

fn find(device: &InputDevice) -> Option<Device> {
    let host = cpal::default_host();
    match device {
        InputDevice::Default => None,
        InputDevice::Index(i) => host.input_devices().ok()?.nth(*i),
        InputDevice::Id(id) => {
            host.input_devices().ok()?.find(|d| d.id().is_ok_and(|i| i.to_string() == *id))
        }
    }
    .or_else(|| {
        if *device != InputDevice::Default {
            // Unplugged: record with what is there rather than not at all.
            warning!("the chosen microphone is not connected; using the default one");
        }
        host.default_input_device()
    })
}

/// Where the audio thread of the system leaves the samples.
type Sink = Arc<Mutex<Option<Capture>>>;
type OpenConfig = (Device, StreamConfig, SampleFormat);

fn open(input: &Input) -> Result<OpenConfig, String> {
    let device = find(&input.device).ok_or("no microphone")?;
    // The device's own current format. Asking for another one would change it
    // for every other app that is using the microphone.
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    Ok((device, config.config(), config.sample_format()))
}

fn start(input: &Input, max: u32, on_error: &OnError) -> Result<(Stream, Sink), String> {
    let (device, config, format) = open(input)?;
    let capture = Capture::new(config.channels, config.sample_rate, input.gain_db, max);
    let capture = Arc::new(Mutex::new(Some(capture)));
    let sink = capture.clone();
    let report = on_error.clone();
    let stream = build(
        &device,
        config,
        format,
        move |data| {
            if let Some(c) = lock(&sink).as_mut() {
                c.push(data);
            }
        },
        move |e| report(false, e),
    )?;
    stream.play().map_err(|e| e.to_string())?;
    info!("recording at {} Hz, {} channel(s)", config.sample_rate, config.channels);
    Ok((stream, capture))
}

fn open_meter(input: &Input, level: &Arc<AtomicU32>) -> Result<Stream, String> {
    let (device, config, format) = open(input)?;
    let gain = 10f64.powf(input.gain_db / 20.0) as f32;
    let level = level.clone();
    let stream = build(
        &device,
        config,
        format,
        move |data| {
            let sum: f32 = data.iter().map(|s| (s * gain).powi(2)).sum();
            let rms = (sum / data.len().max(1) as f32).sqrt();
            level.store(rms.to_bits(), Ordering::Relaxed);
        },
        |_| {},
    )?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn build(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    data: impl FnMut(&[f32]) + Send + 'static,
    error: impl Fn(String) + Send + 'static,
) -> Result<Stream, String> {
    match format {
        SampleFormat::F32 => typed::<f32>(device, config, data, error),
        SampleFormat::I16 => typed::<i16>(device, config, data, error),
        SampleFormat::I32 => typed::<i32>(device, config, data, error),
        SampleFormat::U16 => typed::<u16>(device, config, data, error),
        other => Err(format!("unsupported sample format {other}")),
    }
}

fn typed<T: SizedSample + Send + 'static>(
    device: &Device,
    config: StreamConfig,
    mut data: impl FnMut(&[f32]) + Send + 'static,
    error: impl Fn(String) + Send + 'static,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let mut buf: Vec<f32> = Vec::with_capacity(8192);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |d: &[T], _| {
                buf.clear();
                buf.extend(d.iter().map(|s| f32::from_sample(*s)));
                data(&buf);
            },
            move |e| {
                use cpal::ErrorKind::{BackendError, DeviceNotAvailable, StreamInvalidated};
                warning!("audio: {e}");
                // Anything else (a brief dropout, say) does not end a recording.
                if matches!(e.kind(), DeviceNotAvailable | StreamInvalidated | BackendError) {
                    error(e.to_string());
                }
            },
            Some(Duration::from_secs(5)),
        )
        .map_err(|e| e.to_string())
}
