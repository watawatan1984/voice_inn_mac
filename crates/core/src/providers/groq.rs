use super::{base_url, timeout_for, Choice, Http, HttpError, Job, Reply};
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
    if job.verbatim {
        return Ok(Transcript { text: raw, ..Default::default() });
    }
    let (reply, note) =
        chat(job, http, &|model| question(model, &job.prompts.refine, &raw, Some(0.0)))?;
    Ok(match reply.ok().filter(|r| r.status == 200).map(|r| content(&r).0) {
        Some(text) if !text.is_empty() => Transcript { text, note, ..Default::default() },
        // Unpolished words are worth more than none.
        _ => Transcript {
            text: raw,
            note: Some(job.msg("note_unrefined", &[])),
            ..Default::default()
        },
    })
}

pub fn write(job: &Job, http: &Http, system: &str, text: &str) -> Result<Transcript, String> {
    let (reply, mut note) = chat(job, http, &|model| question(model, system, text, None))?;
    let reply = reply.map_err(|e| job.http_error(e))?;
    if reply.status != 200 {
        return Err(job.api_error(&reply));
    }
    let (text, cut) = content(&reply);
    if cut {
        note = Some(job.msg("assist_cut", &[]));
    }
    Ok(Transcript { text, note, ..Default::default() })
}

pub fn act(
    job: &Job,
    http: &Http,
    system: &str,
    text: &str,
    tools: Vec<Value>,
) -> Result<Choice, String> {
    let tools: Vec<Value> = tools.into_iter().map(one_at_a_time).collect();
    let make = |model: &str| {
        let mut b = question(model, system, text, Some(0.2));
        b["tools"] = json!(tools);
        b["tool_choice"] = json!("required");
        b
    };
    let mut answer = chat(job, http, &make)?;
    // How Groq reports that its model garbled a call. The next try is
    // usually fine.
    if matches!(&answer.0, Ok(r) if r.status == 400 && r.body.contains("failed_generation")) {
        answer = chat(job, http, &make)?;
    }
    let (reply, note) = answer;
    let reply = reply.map_err(|e| job.http_error(e))?;
    if reply.status != 200 {
        return Err(job.api_error(&reply));
    }
    let v: Value = serde_json::from_str(&reply.body).unwrap_or_default();
    let message = &v["choices"][0]["message"];
    let mut out = Choice { note, ..Default::default() };
    for call in message["tool_calls"].as_array().into_iter().flatten().map(|c| &c["function"]) {
        let Some(name) = call["name"].as_str() else { continue };
        let args = call["arguments"].as_str().unwrap_or("");
        let args: Value = serde_json::from_str(args).unwrap_or_default();
        let rest = args[REST].as_str().map(str::trim).filter(|r| !r.is_empty());
        out.rest = rest.map(str::to_string).or(out.rest);
        out.calls.push((name.to_string(), args));
    }
    let said = content(&reply).0;
    if out.calls.is_empty() && !said.is_empty() {
        out.calls.push(("answer".to_string(), json!({ "text": said })));
    }
    Ok(out)
}

const REST: &str = "still_to_do";

/// These models choose a single tool per answer. So each tool also asks for
/// what is left, which then becomes a request of its own. Those are the user's
/// words, never something a tool found.
fn one_at_a_time(mut tool: Value) -> Value {
    tool["parameters"]["properties"][REST] = json!({
        "type": "string",
        "description": "Only if the user asked for several different things: the parts this call does not cover, in the user's words",
    });
    json!({ "type": "function", "function": tool })
}

/// What the language model wrote, and whether it had to stop early.
fn content(reply: &Reply) -> (String, bool) {
    let v: Value = serde_json::from_str(&reply.body).unwrap_or_default();
    let choice = &v["choices"][0];
    let text = choice["message"]["content"].as_str().unwrap_or("").trim().to_string();
    (text, choice["finish_reason"] == "length")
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

type Answer = Result<Reply, HttpError>;

/// Asks the language model, and its successor when it is gone, which the
/// second value then tells. Fails only without a key.
fn chat(
    job: &Job,
    http: &Http,
    make: &dyn Fn(&str) -> Value,
) -> Result<(Answer, Option<String>), String> {
    let auth = format!("Bearer {}", job.key()?);
    let ask = |model: &str| {
        http.post(
            &job.base,
            "/openai/v1/chat/completions",
            &[("Authorization", auth.as_str()), ("Content-Type", "application/json")],
            make(model).to_string().as_bytes(),
            Duration::from_secs(60),
        )
    };
    let first = ask(&job.groq_refine);
    let gone = matches!(&first, Ok(r) if matches!(r.status, 400 | 404));
    if gone && job.groq_refine != GROQ_REFINE {
        let names = [("old", job.groq_refine.as_str()), ("new", GROQ_REFINE)];
        return Ok((ask(GROQ_REFINE), Some(job.msg("note_model_fallback", &names))));
    }
    Ok((first, None))
}

fn question(model: &str, system: &str, text: &str, temperature: Option<f64>) -> Value {
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": text},
        ],
    });
    if let Some(t) = temperature {
        body["temperature"] = json!(t);
    }
    if model.starts_with("openai/gpt-oss") {
        body["reasoning_effort"] = json!("low");
        body["include_reasoning"] = json!(false);
    } else if model.starts_with("qwen/") {
        body["reasoning_effort"] = json!("none");
    }
    body
}
