use super::{base_url, parse, timeout_for, Endpoint, Http, Reply};
use crate::audio;
use crate::config::Config;
use crate::context::echoes;
use crate::models::GROQ_WHISPER;
use crate::session::Transcript;

const BOUNDARY: &str = "----voice-in-7d1f0c5e9b2a4386";

pub fn base(cfg: &Config) -> String {
    base_url(cfg, "GROQ_BASE_URL", "https://api.groq.com")
}

/// Whisper turns the speech into text.
pub(super) fn transcribe(
    at: &Endpoint,
    http: &Http,
    pcm: &[i16],
    hint: &str,
) -> Result<Transcript, String> {
    let auth = format!("Bearer {}", at.key()?);
    let kind = format!("multipart/form-data; boundary={BOUNDARY}");
    let ask = |model: &str, hint: &str| -> Result<Reply, String> {
        let headers = [("Authorization", auth.as_str()), ("Content-Type", kind.as_str())];
        let path = "/openai/v1/audio/transcriptions";
        at.post(http, path, &headers, &form(model, pcm, hint), timeout_for(pcm))
    };
    let mut out = Transcript::default();
    let mut model = at.model.as_str();
    let mut reply = ask(model, hint)?;
    if model != GROQ_WHISPER && is_gone(&reply) {
        // The words just spoken should not be lost over a retired model.
        let names = [("old", model), ("new", GROQ_WHISPER)];
        out.note = Some(at.say("note_model_fallback", &names));
        model = GROQ_WHISPER;
        reply = ask(model, hint)?;
    }
    if reply.status == 200 && echoes(reply.body.trim(), hint) {
        reply = ask(model, "")?;
    }
    if reply.status != 200 {
        return Err(at.error(reply.status, &parse(&reply)));
    }
    out.text = reply.body.trim().to_string();
    Ok(out)
}

fn is_gone(r: &Reply) -> bool {
    r.status == 404 || (r.status == 400 && r.body.contains("model"))
}

fn form(model: &str, pcm: &[i16], hint: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(pcm.len() * 2 + 2048);
    let fields = [
        ("model", model),
        ("language", "ja"),
        ("temperature", "0"),
        ("prompt", hint),
        ("response_format", "text"),
    ];
    for (name, value) in fields {
        // Our own boundary cannot be allowed to appear in user text.
        let value = value.replace(BOUNDARY, "");
        b.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    b.extend_from_slice(
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
            .as_bytes(),
    );
    b.extend_from_slice(&audio::wav(pcm));
    b.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    b
}
