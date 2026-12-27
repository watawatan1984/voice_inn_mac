//! The last 50 results, in the same `history.json` format as before.

use crate::paths::{put_aside, write_atomic};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_ITEMS: usize = 50;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub created_at: String,
    pub provider: String,
    pub text: String,
    pub error: String,
}

impl Item {
    pub fn is_text(&self) -> bool {
        !self.text.trim().is_empty()
    }

    /// The text, or the reason there is none.
    pub fn body(&self) -> &str {
        if self.is_text() {
            self.text.trim()
        } else {
            self.error.trim()
        }
    }

    pub fn preview(&self) -> String {
        let s = self.body().replace('\n', " ");
        if s.chars().count() > 80 {
            s.chars().take(77).chain("...".chars()).collect()
        } else {
            s
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty()
            || [&self.created_at, &self.provider, &self.text, &self.error]
                .iter()
                .any(|f| f.to_lowercase().contains(&q))
    }
}

/// `None` when there is a file but not a history in it.
fn load_raw(path: &Path) -> Option<Vec<Value>> {
    let bytes = match fs::read(path) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => return Some(Vec::new()),
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    match serde_json::from_slice(&bytes) {
        Ok(Value::Array(a)) => Some(a),
        Ok(Value::Object(mut o)) => match o.remove("items") {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

pub fn load(path: &Path) -> Vec<Item> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    load_raw(path)
        .unwrap_or_default()
        .iter()
        .filter(|v| v.is_object())
        .take(MAX_ITEMS)
        .map(|v| Item {
            created_at: s(v, "created_at"),
            provider: s(v, "provider"),
            text: s(v, "text"),
            error: s(v, "error"),
        })
        .collect()
}

pub fn append(path: &Path, text: &str, error: &str, provider: &str) -> std::io::Result<()> {
    let (text, error) = (text.trim(), error.trim());
    if text.is_empty() && error.is_empty() {
        return Ok(());
    }
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let mut items = load_raw(path).unwrap_or_else(|| {
        // Starting over must not cost what was there.
        put_aside(path);
        Vec::new()
    });
    items.insert(
        0,
        json!({
            "id": ms.to_string(),
            "created_at": now_iso(),
            "provider": provider,
            "text": text,
            "error": if error.is_empty() { Value::Null } else { json!(error) },
        }),
    );
    items.truncate(MAX_ITEMS);
    let bytes = serde_json::to_vec_pretty(&json!({"version": 1, "items": items}))?;
    write_atomic(path, &bytes)
}

/// Local time such as `2026-12-27T10:15:00+09:00`.
pub fn now_iso() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    iso_local(secs as libc::time_t)
}

fn iso_local(t: libc::time_t) -> String {
    // SAFETY: both pointers are valid for the call, and localtime_r fills `tm`.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    let off = tm.tm_gmtoff / 60;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        if off < 0 { '-' } else { '+' },
        off.abs() / 60,
        off.abs() % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::temp_dir;

    #[test]
    fn keeps_the_newest_fifty() {
        let p = temp_dir("hist").join("history.json");
        for i in 0..55 {
            append(&p, &format!("t{i}"), "", "groq").unwrap();
        }
        append(&p, "  ", "", "groq").unwrap();
        append(&p, "", "no key", "gemini").unwrap();
        let h = load(&p);
        assert_eq!(h.len(), 50);
        assert_eq!((h[0].is_text(), h[0].body()), (false, "no key"));
        assert_eq!(h[1].text, "t54");
        assert!(h[0].created_at.len() == 25, "{}", h[0].created_at);
    }

    #[test]
    fn reads_python_files_and_survives_damage() {
        let d = temp_dir("hist2");
        let p = d.join("h.json");
        fs::write(&p, r#"[{"text":"a","error":null},3,{"error":"e"}]"#).unwrap();
        assert_eq!(load(&p).len(), 2);
        fs::write(&p, r#"{"version":1,"items":[{"text":"x"}]}"#).unwrap();
        append(&p, "y", "", "local").unwrap();
        assert_eq!(load(&p).iter().map(|i| i.text.clone()).collect::<Vec<_>>(), ["y", "x"]);
        fs::write(&p, "{").unwrap();
        assert!(load(&p).is_empty());
        append(&p, "z", "", "local").unwrap();
        assert_eq!(load(&p).len(), 1);
        assert_eq!(fs::read_to_string(d.join("h.json.broken")).unwrap(), "{");
    }

    #[test]
    fn preview_and_search() {
        let i = Item { text: "あ\n".repeat(90), provider: "Groq".into(), ..Default::default() };
        assert_eq!(i.preview().chars().count(), 80);
        assert!(i.matches(" groq ") && i.matches("") && !i.matches("zzz"));
    }
}
