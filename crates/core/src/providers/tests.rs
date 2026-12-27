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
        // A redirect's text is the place it leads to.
        let place = if status == 302 { format!("Location: {text}\r\n") } else { String::new() };
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\n{place}Content-Length: {}\r\n\r\n{text}",
            text.len()
        );
    }
}

/// A setup with keys for everybody, all of them at the test server.
fn config(name: &str, speech: &str, polish: &str, server: &str) -> Config {
    let mut c = Config::load(Paths::in_dir(&temp_dir(name)));
    for (k, v) in [
        ("GEMINI_API_KEY", "g-secret"),
        ("GROQ_API_KEY", "q-secret"),
        ("OPENROUTER_API_KEY", "o-secret"),
        ("NVIDIA_API_KEY", "n-secret"),
        ("GOOGLE_GEMINI_BASE_URL", server),
        ("GROQ_BASE_URL", &format!("{server}/")),
        ("OPENROUTER_BASE_URL", &format!("{server}/api/v1")),
        ("NVIDIA_BASE_URL", &format!("{server}/v1")),
    ] {
        c.set_env(k, v).unwrap();
    }
    c.update(json!({"speech": {"provider": speech}, "polish": {"provider": polish}})).unwrap();
    c
}

fn new(c: &Config) -> Job {
    Job::new(c, prompts_for(c, None), PathBuf::from("/nonexistent"))
}

fn job(name: &str, polish: &str, server: &str) -> Job {
    new(&config(name, "groq", polish, server))
}

fn run(j: &Job) -> Result<Transcript, String> {
    j.run(&Http::new(), &[100; 16_000], None)
}

fn heard(text: &str) -> (u16, String) {
    (200, text.to_string())
}

fn gemini_ok(text: &str) -> (u16, String) {
    let parts = json!([{"text": "thinking...", "thought": true}, {"text": text}]);
    (
        200,
        json!({"candidates": [{"content": {"parts": parts}, "finishReason": "STOP"}]}).to_string(),
    )
}

fn chat_ok(text: &str) -> (u16, String) {
    let c = json!({"message": {"role": "assistant", "content": text}, "finish_reason": "stop"});
    (200, json!({ "choices": [c] }).to_string())
}

fn fails(status: u16, message: &str) -> (u16, String) {
    (status, json!({"error": {"code": status, "message": message}}).to_string())
}

/// What the text ended up as, and the note that came with it.
fn polished(name: &str, polish: &str, replies: Vec<(u16, String)>) -> (String, String, Server) {
    let mut all = vec![heard("えーっとパイソン\n")];
    all.extend(replies);
    let s = Server::new(all);
    let t = run(&job(name, polish, &s.base)).unwrap();
    (t.text, t.note.unwrap_or_default(), s)
}

const RAW: &str = "えーっとパイソン";

// ---- Speech ---------------------------------------------------------------

#[test]
fn groq_recognizes_and_nobody_else_hears_it() {
    let (text, note, s) = polished("s1", "off", vec![]);
    assert_eq!((text.as_str(), note.as_str()), (RAW, ""));
    let seen = s.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].line, "POST /openai/v1/audio/transcriptions HTTP/1.1");
    assert!(seen[0].head.contains("Bearer q-secret"));
    let form = String::from_utf8_lossy(&seen[0].body);
    for (k, v) in [("model", "whisper-large-v3"), ("language", "ja"), ("response_format", "text")] {
        assert!(form.contains(&format!("name=\"{k}\"\r\n\r\n{v}\r\n")), "{k}");
    }
    assert!(form.contains("filename=\"audio.wav\"") && form.contains("RIFF"));
}

#[test]
fn groq_takes_the_chosen_model_or_its_successor() {
    let mut c = config("s2", "groq", "off", "http://localhost");
    c.update(json!({"groq": {"whisper_model": "whisper-old"}})).unwrap();
    let gone = fails(400, "The model `whisper-old` has been decommissioned");
    let s = Server::new(vec![gone, heard("やあ")]);
    c.set_env("GROQ_BASE_URL", &s.base).unwrap();
    let t = run(&new(&c)).unwrap();
    assert_eq!(t.text, "やあ");
    assert!(t.note.unwrap().contains("whisper-old"));
    assert!(String::from_utf8_lossy(&s.seen()[0].body).contains("whisper-old"));
    assert!(String::from_utf8_lossy(&s.seen()[1].body).contains("whisper-large-v3"));
}

#[test]
fn groq_listens_again_without_an_echoed_hint() {
    let hint = json!({"prompts": {"groq_whisper_prompt": "音声入力の文字起こしです。"}});
    let s = Server::new(vec![heard("文字起こしです。"), heard("やあ"), chat_ok("やあ。")]);
    let mut c = config("s3", "groq", "nvidia", &s.base);
    c.update(hint).unwrap();
    assert_eq!(run(&new(&c)).unwrap().text, "やあ。");
    assert_eq!(s.seen().len(), 3);

    let s = Server::new(vec![heard("音声入力の文字起こしです。"), heard("")]);
    c.set_env("GROQ_BASE_URL", &s.base).unwrap();
    assert_eq!(run(&new(&c)).unwrap(), Transcript::default());
    assert_eq!(s.seen().len(), 2, "nothing to polish");
}

#[test]
fn errors_say_what_to_do_and_never_show_the_key() {
    let e = |status: u16, m: &str| vec![fails(status, m); 3];
    for (replies, expect) in [
        (e(400, "Invalid API Key"), "正しくありません"),
        (e(401, "x"), "正しくありません"),
        (e(403, "denied"), "正しくありません"),
        (e(402, "x"), "残高"),
        (e(404, "no such model"), "whisper-large-v3"),
        (e(429, "quota"), "利用上限"),
        (e(503, "x"), "混み合って"),
        (e(500, "boom\u{7} q-secret"), "HTTP 500 boom ***"),
        (vec![(0, String::new()); 3], "接続できません"),
    ] {
        let s = Server::new(replies);
        let err = run(&job("e", "off", &s.base)).unwrap_err();
        assert!(err.contains(expect) && !err.contains("secret"), "{err}");
    }
    let c = Config::load(Paths::in_dir(&temp_dir("nokey")));
    assert!(run(&new(&c)).unwrap_err().contains("APIキーがありません"));
    // A key must never travel in the clear, nor to another place.
    let mut c = config("clear", "groq", "off", "http://groq.example");
    assert!(run(&new(&c)).unwrap_err().contains("https ではない"));
    let elsewhere = Server::new(vec![heard("got it")]);
    let s = Server::new(vec![(302, format!("{}/x", elsewhere.base)); 3]);
    c.set_env("GROQ_BASE_URL", &s.base).unwrap();
    assert!(run(&new(&c)).is_err());
    assert!(elsewhere.seen().is_empty());
}

#[test]
fn a_busy_server_is_asked_again() {
    let s = Server::new(vec![(503, String::new()), (0, String::new()), heard("ok")]);
    assert_eq!(run(&job("busy", "off", &s.base)).unwrap().text, "ok");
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
    // More messages than a pipe holds, before it reads anything.
    let chatty = script(
        "chatty",
        "head -c 300000 /dev/zero | tr '\\0' 'x' >&2; echo >&2; wc -c | tr -d ' '",
    );
    let mut c = Config::load(Paths::in_dir(&d));
    c.update(json!({"speech": {"provider": "local"}, "polish": {"provider": "off"}})).unwrap();
    let new = |c: &Config, helper: &PathBuf| Job::new(c, prompts_for(c, None), helper.clone());

    let j = new(&c, &good);
    assert!(run(&j).unwrap_err().contains("モデルがまだありません"));
    std::fs::create_dir_all(c.paths.models_dir()).unwrap();
    std::fs::write(c.local_model_file(), "").unwrap();
    assert_eq!(run(&j).unwrap().text, "transcribe 1 32000");
    let http = Arc::new(Http::new());
    let prepared = j.prepare(&http);
    assert!(prepared.is_some());
    assert_eq!(j.run(&http, &[0; 10], prepared).unwrap().text, "transcribe 1 20");
    assert!(run(&new(&c, &bad)).unwrap_err().contains("no memory"));
    let long = new(&c, &chatty).run(&http, &[1; 200_000], None).unwrap();
    assert_eq!(long.text, "400000");
    assert!(run(&new(&c, &d.join("none"))).unwrap_err().contains("voice-in-whisper"));

    // Dropping a prepared run (a silent recording) ends the helper at once.
    let slow = new(&c, &script("slow", "exec sleep 60"));
    let started = std::time::Instant::now();
    drop(slow.prepare(&http).unwrap());
    assert!(started.elapsed().as_secs() < 5);

    // Local speech can go with an AI for the rest.
    let s = Server::new(vec![chat_ok("整えた文")]);
    c.update(json!({"polish": {"provider": "nvidia"}})).unwrap();
    c.set_env("NVIDIA_BASE_URL", &s.base).unwrap();
    c.set_env("NVIDIA_API_KEY", "n").unwrap();
    assert_eq!(run(&new(&c, &good)).unwrap().text, "整えた文");
    assert_eq!(s.seen()[0].json()["messages"][1]["content"], "transcribe 1 32000");
}

// ---- Polishing ------------------------------------------------------------

#[test]
fn both_connections_are_opened_while_the_user_talks() {
    let s = Server::new(vec![heard(RAW), gemini_ok(" Pythonです。\n")]);
    let j = job("p1", "gemini", &s.base);
    let http = Arc::new(Http::new());
    assert!(j.prepare(&http).is_none());
    for _ in 0..100 {
        if s.seen().len() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(s.seen().iter().all(|r| r.line.starts_with("GET ") && !r.head.contains("secret")));
    std::thread::sleep(Duration::from_millis(50));
    let before = *s.connections.lock().unwrap();
    assert_eq!(j.run(&http, &[100; 16_000], None).unwrap().text, "Pythonです。");
    assert_eq!(*s.connections.lock().unwrap(), before, "the warm connections are used");
    assert_eq!(j.who(), "groq + gemini");
}

#[test]
fn gemini_polishes_text_and_hears_nothing() {
    let (text, note, s) = polished("p2", "gemini", vec![gemini_ok(" Pythonです。\n")]);
    assert_eq!((text.as_str(), note.as_str()), ("Pythonです。", ""));
    let r = &s.seen()[1];
    assert_eq!(r.line, "POST /v1beta/models/gemini-3.6-flash:generateContent HTTP/1.1");
    assert!(r.head.to_lowercase().contains("x-goog-api-key: g-secret"));
    let b = r.json();
    assert_eq!(b["contents"], json!([{"role": "user", "parts": [{"text": RAW}]}]));
    let system = b["system_instruction"]["parts"][0]["text"].as_str().unwrap();
    assert!(system.contains("テクニカルライター") && system.ends_with(POLISH));
    assert_eq!(b["generationConfig"], json!({"thinkingConfig": {"thinkingLevel": "minimal"}}));
}

#[test]
fn gemini_falls_back_when_the_model_is_gone_or_dislikes_a_setting() {
    let s = Server::new(vec![heard(RAW), fails(404, "no longer available"), gemini_ok("ok")]);
    let mut c = config("p3", "groq", "gemini", &s.base);
    c.set_ai(Ai::Gemini, "g", "gemini-2.0-flash").unwrap();
    let t = run(&new(&c)).unwrap();
    assert_eq!(t.text, "ok");
    assert!(t.note.unwrap().contains("gemini-2.0-flash"));

    let no = fails(400, "Thinking level is not supported");
    let s = Server::new(vec![heard(RAW), no, gemini_ok("ok")]);
    c.set_ai(Ai::Gemini, "g", "gemini-2.5-flash").unwrap();
    c.set_env("GROQ_BASE_URL", &s.base).unwrap();
    c.set_env("GOOGLE_GEMINI_BASE_URL", &s.base).unwrap();
    assert_eq!(run(&new(&c)).unwrap().text, "ok");
    assert_eq!(s.seen()[1].json()["generationConfig"]["thinkingConfig"]["thinkingBudget"], 0);
    assert!(s.seen()[2].json()["generationConfig"].is_null());
}

#[test]
fn openrouter_polishes_and_only_with_those_who_keep_nothing() {
    let (text, note, s) = polished("p4", "openrouter", vec![chat_ok("Python")]);
    assert_eq!((text.as_str(), note.as_str()), ("Python", ""));
    let r = &s.seen()[1];
    assert_eq!(r.line, "POST /api/v1/chat/completions HTTP/1.1");
    assert!(r.head.contains("Bearer o-secret"));
    let b = r.json();
    assert_eq!(b["model"], "google/gemini-3.6-flash");
    assert_eq!(b["provider"], json!({"data_collection": "deny"}));
    assert_eq!(b["reasoning"], json!({"effort": "low", "exclude": true}));
    assert_eq!(b["messages"][1], json!({"role": "user", "content": RAW}));
    assert!(b["max_tokens"].as_u64().unwrap() >= 4096);

    let refused = fails(400, "temperature is not supported");
    let s = Server::new(vec![heard(RAW), refused, chat_ok("ok")]);
    let mut c = config("p5", "groq", "openrouter", &s.base);
    assert_eq!(run(&new(&c)).unwrap().text, "ok");
    let plain = s.seen()[2].json();
    assert!(plain["temperature"].is_null() && plain["max_tokens"].is_null());
    assert_eq!(plain["provider"]["data_collection"], "deny", "this one is not negotiable");
    c.update(json!({"polish": {"allow_data_collection": true}})).unwrap();
    let s = Server::new(vec![heard(RAW), chat_ok("ok")]);
    c.set_env("GROQ_BASE_URL", &s.base).unwrap();
    c.set_env("OPENROUTER_BASE_URL", &s.base).unwrap();
    run(&new(&c)).unwrap();
    assert_eq!(s.seen()[1].json()["provider"]["data_collection"], "allow");
}

#[test]
fn nvidia_polishes_with_the_model_the_user_typed() {
    let s = Server::new(vec![heard(RAW), chat_ok("Python"), heard(RAW), chat_ok("Python")]);
    let mut c = config("p6", "groq", "nvidia", &s.base);
    assert_eq!(run(&new(&c)).unwrap().text, "Python");
    c.set_ai(Ai::Nvidia, "n-secret", "openai/gpt-oss-20b").unwrap();
    assert_eq!(run(&new(&c)).unwrap().text, "Python");
    let (a, b) = (s.seen()[1].clone(), s.seen()[3].json());
    assert_eq!(a.line, "POST /v1/chat/completions HTTP/1.1");
    assert!(a.head.contains("Bearer n-secret"));
    let a = a.json();
    assert_eq!(a["model"], "nvidia/nemotron-3.5-lightning-30b-a3b");
    assert_eq!(a["chat_template_kwargs"], json!({"enable_thinking": false}));
    assert!(a["provider"].is_null());
    assert_eq!(
        (&b["model"], &b["reasoning_effort"]),
        (&json!("openai/gpt-oss-20b"), &json!("low"))
    );
}

#[test]
fn the_words_are_never_lost_over_the_polishing() {
    let choice = |c: Value| (200, json!({ "choices": [c] }).to_string());
    type Case<'a> = (&'a str, Vec<(u16, String)>, &'a str);
    let cases: Vec<Case> = vec![
        ("nvidia", vec![fails(401, "x")], "正しくありません"),
        ("nvidia", vec![fails(404, "x")], "nemotron"),
        ("nvidia", vec![(410, json!({"detail": "gone"}).to_string())], "nemotron"),
        ("nvidia", vec![(202, String::new())], "混み合って"),
        ("nvidia", vec![(422, json!({"detail": "bad"}).to_string()); 2], "HTTP 422 bad"),
        ("nvidia", vec![(200, "<html>".into())], "空"),
        ("openrouter", vec![fails(402, "x")], "残高"),
        ("openrouter", vec![fails(403, "flagged")], "HTTP 403 flagged"),
        ("openrouter", vec![fails(404, "No endpoints found matching your data policy")], "許可"),
        (
            "openrouter",
            vec![(200, json!({"error": {"code": 502, "message": "down"}}).to_string())],
            "HTTP 502 down",
        ),
        (
            "openrouter",
            vec![choice(json!({"message": {"content": "半"}, "error": {"code": 502, "message": "x"}}))],
            "HTTP 502",
        ),
        (
            "openrouter",
            vec![choice(json!({"message": {"content": "途中"}, "finish_reason": "length"}))],
            "途中で切れた",
        ),
        ("openrouter", vec![chat_ok("<think>hmm, this never ends")], "途中で切れた"),
        ("openrouter", vec![chat_ok(" ")], "空"),
        ("gemini", vec![fails(500, "boom"); 3], "HTTP 500 boom"),
        (
            "gemini",
            vec![(200, json!({"promptFeedback": {"blockReason": "SAFETY"}}).to_string())],
            "内容を理由に",
        ),
        (
            "gemini",
            vec![(200, json!({"candidates": [{"content": {"parts": [{"text": "途中"}]}, "finishReason": "MAX_TOKENS"}]}).to_string())],
            "途中で切れた",
        ),
    ];
    for (i, (who, replies, why)) in cases.into_iter().enumerate() {
        let (text, note, _s) = polished(&format!("lost{i}"), who, replies);
        assert_eq!(text, RAW, "{who} {why}");
        assert!(note.contains("認識したまま") && note.contains(why), "{why}: {note}");
        assert!(!note.contains("secret"));
    }
    // Without a key, or with a name that is none.
    let s = Server::new(vec![heard(RAW), heard(RAW)]);
    let mut c = config("lost-key", "groq", "nvidia", &s.base);
    c.set_ai(Ai::Nvidia, "", "").unwrap();
    assert!(run(&new(&c)).unwrap().note.unwrap().contains("NVIDIA の APIキー"));
    c.set_ai(Ai::Nvidia, "n", "no such name").unwrap();
    assert!(run(&new(&c)).unwrap().note.unwrap().contains("no such name"));
    assert_eq!(s.seen().len(), 2);
}

#[test]
fn thoughts_never_reach_the_text() {
    let (text, note, _s) =
        polished("think", "nvidia", vec![chat_ok("<think>えーっとを消す</think>\n\nPython")]);
    assert_eq!((text.as_str(), note.as_str()), ("Python", ""));
    let (text, _, _s) = polished("think2", "nvidia", vec![chat_ok("消す</think>Python")]);
    assert_eq!(text, "Python");
}

#[test]
fn the_settings_can_be_tried_out() {
    let call = json!({"id": "1", "function": {"name": "answer", "arguments": "{\"text\":\"2\"}"}});
    let calls = json!({"choices": [{"message": {"tool_calls": [call]}}]}).to_string();
    let s = Server::new(vec![heard(""), chat_ok("これはPythonのテストです"), (200, calls)]);
    let j = job("try1", "nvidia", &s.base);
    let (fine, lines) = j.check(&Http::new(), true);
    assert!(fine && lines.len() == 3, "{lines:?}");
    assert!(lines[1].contains("これはPythonのテストです"));
    let s =
        Server::new(vec![fails(401, "x"), chat_ok("ok"), fails(404, "no support for tool use")]);
    let (fine, lines) = job("try2", "openrouter", &s.base).check(&Http::new(), true);
    assert!(!fine && lines[0].starts_with('❌') && lines[1].starts_with('✅'), "{lines:?}");
    assert!(lines[2].contains("ツールコール"));
    let (fine, lines) = job("try3", "off", "http://127.0.0.1:1").check(&Http::new(), true);
    assert!(!fine && lines.len() == 1);
}

// ---- Assist mode ----------------------------------------------------------

use crate::assist::write;
use crate::session::Use;
use crate::tools::{check, declarations, instructions, Call};

fn request(name: &str, polish: &str, server: &str) -> Job {
    Job::listen(&config(name, "groq", polish, server), PathBuf::from("/nonexistent"))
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

fn chat_calls(calls: &[(&str, &str)]) -> (u16, String) {
    let call = |c: &(&str, &str)| json!({"id": "1", "type": "function", "function": {"name": c.0, "arguments": c.1}});
    let m = json!({"tool_calls": calls.iter().map(call).collect::<Vec<_>>()});
    (200, json!({"choices": [{"message": m, "finish_reason": "tool_calls"}]}).to_string())
}

#[test]
fn requests_are_heard_as_spoken() {
    let s = Server::new(vec![heard("日報を実行して。")]);
    let j = request("as1", "gemini", &s.base);
    assert_eq!(run(&j).unwrap().text, "日報を実行して。");
    let seen = s.seen();
    assert_eq!(seen.len(), 1, "no polishing after listening");
    // Hints make engines invent what they were told.
    assert!(String::from_utf8_lossy(&seen[0].body).contains("name=\"prompt\"\r\n\r\n\r\n"));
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
        fails(400, "Function calling is not enabled for this model"),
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
    assert!(choose(&j, "x").unwrap_err().contains("ツールコール"));
}

#[test]
fn openrouter_and_nvidia_choose_tools() {
    for who in ["openrouter", "nvidia"] {
        let s = Server::new(vec![
            chat_calls(&[(
                "open_apps",
                r#"{"names": ["Slack"], "still_to_do": "東京の天気を調べる"}"#,
            )]),
            fails(400, "tool_choice required is not supported"),
            chat_calls(&[
                ("open_apps", r#"{"names": ["A"], "still_to_do": "x"}"#),
                ("answer", r#"{"text": "b"}"#),
            ]),
            chat_calls(&[("open_apps", "{broken")]),
            chat_ok("四十二です"),
        ]);
        let j = request(&format!("as4{who}"), who, &s.base);
        let c = choose(&j, "Slackを開いて東京の天気を調べて").unwrap();
        assert_eq!(c.rest.as_deref(), Some("東京の天気を調べる"));
        assert_eq!(check(&c.calls[0].0, &c.calls[0].1), Some(Call::OpenApps(vec!["Slack".into()])));
        let b = s.seen()[0].json();
        assert_eq!(b["tool_choice"], "required");
        let f = &b["tools"][0]["function"];
        assert_eq!(f["name"], "open_apps");
        assert!(f["parameters"]["properties"]["still_to_do"].is_object());
        // Several at once: whoever can do that leaves nothing over.
        let c = choose(&j, "x").unwrap();
        assert_eq!((c.calls.len(), c.rest), (2, None));
        assert_eq!(s.seen()[2].json()["tool_choice"], "auto");
        let c = choose(&j, "x").unwrap();
        assert_eq!(check(&c.calls[0].0, &c.calls[0].1), None);
        assert_eq!(choose(&j, "x").unwrap().calls[0].0, "answer");
    }
}

#[test]
fn a_model_without_tools_is_told_apart() {
    let replies = [
        vec![fails(404, "No endpoints found that support tool use")],
        vec![fails(400, "\"auto\" tool choice requires --enable-auto-tool-choice"); 2],
        vec![chat_ok("<tool_call>{\"name\": \"open_apps\"}</tool_call>")],
        vec![chat_ok("{\"name\": \"open_apps\", \"parameters\": {}}")],
    ];
    for (i, r) in replies.into_iter().enumerate() {
        let s = Server::new(r);
        let e = choose(&request(&format!("no{i}"), "nvidia", &s.base), "x").unwrap_err();
        assert!(e.contains("ツールコール") && e.contains("nemotron"), "{i}: {e}");
    }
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
    let j = request("as6", "nvidia", &s.base);
    let t = write(&j, &http, "a", "b").unwrap();
    assert_eq!((t.text.as_str(), t.note.is_some()), ("長い", true));
}

#[test]
fn with_polishing_off_no_text_leaves_this_mac() {
    let s = Server::new(vec![]);
    let j = request("as7", "off", &s.base);
    assert!(choose(&j, "お礼を書いて").unwrap_err().contains("しない"));
    assert!(write(&j, &Http::new(), "a", "b").unwrap_err().contains("しない"));
    assert!(s.seen().is_empty());
}
