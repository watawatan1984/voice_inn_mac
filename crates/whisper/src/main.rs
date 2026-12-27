//! `voice-in-whisper`: speech recognition without a network.
//!
//! `transcribe --model FILE [--gpu 1] [--language ja] [--prompt HINT]`
//!     loads the model at once, reads 16 kHz mono signed 16-bit PCM from
//!     standard input until it ends, and prints the text.
//! `download URL FILE SHA256`
//!     fetches a model, printing `DONE_BYTES TOTAL_BYTES` lines as it goes. An
//!     interrupted download continues where it stopped. A file with another
//!     checksum is thrown away.

mod download;

use std::io::Read;
use std::process::ExitCode;
use voice_in_core::context::echoes;
use whisper_rs::{
    install_logging_hooks, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters,
    WhisperState,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["transcribe", rest @ ..] => transcribe(rest),
        ["download", url, file, sum] => download::run(url, file.as_ref(), sum),
        _ => Err("usage: transcribe --model FILE | download URL FILE SHA256".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn option<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1])
}

fn transcribe(args: &[&str]) -> Result<(), String> {
    let model = option(args, "--model").ok_or("--model is missing")?;
    let gpu = option(args, "--gpu") != Some("0");
    let language = option(args, "--language").unwrap_or("ja");
    // Null bytes would make the C side panic.
    let prompt = option(args, "--prompt").unwrap_or("").replace('\0', "");

    // Without a log backend this silences whisper.cpp's chatter.
    install_logging_hooks();
    let mut params = WhisperContextParameters::default();
    params.use_gpu(gpu).flash_attn(gpu);
    let ctx = WhisperContext::new_with_params(model, params)
        .map_err(|e| format!("could not load the model: {e}"))?;
    let mut state = ctx.create_state().map_err(|e| format!("not enough memory: {e}"))?;

    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let mut pcm: Vec<f32> = bytes
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    drop(bytes);
    // whisper.cpp returns nothing for less than a second of audio.
    let least = 16_000 * 11 / 10;
    if pcm.len() < least {
        pcm.resize(least, 0.0);
    }

    let mut text = recognize(&mut state, &pcm, gpu, language, &prompt)?;
    if echoes(&text, &prompt) {
        // The model repeated the hint instead of listening. Without the hint it
        // has nothing to repeat.
        text = recognize(&mut state, &pcm, gpu, language, "")?;
    }
    println!("{text}");
    Ok(())
}

fn recognize(
    state: &mut WhisperState,
    pcm: &[f32],
    gpu: bool,
    language: &str,
    prompt: &str,
) -> Result<String, String> {
    let mut p = FullParams::new(SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 });
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    p.set_n_threads(cores.min(if gpu { 4 } else { 8 }) as i32);
    p.set_language(Some(language));
    p.set_temperature(0.0);
    if !prompt.trim().is_empty() {
        p.set_initial_prompt(prompt);
    }
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_special(false);
    p.set_print_timestamps(false);
    state.full(p, pcm).map_err(|e| format!("recognition failed: {e}"))?;

    let mut text = Vec::new();
    for s in state.as_iter() {
        // A character can be split between two segments, so join bytes first.
        text.extend_from_slice(s.to_bytes().map_err(|e| e.to_string())?);
    }
    Ok(String::from_utf8_lossy(&text).trim().to_string())
}
