//! The tools the AI can choose from in assist mode.
//!
//! This is the one list of them: what the AI is told, and how its answer is
//! turned into a [`Call`]. The answer is not trusted. Everything in it is
//! checked here, and what does not pass is refused. Carrying a call out is the
//! app's part, so another program could do that instead without a change here.
//!
//! What a tool finds (file names, selected text) is never given back to the AI
//! that chooses tools. Text in a file name can therefore not cause an action.

use crate::assist::{is_near, plain};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const MOST_CALLS: usize = 5;
/// Longest text handed to the AI for rewriting, in characters.
pub const LONGEST_TEXT: usize = 20_000;

const ACT: &str = "あなたは Mac の音声アシスタントです。ユーザーが声で話した依頼の文字起こしを受け取り、道具（ツール）を呼び出して応えます。\n\n【絶対ルール】\n1. 必ず道具を呼び出してください。文章だけで返事をしないでください。\n2. 頼まれたことだけをしてください。頼まれていない操作を足さないでください。\n3. 音声認識の誤字は、文脈から正しい言葉に直して受け取ってください。\n4. 文章を書く、返事を考える、文章に訳すなどの依頼は write_text を使います。選んでいる文章やコピーした文章を直す、訳す、まとめる依頼は use_text を使います。\n5. 質問は、確実に答えられるときだけ answer を使います。天気、ニュース、値段、営業時間など、今の情報が要るものは search_web を使います。\n6. 合う道具がない、依頼の意味が分からない、または削除、送信、購入のように取り消せない操作のときは、ほかの道具で代用せず cannot を使います。\n7. 知らない事実、名前、アドレスを作らないでください。\n8. ユーザーに見せる文章は、話された言語で書いてください。";

pub fn instructions() -> String {
    format!("{ACT}\n\n今の日時: {}", crate::history::now_iso())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Movies,
    Applications,
}

impl Folder {
    const ALL: [(&'static str, Folder); 8] = [
        ("home", Folder::Home),
        ("desktop", Folder::Desktop),
        ("documents", Folder::Documents),
        ("downloads", Folder::Downloads),
        ("pictures", Folder::Pictures),
        ("music", Folder::Music),
        ("movies", Folder::Movies),
        ("applications", Folder::Applications),
    ];

    pub fn path(self, home: &Path) -> PathBuf {
        match self {
            Folder::Home => home.to_path_buf(),
            Folder::Desktop => home.join("Desktop"),
            Folder::Documents => home.join("Documents"),
            Folder::Downloads => home.join("Downloads"),
            Folder::Pictures => home.join("Pictures"),
            Folder::Music => home.join("Music"),
            Folder::Movies => home.join("Movies"),
            Folder::Applications => PathBuf::from("/Applications"),
        }
    }
}

/// What a file search looks for. At least one of the three is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileSearch {
    pub words: Vec<String>,
    kind: Option<&'static str>,
    days: Option<u32>,
    /// Open what was found, rather than show where it is.
    pub open: bool,
}

/// Name, and the condition in Spotlight's query language.
const KINDS: [(&str, &str); 9] = [
    ("folder", "kMDItemContentTypeTree == \"public.folder\""),
    ("pdf", "kMDItemContentTypeTree == \"com.adobe.pdf\""),
    ("image", "kMDItemContentTypeTree == \"public.image\""),
    ("screenshot", "kMDItemIsScreenCapture == 1"),
    ("movie", "kMDItemContentTypeTree == \"public.movie\""),
    ("audio", "kMDItemContentTypeTree == \"public.audio\""),
    ("spreadsheet", "kMDItemContentTypeTree == \"public.spreadsheet\""),
    ("presentation", "kMDItemContentTypeTree == \"public.presentation\""),
    (
        "document",
        "(kMDItemContentTypeTree == \"public.composite-content\" || kMDItemContentTypeTree == \"public.text\")",
    ),
];

impl FileSearch {
    /// The query for names, and one for contents in case no name fits.
    pub fn queries(&self) -> Vec<String> {
        let rest = |mut parts: Vec<String>| {
            parts.extend(self.kind.map(str::to_string));
            parts.extend(
                self.days.map(|d| format!("kMDItemFSContentChangeDate >= $time.today(-{d})")),
            );
            parts.join(" && ")
        };
        let each = |attribute: &str| {
            let one = |w: &String| format!("{attribute} == \"*{}*\"cd", quoted(w));
            rest(self.words.iter().map(one).collect())
        };
        if self.words.is_empty() {
            return vec![rest(Vec::new())];
        }
        vec![each("kMDItemFSName"), each("kMDItemTextContent")]
    }

    /// What to put into Finder's own search field.
    pub fn for_finder(&self) -> String {
        let kind = KINDS.iter().find(|(_, q)| Some(*q) == self.kind).map(|(n, _)| *n);
        if self.words.is_empty() {
            kind.map(|k| format!("kind:{k}")).unwrap_or_default()
        } else {
            self.words.join(" ")
        }
    }
}

/// Makes a word stand for itself inside a quoted Spotlight value.
fn quoted(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\'' | '\\' | '*' | '?') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    To(u8),
    By(i8),
    Muted(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Selection,
    Clipboard,
}

/// One checked thing to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    OpenApps(Vec<String>),
    /// A web address that starts with http:// or https://.
    OpenWebsite {
        url: String,
        host: String,
    },
    SearchWeb {
        url: String,
        query: String,
    },
    FindFiles(FileSearch),
    OpenFolder(Folder),
    WriteText(String),
    UseText {
        source: Source,
        instruction: String,
        /// Show the result instead of typing it.
        show: bool,
    },
    /// A mailto: address, which opens a draft. The user sends it.
    ComposeEmail(String),
    SetVolume(Volume),
    /// The name of a registered script. The user is asked first.
    RunScript(String),
    Answer(String),
    Cannot(String),
}

/// What the AI is told about the tools, as `name`, `description` and
/// `parameters` in the JSON Schema subset both providers take.
pub fn declarations(scripts: &[&str]) -> Vec<Value> {
    let text = |d: &str| json!({"type": "string", "description": d});
    let one_of = |d: &str, v: Vec<&str>| json!({"type": "string", "description": d, "enum": v});
    let list = |d: &str| json!({"type": "array", "description": d, "items": {"type": "string"}});
    let tool = |name: &str, what: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": what,
            "parameters": {"type": "object", "properties": properties, "required": required},
        })
    };
    let folders = Folder::ALL.iter().map(|f| f.0).collect();
    let kinds = KINDS.iter().map(|k| k.0).collect();
    let mut all = vec![
        tool(
            "open_apps",
            "Launch installed Mac apps or bring them to the front. For the web browser without a page, use the browser the user names, or Safari.",
            json!({"names": list("App names as shown on a Mac, e.g. Safari, Google Chrome, システム設定")}),
            &["names"],
        ),
        tool(
            "open_website",
            "Open a page in the web browser when the user names a site whose address you know for certain. Otherwise use search_web.",
            json!({"url": text("Full address starting with https://")}),
            &["url"],
        ),
        tool(
            "search_web",
            "Search the web in the browser. Also for current information such as weather, news, prices, routes and opening hours.",
            json!({
                "query": text("What to search for, in the user's language, without words like 検索して"),
                "site": one_of("Where to search. Default: google", SITES.iter().map(|s| s.0).collect()),
            }),
            &["query"],
        ),
        tool(
            "find_files",
            "Find files or folders on this Mac by name or content, and open them or show them in Finder. Give words, a kind, a period, or any combination.",
            json!({
                "words": list("Words that all appear in the name or content, without words like ファイル or 先週"),
                "kind": one_of("Only if the user names a kind", kinds),
                "changed_within_days": json!({"type": "integer", "description": "Only if the user names a period, e.g. 1 for since yesterday, 7 for the last week"}),
                "then": one_of("open: the user wants it opened. show: the user only wants to find it", vec!["open", "show"]),
            }),
            &["then"],
        ),
        tool(
            "open_folder",
            "Open one of the standard folders in Finder.",
            json!({"folder": one_of("Which one", folders)}),
            &["folder"],
        ),
        tool(
            "write_text",
            "Type a finished text into the app the user is working in: a message, a reply, a translation of what was said, code, a list. The text is pasted exactly as given, so no introduction, comment or surrounding marks. Leave 〇〇 where a fact is missing.",
            json!({"text": text("The finished text")}),
            &["text"],
        ),
        tool(
            "use_text",
            "Rewrite, translate, summarize or explain text the user has selected or copied. You do not see that text; it is processed separately with your instruction.",
            json!({
                "source": one_of("selection: selected text, also for この文 or ここ. clipboard: copied text", vec!["selection", "clipboard"]),
                "instruction": text("What to do with the text, complete and in the user's language"),
                "result": one_of("replace: type the result in place of the selection. show: only show it, e.g. for a summary or an explanation", vec!["replace", "show"]),
            }),
            &["source", "instruction", "result"],
        ),
        tool(
            "compose_email",
            "Open a new email draft in the mail app. It is not sent. Only when the user wants a new email, not a text for the current app.",
            json!({
                "to": text("Email address, only if the user said one"),
                "subject": text("Subject"),
                "body": text("Text of the email"),
            }),
            &["subject", "body"],
        ),
        tool(
            "set_volume",
            "Change the Mac's sound volume. Give exactly one of the three.",
            json!({
                "level": json!({"type": "integer", "description": "New volume from 0 to 100"}),
                "change": json!({"type": "integer", "description": "Louder or quieter by this much, e.g. 15 or -15"}),
                "muted": json!({"type": "boolean", "description": "true to mute, false to unmute"}),
            }),
            &[],
        ),
        tool(
            "answer",
            "Show a short answer on the screen, for a question you can answer with certainty, including arithmetic and the date.",
            json!({"text": text("The answer, at most about 100 characters")}),
            &["text"],
        ),
        tool(
            "cannot",
            "Say that the request cannot be done: no tool fits, it cannot be undone, or it is not understandable.",
            json!({"reason": text("Why, in one short sentence in the user's language")}),
            &["reason"],
        ),
    ];
    if !scripts.is_empty() {
        all.push(tool(
            "run_script",
            "Run one of the user's own registered scripts. Only when the request clearly means that script. The user is asked to confirm.",
            json!({"name": one_of("Which one", scripts.to_vec())}),
            &["name"],
        ));
    }
    all
}

const SITES: [(&str, &str); 5] = [
    ("google", "https://www.google.com/search?q="),
    ("youtube", "https://www.youtube.com/results?search_query="),
    ("maps", "https://www.google.com/maps/search/?api=1&query="),
    ("wikipedia", "https://ja.wikipedia.org/w/index.php?search="),
    ("amazon", "https://www.amazon.co.jp/s?k="),
];

/// Turns the AI's choice into something to do. `None` when it makes no sense.
pub fn check(name: &str, args: &Value) -> Option<Call> {
    let text = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let texts = |k: &str| -> Vec<String> {
        let all = args[k].as_array().into_iter().flatten().filter_map(Value::as_str);
        all.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(MOST_CALLS).collect()
    };
    Some(match name {
        "open_apps" => {
            let names = texts("names");
            if names.is_empty() {
                return None;
            }
            Call::OpenApps(names)
        }
        "open_website" => {
            let (url, host) = web_address(text("url")?)?;
            Call::OpenWebsite { url, host }
        }
        "search_web" => {
            let query = text("query")?;
            let site = text("site").and_then(|s| SITES.iter().find(|x| x.0 == s));
            Call::SearchWeb {
                url: format!("{}{}", site.unwrap_or(&SITES[0]).1, encoded(query)),
                query: query.to_string(),
            }
        }
        "find_files" => {
            let s = FileSearch {
                words: texts("words"),
                kind: text("kind").and_then(|k| KINDS.iter().find(|x| x.0 == k)).map(|k| k.1),
                days: args["changed_within_days"]
                    .as_f64()
                    .filter(|d| (1.0..=3650.0).contains(d))
                    .map(|d| d.ceil() as u32),
                open: text("then") == Some("open"),
            };
            if s.words.is_empty() && s.kind.is_none() && s.days.is_none() {
                return None;
            }
            Call::FindFiles(s)
        }
        "open_folder" => {
            Call::OpenFolder(Folder::ALL.iter().find(|f| Some(f.0) == text("folder"))?.1)
        }
        "write_text" => Call::WriteText(text("text")?.to_string()),
        "use_text" => Call::UseText {
            source: match text("source")? {
                "clipboard" => Source::Clipboard,
                "selection" => Source::Selection,
                _ => return None,
            },
            instruction: text("instruction")?.to_string(),
            show: text("result") == Some("show"),
        },
        "compose_email" => {
            let mut parts = Vec::new();
            for k in ["subject", "body"] {
                parts.extend(text(k).map(|v| format!("{k}={}", encoded(v))));
            }
            let to = text("to").filter(|t| is_email(t)).unwrap_or("");
            if parts.is_empty() && to.is_empty() {
                return None;
            }
            Call::ComposeEmail(format!("mailto:{to}?{}", parts.join("&")))
        }
        "set_volume" => {
            let number = |k: &str| args[k].as_f64().filter(|n| n.is_finite());
            Call::SetVolume(match (args["muted"].as_bool(), number("level"), number("change")) {
                (_, Some(n), _) => Volume::To(n.clamp(0.0, 100.0) as u8),
                (_, _, Some(n)) => Volume::By(n.clamp(-100.0, 100.0) as i8),
                (Some(m), ..) => Volume::Muted(m),
                _ => return None,
            })
        }
        "run_script" => Call::RunScript(text("name")?.to_string()),
        "answer" => Call::Answer(text("text")?.to_string()),
        "cannot" => Call::Cannot(text("reason").unwrap_or("").to_string()),
        _ => return None,
    })
}

/// Percent-encodes everything but letters, digits and `-._~`.
fn encoded(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn is_email(s: &str) -> bool {
    let fine = |p: &str| {
        !p.is_empty()
            && p.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))
            && !p.starts_with('.')
    };
    s.split_once('@').is_some_and(|(name, host)| fine(name) && fine(host) && host.contains('.'))
}

/// The address with its host, if it is one for the web and nothing else.
fn web_address(s: &str) -> Option<(String, String)> {
    let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let (scheme, rest) = s.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") || rest.len() > 2000 {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    // A name in front of an @ can make an address look like another one.
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':');
    let named = host.contains('.') || host.split(':').next() == Some("localhost");
    if !named || !host.chars().all(plain) || !host.starts_with(|c: char| c.is_ascii_alphanumeric())
    {
        return None;
    }
    if path.chars().any(char::is_control) {
        return None;
    }
    let mut url = format!("{scheme}://{host}");
    for c in path.chars() {
        if c.is_ascii() && !" \"<>\\^`{|}".contains(c) {
            url.push(c);
        } else {
            url.push_str(&encoded(&c.to_string()));
        }
    }
    Some((url, host.to_string()))
}

/// The app meant by a name, out of the names each installed app goes by.
/// `exact` leaves out everything that only resembles it.
pub fn pick_app(name: &str, apps: &[Vec<String>], exact: bool) -> Option<usize> {
    let wanted = plain(name);
    if wanted.is_empty() {
        return None;
    }
    let folded: Vec<Vec<Vec<char>>> =
        apps.iter().map(|names| names.iter().map(|n| plain(n)).collect()).collect();
    let find = |fits: &dyn Fn(&[char]) -> bool| {
        let hits = folded.iter().enumerate().flat_map(|(i, names)| {
            names.iter().filter(|n| !n.is_empty() && fits(n)).map(move |n| (n.len(), i))
        });
        // The shortest name is the main program of a family.
        hits.min().map(|(_, i)| i)
    };
    let same = find(&|n| n == wanted);
    if exact || same.is_some() || wanted.len() < 3 {
        return same;
    }
    let inside = |a: &[char], b: &[char]| a.len() >= b.len() && a.windows(b.len()).any(|w| w == b);
    find(&|n| inside(n, &wanted)).or_else(|| find(&|n| is_near(n, &wanted)))
}

/// Whether opening this only shows something. Programs, scripts and installers
/// open too, but by running, so anything not known to be harmless is refused.
/// Give it the real path, after following links.
pub fn is_document(path: &Path) -> bool {
    const SHOWN: [&str; 60] = [
        "pdf", "txt", "md", "markdown", "rtf", "rtfd", "csv", "tsv", "json", "xml", "yaml", "yml",
        "log", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "pages",
        "numbers", "key", "epub", "jpg", "jpeg", "png", "gif", "heic", "heif", "webp", "tif",
        "tiff", "bmp", "psd", "ai", "sketch", "raw", "dng", "mp3", "m4a", "wav", "aif", "aiff",
        "flac", "aac", "mp4", "m4v", "mov", "avi", "mkv", "webm", "ics", "vcf", "srt", "vtt",
        "tex", "ipynb",
    ];
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) => SHOWN.contains(&e.to_lowercase().as_str()),
        // A folder with this inside can be a program without its ending.
        None => path.is_dir() && !path.join("Contents").exists(),
    }
}

/// Leaves out what nobody means when asking for "the file".
pub fn is_users_file(path: &Path, home: &Path) -> bool {
    let Ok(inside) = path.strip_prefix(home) else { return false };
    let parts: Vec<_> = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    if parts.first().is_some_and(|p| p == "Library")
        && !parts.get(1).is_some_and(|p| p == "Mobile Documents" || p == "CloudStorage")
    {
        return false;
    }
    !parts.is_empty() && !parts.iter().any(|p| p.starts_with('.') || p == "node_modules")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_told_to_the_ai_is_understood() {
        let example = json!({
            "names": ["Safari"], "url": "https://example.com", "query": "天気", "words": ["見積"],
            "then": "open", "folder": "downloads", "text": "a", "source": "selection",
            "instruction": "訳す", "result": "show", "subject": "件名", "body": "本文", "level": 30,
            "reason": "r", "name": "日報",
        });
        let all = declarations(&["日報"]);
        assert_eq!(all.len(), 12);
        for d in &all {
            let name = d["name"].as_str().unwrap();
            assert!(check(name, &example).is_some(), "{name}");
            for r in d["parameters"]["required"].as_array().unwrap() {
                assert!(d["parameters"]["properties"][r.as_str().unwrap()].is_object(), "{name}");
            }
            // An answer without what is needed is refused, not guessed.
            let bare = check(name, &json!({}));
            assert!(bare.is_none() || bare == Some(Call::Cannot(String::new())), "{name}");
        }
        assert_eq!(declarations(&[]).len(), 11);
        assert_eq!(check("run_shell", &json!({"command": "ls"})), None);
    }

    #[test]
    fn only_web_addresses_open() {
        let url = |s: &str| match check("open_website", &json!({ "url": s })) {
            Some(Call::OpenWebsite { url, .. }) => url,
            _ => "refused".into(),
        };
        assert_eq!(url("https://github.com/a?b=c#d"), "https://github.com/a?b=c#d");
        assert_eq!(url("github.com"), "https://github.com");
        assert_eq!(url("http://localhost:3000/"), "http://localhost:3000/");
        assert_eq!(
            url("https://ja.wikipedia.org/wiki/猫 犬"),
            "https://ja.wikipedia.org/wiki/%E7%8C%AB%20%E7%8A%AC"
        );
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "javascript://a.b/%0aalert(1)",
            "x-apple.systempreferences://a.b",
            "raycast://a.b",
            "https://google.com@evil.example/",
            "https://-a.b",
            "https://",
            "https:///x",
            "/Applications/Calculator.app",
            "-a Terminal",
            "https://a.b/\u{1b}",
            "word",
        ] {
            assert_eq!(url(bad), "refused", "{bad}");
        }
    }

    #[test]
    fn what_was_said_stays_inside_the_address() {
        let q = "a&b=c #1/?\"\n%";
        let Some(Call::SearchWeb { url, .. }) =
            check("search_web", &json!({"query": q, "site": "youtube"}))
        else {
            panic!()
        };
        assert_eq!(
            url,
            "https://www.youtube.com/results?search_query=a%26b%3Dc%20%231%2F%3F%22%0D%0A%25"
        );
        let mail = |v: Value| match check("compose_email", &v) {
            Some(Call::ComposeEmail(u)) => u,
            _ => "refused".into(),
        };
        assert_eq!(
            mail(json!({"to": "a@b.jp", "subject": "x&bcc=c@d.jp", "body": "y"})),
            "mailto:a@b.jp?subject=x%26bcc%3Dc%40d.jp&body=y"
        );
        assert_eq!(mail(json!({"to": "a@b.jp?bcc=c@d.jp", "body": "y"})), "mailto:?body=y");
        assert_eq!(mail(json!({"to": "a@b.jp,c@d.jp", "body": "y"})), "mailto:?body=y");
    }

    #[test]
    fn searches_for_files_without_leaving_the_quotes() {
        let s = |v: Value| match check("find_files", &v) {
            Some(Call::FindFiles(s)) => s.queries(),
            _ => vec!["refused".into()],
        };
        assert_eq!(
            s(json!({"words": ["見積", "A*\"社"], "kind": "pdf", "changed_within_days": 7})),
            [
                "kMDItemFSName == \"*見積*\"cd && kMDItemFSName == \"*A\\*\\\"社*\"cd && kMDItemContentTypeTree == \"com.adobe.pdf\" && kMDItemFSContentChangeDate >= $time.today(-7)",
                "kMDItemTextContent == \"*見積*\"cd && kMDItemTextContent == \"*A\\*\\\"社*\"cd && kMDItemContentTypeTree == \"com.adobe.pdf\" && kMDItemFSContentChangeDate >= $time.today(-7)",
            ]
        );
        assert_eq!(s(json!({"kind": "screenshot"})), ["kMDItemIsScreenCapture == 1"]);
        assert_eq!(s(json!({"kind": "anything", "words": [" "]})), ["refused"]);
    }

    #[test]
    fn finds_the_app_that_was_meant() {
        let apps: Vec<Vec<String>> = [
            &["Google Chrome"][..],
            &["Chrome Remote Desktop"],
            &["ターミナル", "Terminal"],
            &["システム設定", "System Settings"],
            &["Microsoft Word"],
            &["メモ", "Notes"],
        ]
        .iter()
        .map(|n| n.iter().map(ToString::to_string).collect())
        .collect();
        let pick = |n: &str| pick_app(n, &apps, false);
        assert_eq!(pick("chrome"), Some(0));
        assert_eq!(pick("たーみなる"), Some(2));
        assert_eq!(pick("System Setting"), Some(3));
        assert_eq!(pick("WORD"), Some(4));
        assert_eq!(pick("メモ"), Some(5));
        assert_eq!(pick("Termnal"), Some(2));
        assert_eq!(pick("Figma"), None);
        assert_eq!(pick("メ"), None);
        assert_eq!(pick(""), None);
        assert_eq!(pick_app("chrome", &apps, true), None);
        assert_eq!(pick_app("Notes", &apps, true), Some(5));
    }

    #[test]
    fn programs_are_never_opened_as_files() {
        for f in ["a.pdf", "見積.XLSX", "b.png", "c.md"] {
            assert!(is_document(Path::new(f)), "{f}");
        }
        for f in [
            "a.command",
            "a.sh",
            "a.app",
            "a.pkg",
            "a.dmg",
            "a.scpt",
            "a.workflow",
            "a.py",
            "a.terminal",
            "a.webloc",
            "a.inetloc",
            "a.fileloc",
            "a.html",
            "a.pdf.app",
            "tool",
            "a.mobileconfig",
        ] {
            assert!(!is_document(Path::new(f)), "{f}");
        }
        assert!(is_document(Path::new("/usr")));
        let home = Path::new("/Users/me");
        let mine = |p: &str| is_users_file(Path::new(p), home);
        assert!(mine("/Users/me/Documents/a.pdf"));
        assert!(mine("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.pdf"));
        assert!(!mine("/Users/me/Library/Caches/a.pdf"));
        assert!(!mine("/Users/me/.config/a") && !mine("/Users/me/x/node_modules/a.md"));
        assert!(!mine("/etc/a.txt") && !mine("/Users/me"));
    }

    #[test]
    fn numbers_stay_in_range() {
        let v = |v: Value| check("set_volume", &v);
        assert_eq!(v(json!({"level": 900})), Some(Call::SetVolume(Volume::To(100))));
        assert_eq!(v(json!({"change": -15})), Some(Call::SetVolume(Volume::By(-15))));
        assert_eq!(v(json!({"muted": true})), Some(Call::SetVolume(Volume::Muted(true))));
        assert_eq!(v(json!({"level": "30; rm"})), None);
    }
}
