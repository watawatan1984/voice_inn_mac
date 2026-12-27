use super::{base_url, timeout_for, Choice, Http, Job, Reply};
use crate::audio;
use crate::config::Config;
use crate::models::GEMINI_DEFAULT;
use crate::session::Transcript;
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

/// A request may hold 20 MB, text and base64 included. This many samples come
/// to about 18 MB, or seven minutes; anything longer goes in parts.
const MAX_SAMPLES: usize = 6_750_000;

pub fn base(cfg: &Config) -> String {
    base_url(cfg, "GOOGLE_GEMINI_BASE_URL", "https://generativelanguage.googleapis.com")
}

/// Transcription needs no deliberation, and thinking is most of the waiting
/// time. This is the least each model accepts according to its documentation.
fn thinking(model: &str) -> Option<Value> {
    let has = |s: &str| model.starts_with(s);
    if has("gemini-2.5-flash") && !has("gemini-2.5-flash-lite") {
        Some(json!({"thinkingBudget": 0}))
    } else if has("gemini-3.8-flash") {
        Some(json!({"thinkingLevel": "low"}))
    } else if ["gemini-3.6-flash", "gemini-3.5-flash-lite", "gemini-3.1-flash-lite"]
        .into_iter()
        .any(has)
    {
        Some(json!({"thinkingLevel": "minimal"}))
    } else {
        None
    }
}

fn body(pcm: &[i16], prompt: &str, thinking: Option<Value>) -> Vec<u8> {
    let mut config = json!({"temperature": 0.0});
    if let Some(t) = thinking {
        config["thinkingConfig"] = t;
    }
    // Written by hand so that the audio is not copied through a JSON tree.
    let mut s = String::with_capacity(pcm.len() * 8 / 3 + prompt.len() * 2 + 512);
    s.push_str(
        r#"{"contents":[{"role":"user","parts":[{"inline_data":{"mime_type":"audio/wav","data":""#,
    );
    base64::engine::general_purpose::STANDARD.encode_string(audio::wav(pcm), &mut s);
    s.push_str(r#""}},{"text":"#);
    s.push_str(&json!(prompt).to_string());
    s.push_str(r#"}]}],"generationConfig":"#);
    s.push_str(&config.to_string());
    s.push('}');
    s.into_bytes()
}

pub fn transcribe(job: &Job, http: &Http, pcm: &[i16]) -> Result<Transcript, String> {
    let mut out = Transcript::default();
    let mut model = job.gemini_model.clone();
    for part in audio::split(pcm, MAX_SAMPLES) {
        let make = |thinking| body(part, &job.prompts.gemini, thinking);
        let answer = ask(job, http, &mut model, &mut out.note, timeout_for(part), &make)?;
        out.text.push_str(&text_of(job, &answer)?);
    }
    Ok(out)
}

pub fn write(job: &Job, http: &Http, system: &str, text: &str) -> Result<Transcript, String> {
    let make = |thinking: Option<Value>| {
        let mut b = json!({
            "system_instruction": {"parts": [{"text": system}]},
            "contents": [{"role": "user", "parts": [{"text": text}]}],
        });
        if let Some(t) = thinking {
            b["generationConfig"] = json!({ "thinkingConfig": t });
        }
        b.to_string().into_bytes()
    };
    let mut out = Transcript::default();
    let mut model = job.gemini_model.clone();
    let answer = ask(job, http, &mut model, &mut out.note, Duration::from_secs(60), &make)?;
    out.text = text_of(job, &answer)?;
    Ok(out)
}

pub fn act(
    job: &Job,
    http: &Http,
    system: &str,
    text: &str,
    tools: Vec<Value>,
) -> Result<Choice, String> {
    let make = |thinking: Option<Value>| {
        let mut b = json!({
            "system_instruction": {"parts": [{"text": system}]},
            "contents": [{"role": "user", "parts": [{"text": text}]}],
            "tools": [{"functionDeclarations": tools}],
            // Always a tool, so that nothing said in passing is lost.
            "toolConfig": {"functionCallingConfig": {"mode": "ANY"}},
        });
        // Choosing well is worth a moment's thought where a model offers it.
        if let Some(t) = thinking {
            let t =
                if t["thinkingLevel"].is_string() { json!({"thinkingLevel": "low"}) } else { t };
            b["generationConfig"] = json!({ "thinkingConfig": t });
        }
        b.to_string().into_bytes()
    };
    let mut out = Choice::default();
    let mut model = job.gemini_model.clone();
    for last in [false, true] {
        let answer = ask(job, http, &mut model, &mut out.note, Duration::from_secs(60), &make)?;
        let parts = answer["candidates"][0]["content"]["parts"].as_array();
        for call in parts.into_iter().flatten().map(|p| &p["functionCall"]) {
            if let Some(name) = call["name"].as_str() {
                out.calls.push((name.to_string(), call["args"].clone()));
            }
        }
        if !out.calls.is_empty() {
            break;
        }
        // A malformed call is worth a second try; a refusal is not.
        let garbled = answer["candidates"][0]["finishReason"] == "MALFORMED_FUNCTION_CALL";
        if last || !garbled {
            let text = text_of(job, &answer)?;
            if !text.is_empty() {
                out.calls.push(("answer".to_string(), json!({ "text": text })));
            }
            break;
        }
    }
    Ok(out)
}

type MakeBody<'a> = &'a dyn Fn(Option<Value>) -> Vec<u8>;

fn ask(
    job: &Job,
    http: &Http,
    model: &mut String,
    note: &mut Option<String>,
    timeout: Duration,
    make: MakeBody,
) -> Result<Value, String> {
    let mut reply = send(job, http, model, timeout, make)?;
    if reply.status == 404 && model != GEMINI_DEFAULT {
        // Google retires models, and some only answer accounts that used
        // them before. The words just spoken should not be lost over that.
        *note = Some(job.msg("note_model_fallback", &[("old", model), ("new", GEMINI_DEFAULT)]));
        *model = GEMINI_DEFAULT.to_string();
        reply = send(job, http, model, timeout, make)?;
    }
    if reply.status != 200 {
        return Err(job.api_error(&reply));
    }
    serde_json::from_str(&reply.body).map_err(|e| job.msg("err_api", &[("error", &e.to_string())]))
}

fn send(
    job: &Job,
    http: &Http,
    model: &str,
    timeout: Duration,
    make: MakeBody,
) -> Result<Reply, String> {
    let path = format!("/v1beta/models/{model}:generateContent");
    let headers = [("x-goog-api-key", job.key()?), ("Content-Type", "application/json")];
    let post = |thinking: Option<Value>| {
        http.post(&job.base, &path, &headers, &make(thinking), timeout)
            .map_err(|e| job.http_error(e))
    };
    let level = thinking(model);
    let tried = level.is_some();
    let reply = post(level)?;
    if tried && reply.status == 400 && reply.body.to_lowercase().contains("thinking") {
        return post(None);
    }
    Ok(reply)
}

fn text_of(job: &Job, v: &Value) -> Result<String, String> {
    let candidate = &v["candidates"][0];
    let text: String = candidate["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["thought"].as_bool() != Some(true))
        .filter_map(|p| p["text"].as_str())
        .collect();
    let text = text.trim();
    let blocked = !v["promptFeedback"]["blockReason"].is_null()
        || !matches!(candidate["finishReason"].as_str(), None | Some("STOP" | "MAX_TOKENS"));
    if text.is_empty() && blocked {
        return Err(job.msg("err_blocked", &[]));
    }
    Ok(text.to_string())
}
