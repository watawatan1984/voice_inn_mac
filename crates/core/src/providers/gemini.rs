use super::{base_url, detail, parse, Answer, Choice, Endpoint, Http, Reply};
use crate::config::Config;
use crate::models::{is_name, GEMINI_DEFAULT};
use serde_json::{json, Value};
use std::time::Duration;

pub fn base(cfg: &Config) -> String {
    base_url(cfg, "GOOGLE_GEMINI_BASE_URL", "https://generativelanguage.googleapis.com")
}

/// Polishing needs no deliberation, and thinking is most of the waiting time.
/// This is the least each model accepts according to its documentation.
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

fn question(system: &str, text: &str) -> Value {
    json!({
        "system_instruction": {"parts": [{"text": system}]},
        "contents": [{"role": "user", "parts": [{"text": text}]}],
    })
}

pub(super) fn write(
    at: &Endpoint,
    http: &Http,
    system: &str,
    text: &str,
    limit: Duration,
) -> Result<Answer, String> {
    let make = |thinking: Option<Value>| {
        let mut b = question(system, text);
        if let Some(t) = thinking {
            b["generationConfig"] = json!({ "thinkingConfig": t });
        }
        b.to_string().into_bytes()
    };
    let mut out = Answer::default();
    let mut model = at.model.clone();
    let answer = ask(at, http, &mut model, &mut out.note, limit, &make)?;
    out.text = text_of(at, &answer)?;
    out.cut = answer["candidates"][0]["finishReason"] == "MAX_TOKENS";
    Ok(out)
}

pub(super) fn act(
    at: &Endpoint,
    http: &Http,
    system: &str,
    text: &str,
    tools: Vec<Value>,
) -> Result<Choice, String> {
    let make = |thinking: Option<Value>| {
        let mut b = question(system, text);
        b["tools"] = json!([{ "functionDeclarations": tools }]);
        // Always a tool, so that nothing said in passing is lost.
        b["toolConfig"] = json!({"functionCallingConfig": {"mode": "ANY"}});
        // Choosing well is worth a moment's thought where a model offers it.
        if let Some(t) = thinking {
            let t =
                if t["thinkingLevel"].is_string() { json!({"thinkingLevel": "low"}) } else { t };
            b["generationConfig"] = json!({ "thinkingConfig": t });
        }
        b.to_string().into_bytes()
    };
    let mut out = Choice::default();
    let mut model = at.model.clone();
    for last in [false, true] {
        let answer = ask(at, http, &mut model, &mut out.note, Duration::from_secs(60), &make)?;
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
            let text = text_of(at, &answer)?;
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
    at: &Endpoint,
    http: &Http,
    model: &mut String,
    note: &mut Option<String>,
    limit: Duration,
    make: MakeBody,
) -> Result<Value, String> {
    let mut reply = send(at, http, model, limit, make)?;
    if reply.status == 404 && model != GEMINI_DEFAULT {
        // Google retires models, and some only answer accounts that used
        // them before. That should not keep the user from working.
        *note = Some(at.say("note_model_fallback", &[("old", model), ("new", GEMINI_DEFAULT)]));
        *model = GEMINI_DEFAULT.to_string();
        reply = send(at, http, model, limit, make)?;
    }
    if reply.status == 200 {
        return Ok(parse(&reply));
    }
    let body = parse(&reply);
    if detail(&body).to_lowercase().contains("function calling") {
        return Err(at.say("err_no_tools", &[("model", model)]));
    }
    Err(at.error(reply.status, &body))
}

fn send(
    at: &Endpoint,
    http: &Http,
    model: &str,
    limit: Duration,
    make: MakeBody,
) -> Result<Reply, String> {
    if !is_name(model) || model.contains('/') {
        return Err(at.no_model(model));
    }
    let path = format!("/v1beta/models/{model}:generateContent");
    let headers = [("x-goog-api-key", at.key()?), ("Content-Type", "application/json")];
    let post = |thinking: Option<Value>| at.post(http, &path, &headers, &make(thinking), limit);
    let level = thinking(model);
    let tried = level.is_some();
    let reply = post(level)?;
    if tried && reply.status == 400 && reply.body.to_lowercase().contains("thinking") {
        return post(None);
    }
    Ok(reply)
}

fn text_of(at: &Endpoint, v: &Value) -> Result<String, String> {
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
    if blocked && text.is_empty() {
        return Err(at.say("err_blocked", &[]));
    }
    Ok(text.to_string())
}
