//! OpenRouter and NVIDIA, which both speak OpenAI's chat format.

use super::{base_url, detail, parse, Answer, Brain, Choice, Http, Reply};
use crate::config::{Ai, Config};
use crate::models::is_name;
use serde_json::{json, Value};
use std::time::Duration;

/// Enough for the answer and a little thinking. NVIDIA's documentation gives
/// this as the most a request may ask for.
const TOKENS: usize = 4096;

pub fn openrouter(cfg: &Config) -> String {
    base_url(cfg, "OPENROUTER_BASE_URL", "https://openrouter.ai/api/v1")
}

pub fn nvidia(cfg: &Config) -> String {
    base_url(cfg, "NVIDIA_BASE_URL", "https://integrate.api.nvidia.com/v1")
}

/// How much is asked of a model beyond the plain question. Which settings a
/// model takes differs, and not all of them are written down anywhere.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Tuned,
    Plain,
}

fn question(b: &Brain, system: &str, text: &str, how: Ask, strict: bool) -> Value {
    let mut body = json!({
        "model": b.at.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": text},
        ],
        "stream": false,
    });
    if b.ai == Ai::OpenRouter {
        // Not a matter of taste, so it stays whatever the model takes.
        let kept = if b.may_be_kept { "allow" } else { "deny" };
        body["provider"] = json!({ "data_collection": kept });
    }
    if how == Ask::Plain {
        return body;
    }
    if strict {
        body["temperature"] = json!(0);
    }
    let long = text.chars().count() * 2 + 1024;
    body["max_tokens"] = json!(TOKENS.max(long));
    // Thinking is most of the waiting time, and none of it is needed here.
    if b.ai == Ai::OpenRouter {
        body["reasoning"] = json!({"effort": "low", "exclude": true});
    } else if b.at.model.starts_with("openai/gpt-oss") {
        body["reasoning_effort"] = json!("low");
    } else {
        body["chat_template_kwargs"] = json!({"enable_thinking": false});
    }
    body
}

fn send(b: &Brain, http: &Http, body: &Value, limit: Duration) -> Result<Reply, String> {
    if !is_name(&b.at.model) {
        return Err(b.at.no_model(&b.at.model));
    }
    let auth = format!("Bearer {}", b.at.key()?);
    let headers = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
    ];
    b.at.post(http, "/chat/completions", &headers, body.to_string().as_bytes(), limit)
}

/// The answer, or the status and body of an error. OpenRouter reports what goes
/// wrong at the provider behind it inside a reply that says 200.
fn read(reply: &Reply) -> Result<Value, (u16, Value)> {
    let body = parse(reply);
    if reply.status != 200 {
        return Err((reply.status, body));
    }
    let inner = [&body["error"], &body["choices"][0]["error"]].into_iter().find(|e| e.is_object());
    if let Some(e) = inner {
        let code = e["code"].as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(500);
        return Err((code, body));
    }
    Ok(body)
}

fn refused(r: &Result<Value, (u16, Value)>) -> bool {
    matches!(r, Err((400 | 422, _)))
}

pub(super) fn write(
    b: &Brain,
    http: &Http,
    system: &str,
    text: &str,
    strict: bool,
    limit: Duration,
) -> Result<Answer, String> {
    let ask = |how| -> Result<_, String> {
        Ok(read(&send(b, http, &question(b, system, text, how, strict), limit)?))
    };
    let mut answer = ask(Ask::Tuned)?;
    if refused(&answer) {
        answer = ask(Ask::Plain)?;
    }
    let v = answer.map_err(|(status, body)| b.at.error(status, &body))?;
    let (text, cut) = content(&v);
    if text.is_empty() && v["choices"][0]["finish_reason"] == "content_filter" {
        return Err(b.at.say("err_blocked", &[]));
    }
    Ok(Answer { text, cut, note: None })
}

pub(super) fn act(
    b: &Brain,
    http: &Http,
    system: &str,
    text: &str,
    tools: Vec<Value>,
) -> Result<Choice, String> {
    let tools: Vec<Value> = tools.into_iter().map(one_at_a_time).collect();
    let ask = |how, choice: &str| -> Result<_, String> {
        let mut body = question(b, system, text, how, false);
        body["tools"] = json!(tools);
        body["tool_choice"] = json!(choice);
        Ok(read(&send(b, http, &body, Duration::from_secs(60))?))
    };
    let no_tools = || b.at.say("err_no_tools", &[("model", &b.at.model)]);
    let mut answer = ask(Ask::Tuned, "required")?;
    if refused(&answer) {
        // Some take tools but not the demand to use one.
        answer = ask(Ask::Plain, "auto")?;
    }
    let v = answer.map_err(|(status, body)| {
        let why = detail(&body).to_lowercase();
        let about_tools = why.contains("tool") || why.contains("function call");
        if about_tools && matches!(status, 400 | 404 | 422 | 500 | 501) {
            no_tools()
        } else {
            b.at.error(status, &body)
        }
    })?;
    let mut out = Choice::default();
    let calls = v["choices"][0]["message"]["tool_calls"].as_array();
    for call in calls.into_iter().flatten().map(|c| &c["function"]) {
        let Some(name) = call["name"].as_str() else { continue };
        // A text with JSON in it, but some servers hand over the object itself.
        let args = match &call["arguments"] {
            Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
            other => other.clone(),
        };
        let rest = args[REST].as_str().map(str::trim).filter(|r| !r.is_empty());
        out.rest = rest.map(str::to_string);
        out.calls.push((name.to_string(), args));
    }
    if out.calls.len() > 1 {
        // Whoever chooses several has not left anything for later.
        out.rest = None;
    }
    if out.calls.is_empty() {
        let said = content(&v).0;
        // A model without real tools describes the call in its answer.
        if said.contains("<tool_call") || (said.starts_with('{') && said.contains("\"name\"")) {
            return Err(no_tools());
        }
        if !said.is_empty() {
            out.calls.push(("answer".to_string(), json!({ "text": said })));
        }
    }
    Ok(out)
}

const REST: &str = "still_to_do";

/// Many of these models choose a single tool per answer. So each tool also asks
/// for what is left, which then becomes a request of its own. Those are the
/// user's words, never something a tool found.
fn one_at_a_time(mut tool: Value) -> Value {
    tool["parameters"]["properties"][REST] = json!({
        "type": "string",
        "description": "Only if the user asked for several different things: the parts this call does not cover, in the user's words",
    });
    json!({ "type": "function", "function": tool })
}

/// What the language model wrote, and whether it had to stop early.
fn content(v: &Value) -> (String, bool) {
    let choice = &v["choices"][0];
    let mut cut = choice["finish_reason"] == "length";
    let text = match &choice["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
        _ => String::new(),
    };
    // Some models put their thoughts in front of the answer. They must never
    // end up in the user's text.
    let text = match text.rsplit_once("</think>") {
        Some((_, answer)) => answer,
        None if text.trim_start().starts_with("<think>") => {
            cut = true;
            ""
        }
        None => &text,
    };
    (text.trim().to_string(), cut)
}
