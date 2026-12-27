use super::{base_url, timeout_for, Http, Job};
use crate::audio;
use crate::config::Config;
use crate::context::echoes;
use crate::models::GROQ_REFINE;
use crate::session::Transcript;
use serde_json::{json, Value};
use std::time::Duration;

const BOUNDARY: &str = "----voice-in-7d1f0c5e9b2a4386";

pub fn base(cfg: &Config) -> String {
    base_url(cfg, "GROQ_BASE_URL", "https://api.groq.com")
}

/// Whisper turns the speech into text, then a language model tidies it up.
pub fn transcribe(job: &Job, http: &Http, pcm: &[i16]) -> Result<Transcript, String> {
    let auth = format!("Bearer {}", job.key()?);
    let kind = format!("multipart/form-data; boundary={BOUNDARY}");
    let listen = |hint: &str| {
        let headers = [("Authorization", auth.as_str()), ("Content-Type", kind.as_str())];
        let path = "/openai/v1/audio/transcriptions";
        let reply = http
            .post(&job.base, path, &headers, &form(job, pcm, hint), timeout_for(pcm))
            .map_err(|e| job.http_error(e))?;
        if reply.status == 200 {
            Ok(reply.body.trim().to_string())
        } else {
            Err(job.api_error(&reply))
        }
    };
    let mut raw = listen(&job.prompts.whisper)?;
    if echoes(&raw, &job.prompts.whisper) {
        raw = listen("")?;
    }
    if raw.is_empty() {
        return Ok(Transcript::default());
    }
    let raw = raw.as_str();
    let mut note = None;
    let mut refined = refine(job, http, &auth, raw, &job.groq_refine);
    if matches!(refined, Err(Some(404 | 400))) && job.groq_refine != GROQ_REFINE {
        note = Some(
            job.msg("note_model_fallback", &[("old", &job.groq_refine), ("new", GROQ_REFINE)]),
        );
        refined = refine(job, http, &auth, raw, GROQ_REFINE);
    }
    Ok(match refined {
        Ok(text) => Transcript { text, note },
        // Unpolished words are worth more than none.
        Err(_) => Transcript { text: raw.to_string(), note: Some(job.msg("note_unrefined", &[])) },
    })
}

fn form(job: &Job, pcm: &[i16], hint: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(pcm.len() * 2 + 2048);
    let fields = [
        ("model", job.groq_whisper.as_str()),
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

/// `Err` holds the HTTP status when there was one.
fn refine(
    job: &Job,
    http: &Http,
    auth: &str,
    raw: &str,
    model: &str,
) -> Result<String, Option<u16>> {
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": job.prompts.refine},
            {"role": "user", "content": raw},
        ],
        "temperature": 0.0,
    });
    if model.starts_with("openai/gpt-oss") {
        body["reasoning_effort"] = json!("low");
        body["include_reasoning"] = json!(false);
    } else if model.starts_with("qwen/") {
        body["reasoning_effort"] = json!("none");
    }
    let reply = http
        .post(
            &job.base,
            "/openai/v1/chat/completions",
            &[("Authorization", auth), ("Content-Type", "application/json")],
            body.to_string().as_bytes(),
            Duration::from_secs(60),
        )
        .map_err(|_| None)?;
    if reply.status != 200 {
        return Err(Some(reply.status));
    }
    let v: Value = serde_json::from_str(&reply.body).unwrap_or_default();
    let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").trim();
    if text.is_empty() {
        Err(None)
    } else {
        Ok(text.to_string())
    }
}
