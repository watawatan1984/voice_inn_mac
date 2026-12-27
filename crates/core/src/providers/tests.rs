//! Runs the engines against a local server that answers like the real ones.

use super::*;
use crate::context::prompts_for;
use crate::paths::{temp_dir, Paths};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
struct Request {
    line: String,
    head: String,
    body: Vec<u8>,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Request>>>,
    connections: Arc<Mutex<usize>>,
}

impl Server {
    /// Answers requests in turn; `(0, _)` hangs up instead.
    fn new(replies: Vec<(u16, String)>) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(Mutex::new(0));
        let replies = Arc::new(Mutex::new(replies.into_iter()));
        let (s, c) = (seen.clone(), connections.clone());
        std::thread::spawn(move || {
            for stream in l.incoming().flatten() {
                *c.lock().unwrap() += 1;
                let (s, r) = (s.clone(), replies.clone());
                std::thread::spawn(move || serve(stream, &s, &r));
            }
        });
        Self { base, seen, connections }
    }

    fn seen(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }
}

fn serve(
    mut stream: TcpStream,
    seen: &Mutex<Vec<Request>>,
    replies: &Mutex<std::vec::IntoIter<(u16, String)>>,
) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    loop {
        let head_end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            match stream.read(&mut chunk) {
                Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                _ => return,
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let len = head
            .lines()
            .find_map(|l| l.to_lowercase().strip_prefix("content-length:")?.trim().parse().ok())
            .unwrap_or(0usize);
        while buf.len() < head_end + len {
            match stream.read(&mut chunk) {
                Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                _ => return,
            }
        }
        let body = buf[head_end..head_end + len].to_vec();
        buf.drain(..head_end + len);
        let line = head.lines().next().unwrap_or("").to_string();
        let warm = line.starts_with("GET ");
        seen.lock().unwrap().push(Request { line, head, body });
        let (status, text) = if warm {
            (404, "nothing here".to_string())
        } else {
            replies.lock().unwrap().next().unwrap_or((500, String::new()))
        };
        if status == 0 {
            return;
        }
        let _ =
            write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{text}", text.len());
    }
}

fn job(name: &str, provider: &str, server: &str, settings: Value) -> Job {
    let mut c = Config::load(Paths::in_dir(&temp_dir(name)));
    c.set_env("AI_PROVIDER", provider).unwrap();
    c.set_env("GEMINI_API_KEY", "g-secret").unwrap();
    c.set_env("GROQ_API_KEY", "q-secret").unwrap();
    c.set_env("GOOGLE_GEMINI_BASE_URL", server).unwrap();
    c.set_env("GROQ_BASE_URL", &format!("{server}/")).unwrap();
    c.update(settings).unwrap();
    Job::new(&c, prompts_for(&c, None), PathBuf::from("/nonexistent"))
}

fn gemini_ok(text: &str) -> (u16, String) {
    let parts = json!([{"text": "thinking...", "thought": true}, {"text": text}]);
    (
        200,
        json!({"candidates": [{"content": {"parts": parts}, "finishReason": "STOP"}]}).to_string(),
    )
}

fn groq_ok(text: &str) -> (u16, String) {
    (200, json!({"choices": [{"message": {"content": text}}]}).to_string())
}

fn run(j: &Job) -> Result<Transcript, String> {
    j.run(&Http::new(), &[100; 16_000], None)
}

#[test]
fn gemini_sends_audio_then_prompt_and_reuses_the_warm_connection() {
    let s = Server::new(vec![gemini_ok(" Pythonです。\n")]);
    let j = job("g1", "gemini", &s.base, json!({}));
    let http = Http::new();
    assert!(j.prepare(&http).is_none());
    assert_eq!(j.run(&http, &[100; 16_000], None).unwrap().text, "Pythonです。");
    let seen = s.seen();
    assert_eq!(*s.connections.lock().unwrap(), 1, "the warm connection is reused");
    assert!(!seen[0].head.contains("secret"), "warming up sends no key");
    assert_eq!(seen[1].line, "POST /v1beta/models/gemini-3.6-flash:generateContent HTTP/1.1");
    assert!(seen[1].head.to_lowercase().contains("x-goog-api-key: g-secret"));
    let b = seen[1].json();
    let parts = &b["contents"][0]["parts"];
    let data = parts[0]["inline_data"]["data"].as_str().unwrap();
    let wav = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data).unwrap();
    assert_eq!((&wav[..4], wav.len()), (&b"RIFF"[..], 44 + 32_000));
    assert_eq!(parts[1]["text"], j.prompts.gemini);
    assert_eq!(b["generationConfig"]["temperature"], 0.0);
    assert_eq!(b["generationConfig"]["thinkingConfig"]["thinkingLevel"], "minimal");
}

#[test]
fn gemini_falls_back_when_the_model_is_gone() {
    let gone = (404, json!({"error": {"message": "no longer available"}}).to_string());
    let s = Server::new(vec![gone, gemini_ok("ok")]);
    let j = job("g2", "gemini", &s.base, json!({"gemini_model": "gemini-2.0-flash"}));
    let t = run(&j).unwrap();
    assert_eq!(t.text, "ok");
    assert!(t.note.unwrap().contains("gemini-2.0-flash"));
    assert!(s.seen()[0].json()["generationConfig"]["thinkingConfig"].is_null());
}

#[test]
fn gemini_retries_without_a_rejected_thinking_setting() {
    let no = (400, json!({"error": {"message": "Thinking level is not supported"}}).to_string());
    let s = Server::new(vec![no, gemini_ok("ok")]);
    let j = job("g3", "gemini", &s.base, json!({"gemini_model": "gemini-2.5-flash"}));
    assert_eq!(run(&j).unwrap().text, "ok");
    let seen = s.seen();
    assert_eq!(seen[0].json()["generationConfig"]["thinkingConfig"]["thinkingBudget"], 0);
    assert!(seen[1].json()["generationConfig"]["thinkingConfig"].is_null());
}

#[test]
fn errors_say_what_to_do_and_never_show_the_key() {
    let e = |status: u16, m: &str| vec![(status, json!({"error": {"message": m}}).to_string()); 3];
    for (replies, expect) in [
        (e(400, "API key not valid. Please pass a valid API key."), "正しくありません"),
        (e(403, "denied"), "正しくありません"),
        (e(429, "quota"), "利用上限"),
        (e(500, "boom g-secret"), "HTTP 500 boom ***"),
        (vec![(0, String::new()); 3], "接続できません"),
        (
            vec![(200, json!({"promptFeedback": {"blockReason": "SAFETY"}}).to_string())],
            "内容を理由に",
        ),
    ] {
        let s = Server::new(replies);
        let err = run(&job("e", "gemini", &s.base, json!({}))).unwrap_err();
        assert!(err.contains(expect) && !err.contains("secret"), "{err}");
    }
    let c = Config::load(Paths::in_dir(&temp_dir("nokey")));
    let j = Job::new(&c, prompts_for(&c, None), PathBuf::new());
    assert!(run(&j).unwrap_err().contains("API キーが未設定"));
}

#[test]
fn a_busy_server_is_asked_again() {
    let s = Server::new(vec![(503, String::new()), (0, String::new()), gemini_ok("ok")]);
    assert_eq!(run(&job("g4", "gemini", &s.base, json!({}))).unwrap().text, "ok");
}

#[test]
fn long_audio_goes_to_gemini_in_parts_under_the_limit() {
    let s = Server::new(vec![gemini_ok("前半"), gemini_ok("後半")]);
    let j = job("g5", "gemini", &s.base, json!({}));
    let pcm = vec![1i16; 16_000 * 600];
    assert_eq!(j.run(&Http::new(), &pcm, None).unwrap().text, "前半後半");
    assert!(s.seen().iter().all(|r| r.body.len() < 20_000_000));
}

#[test]
fn groq_recognizes_then_refines() {
    let s = Server::new(vec![(200, "えーっとパイソン\n".into()), groq_ok("Python")]);
    let j = job("q1", "groq", &s.base, json!({}));
    assert_eq!(run(&j).unwrap(), Transcript { text: "Python".into(), ..Default::default() });
    let seen = s.seen();
    assert_eq!(seen[0].line, "POST /openai/v1/audio/transcriptions HTTP/1.1");
    let form = String::from_utf8_lossy(&seen[0].body);
    for (k, v) in [("model", "whisper-large-v3"), ("language", "ja"), ("response_format", "text")] {
        assert!(form.contains(&format!("name=\"{k}\"\r\n\r\n{v}\r\n")), "{k}");
    }
    assert!(form.contains("filename=\"audio.wav\"") && form.contains("RIFF"));
    let b = seen[1].json();
    assert_eq!(b["model"], "openai/gpt-oss-120b");
    assert_eq!((&b["reasoning_effort"], &b["include_reasoning"]), (&json!("low"), &json!(false)));
    assert_eq!(b["messages"][0]["content"], j.prompts.refine);
    assert_eq!(b["messages"][1]["content"], "えーっとパイソン");
}

#[test]
fn groq_keeps_the_words_when_refining_fails() {
    let mut r = vec![(200, "そのまま".to_string())];
    r.extend(vec![(500, String::new()); 3]);
    let s = Server::new(r);
    let t = run(&job("q2", "groq", &s.base, json!({}))).unwrap();
    assert_eq!(t.text, "そのまま");
    assert!(t.note.is_some());

    let gone = (400, json!({"error": {"code": "model_decommissioned"}}).to_string());
    let s = Server::new(vec![(200, "x".into()), gone, groq_ok("y")]);
    let old = json!({"groq": {"refine_model": "llama-3.3-70b-versatile"}});
    let t = run(&job("q3", "groq", &s.base, old)).unwrap();
    assert_eq!(t.text, "y");
    assert!(t.note.unwrap().contains("llama-3.3-70b-versatile"));
}

#[test]
fn groq_listens_again_without_an_echoed_hint() {
    let hint = json!({"prompts": {"groq_whisper_prompt": "音声入力の文字起こしです。"}});
    let s = Server::new(vec![
        (200, "文字起こしです。".into()),
        (200, "やあ".into()),
        groq_ok("やあ。"),
    ]);
    let j = job("q4", "groq", &s.base, hint.clone());
    assert_eq!(run(&j).unwrap().text, "やあ。");
    assert_eq!(s.seen().len(), 3);

    let s = Server::new(vec![(200, "音声入力の文字起こしです。".into()), (200, String::new())]);
    let j = job("q5", "groq", &s.base, hint);
    assert_eq!(run(&j).unwrap(), Transcript::default());
    assert_eq!(s.seen().len(), 2, "nothing to refine");
}

#[test]
fn local_runs_the_helper() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp_dir("local");
    let script = |name: &str, text: &str| {
        let p = d.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    let good = script("good", "echo \"$1 $5 $(wc -c | tr -d ' ')\"");
    let bad = script("bad", "cat >/dev/null; echo first >&2; echo no memory >&2; exit 3");
    let mut c = Config::load(Paths::in_dir(&d));
    c.set_env("AI_PROVIDER", "local").unwrap();
    let new = |c: &Config, helper: &PathBuf| Job::new(c, prompts_for(c, None), helper.clone());

    let j = new(&c, &good);
    assert!(run(&j).unwrap_err().contains("モデルがまだありません"));
    std::fs::create_dir_all(c.paths.models_dir()).unwrap();
    std::fs::write(c.paths.models_dir().join(c.local_model().file), "").unwrap();
    assert_eq!(run(&j).unwrap().text, "transcribe 1 32000");
    let http = Http::new();
    let prepared = j.prepare(&http);
    assert!(prepared.is_some());
    assert_eq!(j.run(&http, &[0; 10], prepared).unwrap().text, "transcribe 1 20");
    assert!(run(&new(&c, &bad)).unwrap_err().contains("no memory"));
    assert!(run(&new(&c, &d.join("none"))).unwrap_err().contains("voice-in-whisper"));

    // Dropping a prepared run (a silent recording) ends the helper at once.
    let slow = new(&c, &script("slow", "exec sleep 60"));
    let started = std::time::Instant::now();
    drop(slow.prepare(&http).unwrap());
    assert!(started.elapsed().as_secs() < 5);
}

// ---- Assist mode ----------------------------------------------------------

use crate::assist::{write, LISTEN};
use crate::session::Use;
use crate::tools::{check, declarations, instructions, Call};

fn request(name: &str, provider: &str, server: &str) -> Job {
    let mut c = Config::load(Paths::in_dir(&temp_dir(name)));
    c.set_env("AI_PROVIDER", provider).unwrap();
    c.set_env("GEMINI_API_KEY", "g-secret").unwrap();
    c.set_env("GROQ_API_KEY", "q-secret").unwrap();
    c.set_env("GOOGLE_GEMINI_BASE_URL", server).unwrap();
    c.set_env("GROQ_BASE_URL", server).unwrap();
    Job::listen(&c, PathBuf::from("/nonexistent"))
}

fn choose(j: &Job, text: &str) -> Result<Choice, String> {
    j.act(&Http::new(), &instructions(), text, declarations(&["日報"]))
}

fn gemini_calls(calls: Value, reason: &str) -> (u16, String) {
    let part = |c: &Value| json!({"functionCall": c, "thoughtSignature": "x"});
    let parts: Vec<Value> = calls.as_array().unwrap().iter().map(part).collect();
    let c = json!({"content": {"parts": parts}, "finishReason": reason});
    (200, json!({ "candidates": [c] }).to_string())
}

#[test]
fn requests_are_heard_as_spoken() {
    let s = Server::new(vec![gemini_ok("日報を実行して。"), (200, "お礼を書いて\n".into())]);
    let http = Http::new();
    let j = request("as1", "gemini", &s.base);
    assert_eq!(j.run(&http, &[100; 16_000], None).unwrap().text, "日報を実行して。");
    let j = request("as2", "groq", &s.base);
    assert_eq!(j.run(&http, &[100; 16_000], None).unwrap().text, "お礼を書いて");
    let seen = s.seen();
    assert_eq!(seen.len(), 2, "no polishing after listening");
    assert_eq!(seen[0].json()["contents"][0]["parts"][1]["text"], LISTEN);
}

#[test]
fn gemini_chooses_tools() {
    let two = json!([
        {"name": "open_apps", "args": {"names": ["Slack"]}},
        {"name": "search_web", "args": {"query": "東京 天気"}},
    ]);
    let s = Server::new(vec![
        gemini_calls(json!([]), "MALFORMED_FUNCTION_CALL"),
        gemini_calls(two, "STOP"),
        gemini_ok("四十二です"),
        gemini_calls(json!([]), "SAFETY"),
    ]);
    let j = request("as3", "gemini", &s.base);
    let c = choose(&j, "Slackを開いて東京の天気を調べて").unwrap();
    let calls: Vec<Call> = c.calls.iter().filter_map(|(n, a)| check(n, a)).collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], Call::OpenApps(vec!["Slack".into()]));
    let b = s.seen()[1].json();
    assert_eq!(b["toolConfig"]["functionCallingConfig"]["mode"], "ANY");
    assert_eq!(b["tools"][0]["functionDeclarations"].as_array().unwrap().len(), 12);
    // The documentation says this model will reject a temperature.
    assert_eq!(b["generationConfig"], json!({"thinkingConfig": {"thinkingLevel": "low"}}));
    assert_eq!(b["contents"][0]["parts"][0]["text"], "Slackを開いて東京の天気を調べて");
    // Words instead of a tool are shown, never typed.
    let c = choose(&j, "六かける七は").unwrap();
    assert_eq!(c.calls, vec![("answer".to_string(), json!({"text": "四十二です"}))]);
    assert!(choose(&j, "x").unwrap_err().contains("内容を理由に"));
}

#[test]
fn groq_chooses_one_tool_and_says_what_is_left() {
    let call = |args: &str| {
        let f = json!({"name": "open_apps", "arguments": args});
        let m = json!({"tool_calls": [{"id": "1", "type": "function", "function": f}]});
        (200, json!({"choices": [{"message": m, "finish_reason": "tool_calls"}]}).to_string())
    };
    let garbled = json!({"error": {"message": "Failed", "failed_generation": "{"}}).to_string();
    let s = Server::new(vec![
        (400, garbled),
        call(r#"{"names": ["Slack"], "still_to_do": "東京の天気を調べる"}"#),
        call("{broken"),
    ]);
    let j = request("as4", "groq", &s.base);
    let c = choose(&j, "Slackを開いて東京の天気を調べて").unwrap();
    assert_eq!(c.rest.as_deref(), Some("東京の天気を調べる"));
    assert_eq!(check(&c.calls[0].0, &c.calls[0].1), Some(Call::OpenApps(vec!["Slack".into()])));
    let b = s.seen()[1].json();
    assert_eq!(b["tool_choice"], "required");
    assert_eq!(b["model"], "openai/gpt-oss-120b");
    let f = &b["tools"][0]["function"];
    assert_eq!(f["name"], "open_apps");
    assert!(f["parameters"]["properties"]["still_to_do"].is_object());
    let c = choose(&j, "x").unwrap();
    assert_eq!(check(&c.calls[0].0, &c.calls[0].1), None);
}

#[test]
fn text_from_the_ai_is_made_safe_to_type() {
    let cut = json!({"choices": [{"message": {"content": "長い"}, "finish_reason": "length"}]});
    let s = Server::new(vec![
        gemini_ok("I'm off tomorrow.\r\n\u{1b}[31m"),
        gemini_ok(" \n"),
        (401, "{}".into()),
        (200, cut.to_string()),
    ]);
    let (j, http) = (request("as5", "gemini", &s.base), Http::new());
    let t = write(&j, &http, "英語に訳す", "明日は休みです").unwrap();
    assert_eq!((t.text.as_str(), t.used_for), ("I'm off tomorrow.\n[31m", Use::Written));
    let b = s.seen()[0].json();
    let system = b["system_instruction"]["parts"][0]["text"].as_str().unwrap().to_string();
    assert!(system.ends_with("【今回の指示】\n英語に訳す"), "{system}");
    assert_eq!(b["contents"][0]["parts"], json!([{"text": "明日は休みです"}]));
    assert!(write(&j, &http, "a", "b").unwrap_err().contains("返しませんでした"));
    assert!(write(&j, &http, "a", "b").unwrap_err().contains("API キー"));
    let j = request("as6", "groq", &s.base);
    let t = write(&j, &http, "a", "b").unwrap();
    assert_eq!((t.text.as_str(), t.note.is_some()), ("長い", true));
}

#[test]
fn local_words_stay_on_this_mac() {
    let s = Server::new(vec![]);
    let j = request("as7", "local", &s.base);
    assert!(choose(&j, "お礼を書いて").unwrap_err().contains("Local"));
    assert!(write(&j, &Http::new(), "a", "b").unwrap_err().contains("Local"));
    assert!(s.seen().is_empty());
}
