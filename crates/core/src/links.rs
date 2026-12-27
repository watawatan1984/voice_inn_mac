//! Links the user registered: web pages, folders, and commands of Raycast or
//! another app. They may leave a blank for something that is said, written the
//! way Raycast's quicklinks write it: `https://example.com/?q={argument}`.

use std::path::{Path, PathBuf};

const LONGEST: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Upper,
    Lower,
    Trim,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    Blank { name: String, default: Option<String>, raw: bool, changes: Vec<Change> },
}

/// Why a link cannot be used, as far as the user can do something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It uses `{clipboard}`, `{date}` or another blank only Raycast can fill.
    Placeholder,
    /// Not an address, a path or an app's link.
    NotALink,
    /// It needs something said along with its phrase.
    NeedsWords,
    /// What was said cannot stand in this place.
    BadWords,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link(Vec<Part>);

/// Where a link leads once it is complete.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// `http` or `https`.
    Web(String),
    /// `raycast://...`
    Raycast(String),
    /// Another app's link, such as `slack://...`.
    App(String),
    File(PathBuf),
}

/// What Raycast offers besides `{argument}`; see "Dynamic Placeholders" in its
/// manual.
const OTHERS: [&str; 10] = [
    "clipboard",
    "snippet",
    "cursor",
    "date",
    "time",
    "datetime",
    "day",
    "uuid",
    "selection",
    "browser-tab",
];

impl Link {
    pub fn parse(s: &str) -> Result<Self, Refused> {
        let s = s.trim();
        if s.is_empty() || s.len() > LONGEST || s.chars().any(char::is_control) {
            return Err(Refused::NotALink);
        }
        let mut parts = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut text = String::new();
        let mut rest = s;
        while let Some(at) = rest.find('{') {
            text.push_str(&rest[..at]);
            rest = &rest[at..];
            let Some((inside, after)) = braces(rest) else { break };
            match blank(inside)? {
                Some(part) => {
                    // One thing is said, so only one argument may be open.
                    if let Part::Blank { name, default: None, .. } = &part {
                        if !names.contains(name) {
                            names.push(name.clone());
                        }
                    }
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(part);
                }
                // Braces of its own, as in some search addresses.
                None => text.push_str(&rest[..rest.len() - after.len()]),
            }
            rest = after;
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        if names.len() > 1 {
            return Err(Refused::Placeholder);
        }
        let link = Self(parts);
        // Where it leads must be fixed, whatever is said later.
        let Some(Part::Text(start)) = link.0.first() else { return Err(Refused::NotALink) };
        match kind(start) {
            // The host may not be left open either.
            Some(Kind::Web) if link.takes_words() => {
                let host = start.split_once("://").map_or(start.as_str(), |s| s.1);
                if !host.contains(['/', '?', '#']) {
                    return Err(Refused::NotALink);
                }
            }
            Some(_) => {}
            None => return Err(Refused::NotALink),
        }
        Ok(link)
    }

    /// Whether something can be said along with the phrase.
    pub fn takes_words(&self) -> bool {
        self.0.iter().any(|p| matches!(p, Part::Blank { .. }))
    }

    pub fn needs_words(&self) -> bool {
        self.0.iter().any(|p| matches!(p, Part::Blank { default: None, .. }))
    }

    /// The argument that takes what is said: the one that needs it, or else the
    /// first that could.
    fn spoken(&self) -> Option<&str> {
        let blanks = |open: bool| {
            self.0.iter().find_map(move |p| match p {
                Part::Blank { name, default, .. } if !open || default.is_none() => {
                    Some(name.as_str())
                }
                _ => None,
            })
        };
        blanks(true).or_else(|| blanks(false))
    }

    /// Whether it opens in the web browser, which changes nothing by itself.
    pub fn is_web(&self) -> bool {
        matches!(self.0.first(), Some(Part::Text(s)) if matches!(kind(s), Some(Kind::Web)))
    }

    pub fn is_raycast(&self) -> bool {
        matches!(self.0.first(), Some(Part::Text(s)) if matches!(kind(s), Some(Kind::Raycast)))
    }

    /// Fills the blanks. What was said is encoded, so it stays one value.
    pub fn fill(&self, said: Option<&str>, home: &Path) -> Result<Target, Refused> {
        let said = said.map(str::trim).filter(|s| !s.is_empty());
        let Some(Part::Text(start)) = self.0.first() else { return Err(Refused::NotALink) };
        let kind = kind(start).ok_or(Refused::NotALink)?;
        let mut out = String::new();
        for p in &self.0 {
            let (name, default, raw, changes) = match p {
                Part::Text(t) => {
                    out.push_str(t);
                    continue;
                }
                Part::Blank { name, default, raw, changes } => (name, default, *raw, changes),
            };
            let said = said.filter(|_| Some(name.as_str()) == self.spoken());
            let mut value = match (said, default) {
                (Some(s), _) => s.to_string(),
                (None, Some(d)) => d.clone(),
                (None, None) => return Err(Refused::NeedsWords),
            };
            for c in changes {
                value = match c {
                    Change::Upper => value.to_uppercase(),
                    Change::Lower => value.to_lowercase(),
                    Change::Trim => value.trim().to_string(),
                };
            }
            value.retain(|c| !c.is_control());
            match kind {
                // One name in a folder, and nothing above it.
                Kind::File => {
                    if value.contains('/') || value == ".." || value == "." || value.is_empty() {
                        return Err(Refused::BadWords);
                    }
                    // In a file:// address "%2F" would become a slash later.
                    let is_address = !start.starts_with(['/', '~']);
                    out.push_str(&if is_address { encoded(&value) } else { value });
                }
                _ if raw => out.push_str(&tidy(&value)),
                // Raycast takes arguments as JSON inside the address. A quote
                // must not end the value there.
                Kind::Raycast => {
                    let json = serde_json::Value::from(value).to_string();
                    out.push_str(&encoded(&json[1..json.len() - 1]));
                }
                _ => out.push_str(&encoded(&value)),
            }
        }
        if out.len() > 4 * LONGEST {
            return Err(Refused::BadWords);
        }
        Ok(match kind {
            Kind::Web => {
                let out = match out {
                    o if start.contains("://") => o,
                    o if start.starts_with("localhost") => format!("http://{o}"),
                    o => format!("https://{o}"),
                };
                Target::Web(tidy(&out))
            }
            Kind::Raycast => Target::Raycast(tidy(&out)),
            Kind::App => Target::App(tidy(&out)),
            Kind::File => Target::File(path(&out, home).ok_or(Refused::NotALink)?),
        })
    }
}

/// `{...}` at the start of `s`: what is inside, and what follows. Quoted values
/// may contain a closing brace.
fn braces(s: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '"' => quoted = !quoted,
            '}' if !quoted => return Some((&s[1..i], &s[i + 1..])),
            _ => {}
        }
    }
    None
}

/// `None` if these braces are just text.
fn blank(inside: &str) -> Result<Option<Part>, Refused> {
    let mut pieces = split_outside_quotes(inside);
    let first = pieces.remove(0);
    let (word, attributes) = match first.split_once(char::is_whitespace) {
        Some((w, a)) => (w, a),
        None => (first, ""),
    };
    let word = word.to_lowercase();
    if OTHERS.contains(&word.as_str()) {
        return Err(Refused::Placeholder);
    }
    // `{query}` is how Raycast's quicklinks used to write it.
    if word != "argument" && word != "query" {
        return Ok(None);
    }
    let mut raw = false;
    let mut changes = Vec::new();
    for m in pieces {
        match m.to_lowercase().as_str() {
            "raw" => raw = true,
            "percent-encode" => raw = false,
            "uppercase" => changes.push(Change::Upper),
            "lowercase" => changes.push(Change::Lower),
            "trim" => changes.push(Change::Trim),
            _ => return Err(Refused::Placeholder),
        }
    }
    let default = attribute(attributes, "default");
    let name = attribute(attributes, "name").unwrap_or_default();
    Ok(Some(Part::Blank { name, default, raw, changes }))
}

fn split_outside_quotes(s: &str) -> Vec<&str> {
    let mut quoted = false;
    let parts = s.split(|c| {
        quoted ^= c == '"';
        c == '|' && !quoted
    });
    parts.map(str::trim).collect()
}

/// The value of `name="value"`.
fn attribute(s: &str, name: &str) -> Option<String> {
    let mut rest = s;
    while let Some((key, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let (value, next) = match after.strip_prefix('"') {
            Some(q) => q.split_once('"').unwrap_or((q, "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.to_string());
        }
        rest = next;
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Web,
    Raycast,
    App,
    File,
}

/// What a link is, judged by how it starts.
fn kind(start: &str) -> Option<Kind> {
    if start.starts_with('/') || start == "~" || start.starts_with("~/") {
        return Some(Kind::File);
    }
    let scheme: String =
        start.chars().take_while(|c| !matches!(c, ':' | '/' | '?' | '#')).collect();
    let rest = &start[scheme.len()..];
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    if let (true, Some(rest)) = (is_scheme, rest.strip_prefix(':')) {
        return match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => rest.strip_prefix("//").and_then(|r| {
                // A name in front of an @ makes an address look like another.
                let host = r.split(['/', '?', '#']).next().unwrap_or("");
                (!host.is_empty() && !host.contains('@')).then_some(Kind::Web)
            }),
            "raycast" => rest.starts_with("//").then_some(Kind::Raycast),
            "file" => rest.starts_with("///").then_some(Kind::File),
            // These run what they contain.
            "javascript" | "data" | "vbscript" => None,
            // "localhost:3000" is an address, not a scheme.
            _ if rest.starts_with(|c: char| c.is_ascii_digit()) && scheme.contains('.')
                || scheme.eq_ignore_ascii_case("localhost") =>
            {
                Some(Kind::Web)
            }
            _ => (!rest.is_empty()).then_some(Kind::App),
        };
    }
    // "github.com/..." without the https.
    let host = start.split(['/', '?', '#']).next().unwrap_or("");
    let is_host = host.contains('.')
        && !host.starts_with('.')
        && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'));
    is_host.then_some(Kind::Web)
}

fn path(s: &str, home: &Path) -> Option<PathBuf> {
    let p = match s.get(..7) {
        Some(f) if f.eq_ignore_ascii_case("file://") => PathBuf::from(decoded(&s[7..])?),
        _ => match s.strip_prefix('~') {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(s),
        },
    };
    p.is_absolute().then_some(p)
}

fn decoded(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [bytes.next()?, bytes.next()?];
        let hex = std::str::from_utf8(&hex).ok()?;
        out.push(u8::from_str_radix(hex, 16).ok()?);
    }
    String::from_utf8(out).ok().filter(|s| !s.contains('\0'))
}

/// Percent-encodes everything but letters, digits and `-._~`.
pub fn encoded(s: &str) -> String {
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

/// Encodes only what may not stand in an address at all.
pub fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_graphic() && !"\"<>\\^`{|}".contains(c) {
            out.push(c);
        } else {
            out.push_str(&encoded(&c.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(link: &str, said: Option<&str>) -> String {
        let home = Path::new("/Users/me");
        match Link::parse(link).and_then(|l| l.fill(said, home)) {
            Ok(Target::Web(s)) => format!("web {s}"),
            Ok(Target::Raycast(s)) => format!("raycast {s}"),
            Ok(Target::App(s)) => format!("app {s}"),
            Ok(Target::File(p)) => format!("file {}", p.display()),
            Err(e) => format!("{e:?}"),
        }
    }

    #[test]
    fn opens_what_raycast_opens() {
        for (link, said, to) in [
            ("https://github.com/a?b=c#d", None, "web https://github.com/a?b=c#d"),
            ("github.com/watawatan1984", None, "web https://github.com/watawatan1984"),
            ("localhost:3000/x", None, "web http://localhost:3000/x"),
            (
                "https://duckduckgo.com/?q={argument}",
                Some("猫 犬"),
                "web https://duckduckgo.com/?q=%E7%8C%AB%20%E7%8A%AC",
            ),
            (
                r#"https://google.com/search?q={argument name="query"}"#,
                Some("a&b=c"),
                "web https://google.com/search?q=a%26b%3Dc",
            ),
            (r#"https://a.b/{argument name="lang" default="ja"}"#, None, "web https://a.b/ja"),
            ("https://a.b/{query}/x", Some("1"), "web https://a.b/1/x"),
            ("https://a.b/?q={argument | trim | uppercase}", Some("ab"), "web https://a.b/?q=AB"),
            ("https://a.b/{argument | raw}", Some("x/y z"), "web https://a.b/x/y%20z"),
            ("https://a.b/?f={\"a\":1}", None, "web https://a.b/?f=%7B%22a%22:1%7D"),
            ("spotify://playlist/1", None, "app spotify://playlist/1"),
            (
                "shortcuts://run-shortcut?name={argument}",
                Some("朝"),
                "app shortcuts://run-shortcut?name=%E6%9C%9D",
            ),
            ("mailto:a@b.jp", None, "app mailto:a@b.jp"),
            ("~/Downloads", None, "file /Users/me/Downloads"),
            ("/Applications", None, "file /Applications"),
            ("file:///Users/me/a%20b.pdf", None, "file /Users/me/a b.pdf"),
            ("~/Projects/{argument}", Some("voice"), "file /Users/me/Projects/voice"),
            (
                "raycast://extensions/raycast/calendar/my-schedule?launchType=background",
                None,
                "raycast raycast://extensions/raycast/calendar/my-schedule?launchType=background",
            ),
        ] {
            assert_eq!(fill(link, said), to, "{link}");
        }
    }

    #[test]
    fn says_what_it_cannot_do() {
        assert_eq!(fill("https://a.b/?q={argument}", None), "NeedsWords");
        assert_eq!(fill("https://a.b/?q={argument}", Some(" ")), "NeedsWords");
        for p in ["{clipboard}", "{selection | raw}", "{date format=\"yyyy\"}", "{uuid}"] {
            assert_eq!(fill(&format!("https://a.b/{p}"), None), "Placeholder", "{p}");
        }
        let two = r#"https://a.b/{argument name="a"}/{argument name="b"}"#;
        assert_eq!(fill(two, Some("x")), "Placeholder");
        let same = r#"https://a.b/{argument name="a"}/{argument name="a"}"#;
        assert_eq!(fill(same, Some("x")), "web https://a.b/x/x");
        let extra = r#"https://a.b/{argument name="to" default="ja"}/{argument name="text"}"#;
        assert_eq!(fill(extra, Some("x")), "web https://a.b/ja/x");
    }

    #[test]
    fn what_was_said_never_decides_where_it_leads() {
        for bad in [
            "{argument}",
            "{argument | raw}",
            "https://{argument}.example.com/",
            "https://example.com{argument}",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://google.com@evil.example/",
            "https:///x",
            "-a Terminal",
            "-R",
            "word",
            "",
            "https://a.b/\u{1b}",
        ] {
            assert_eq!(fill(bad, Some("evil")), "NotALink", "{bad}");
        }
        for up in ["..", "../../etc", "a/b", "."] {
            assert_eq!(fill("~/Projects/{argument}", Some(up)), "BadWords", "{up}");
        }
        for (said, name) in [("..%2F..%2Fetc", "..%2F..%2Fetc"), ("100%", "100%"), ("メモ", "メモ")]
        {
            for start in ["file:///Users/me/a/", "~/a/"] {
                let to = fill(&format!("{start}{{argument}}"), Some(said));
                assert_eq!(to, format!("file /Users/me/a/{name}"));
            }
        }
        // A quote in the words does not add an argument of its own.
        let link = "raycast://extensions/a/b/c?arguments=%7B%22q%22%3A%22{argument}%22%7D";
        let to = fill(link, Some(r#"x","evil":"y"#));
        let json = decoded(to.split_once("arguments=").unwrap().1).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v, serde_json::json!({"q": r#"x","evil":"y"#}));
    }

    #[test]
    fn knows_its_kind() {
        let l = |s| Link::parse(s).unwrap();
        assert!(l("https://a.b/{query}").is_web() && l("https://a.b/{query}").needs_words());
        assert!(l("raycast://confetti").is_raycast() && !l("raycast://confetti").is_web());
        let d = l(r#"https://a.b/{argument default="x"}"#);
        assert!(d.takes_words() && !d.needs_words());
    }
}
