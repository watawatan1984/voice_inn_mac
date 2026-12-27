//! Picks a prompt that suits the app being typed into.

use crate::config::Config;
use serde_json::{json, Value};

pub const CATEGORIES: [&str; 4] = ["DEV", "BIZ", "DOC", "STD"];

/// The app and window that were in front when the recording key went down.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub app: String,
    pub title: String,
}

impl Window {
    /// Windows and Linux put the app's name at the end of a window title and
    /// macOS does not, so it is added here. The keywords rely on it.
    pub fn full_title(&self) -> String {
        let (app, title) = (self.app.trim(), self.title.trim());
        if title.is_empty() {
            app.to_string()
        } else if app.is_empty() || title.to_lowercase().contains(&app.to_lowercase()) {
            title.to_string()
        } else {
            format!("{title} - {app}")
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prompts {
    /// A hint for the recognition.
    pub whisper: String,
    /// How to polish the text.
    pub refine: String,
    pub category: Option<String>,
}

pub fn detect_category(settings: &Value, title: &str) -> &'static str {
    let title = title.to_lowercase();
    for id in &CATEGORIES[..3] {
        let words = settings["app_categories"][*id].as_array();
        let hit = words.into_iter().flatten().filter_map(Value::as_str).any(|w| {
            let w = w.trim().to_lowercase();
            !w.is_empty() && title.contains(&w)
        });
        if hit {
            return id;
        }
    }
    "STD"
}

/// The category the user assigned to this app, or else the detected one.
pub fn category_for(settings: &Value, w: &Window) -> &'static str {
    let assigned = settings["detected_apps"][w.app.as_str()]["user_category"].as_str();
    assigned
        .and_then(|a| CATEGORIES.into_iter().find(|c| *c == a))
        .unwrap_or_else(|| detect_category(settings, &w.full_title()))
}

pub fn prompts_for(cfg: &Config, w: Option<&Window>) -> Prompts {
    let mut p = Prompts {
        whisper: cfg.prompt("groq_whisper_prompt"),
        refine: cfg.inherited_prompt().unwrap_or_else(|| cfg.prompt("groq_refine_system_prompt")),
        category: None,
    };
    let Some(w) = w.filter(|_| cfg.context_aware()) else { return p };
    let title = w.full_title();
    if title.is_empty() {
        return p;
    }
    let category = category_for(cfg.settings(), w);
    if let Some(template) = cfg.settings()["category_prompts"][category].as_str() {
        if !template.trim().is_empty() {
            // A title can come from a web page, and this is part of an instruction.
            let title: String = title.chars().filter(|c| !c.is_control()).take(120).collect();
            p.refine = template.replace("{window_title}", &title);
        }
    }
    p.category = Some(category.to_string());
    p
}

/// Adds an app to the "detected apps" list the first time it is used.
/// Returns the change to save, or `None` when it is already listed.
pub fn detected_app_change(settings: &Value, w: &Window) -> Option<Value> {
    let title = w.full_title();
    if w.app.is_empty() || title.is_empty() || settings["detected_apps"].get(&w.app).is_some() {
        return None;
    }
    let mut apps = settings["detected_apps"].as_object().cloned().unwrap_or_default();
    apps.insert(
        w.app.clone(),
        json!({
            "title_sample": title,
            "auto_category": detect_category(settings, &title),
            "user_category": null,
        }),
    );
    Some(json!({ "detected_apps": apps }))
}

/// Whether Whisper repeated its hint instead of what was said, which it does
/// when the sound is faint: most of the text's neighbouring letters then stand
/// next to each other in the hint too.
pub fn echoes(text: &str, hint: &str) -> bool {
    let pairs = |s: &str| -> Vec<(char, char)> {
        let c: Vec<char> = s.chars().filter(|c| c.is_alphanumeric()).collect();
        c.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (text, hint) = (pairs(text), pairs(hint));
    let known = text.iter().filter(|p| hint.contains(p)).count();
    text.len() >= 2 && known * 5 >= text.len() * 4
}

/// Applies the user's dictionary in the order it was written.
pub fn apply_dictionary(text: &str, dictionary: &[(String, String)]) -> String {
    dictionary.iter().fold(text.to_string(), |t, (from, to)| t.replace(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{temp_dir, Paths};

    fn w(app: &str, title: &str) -> Window {
        Window { app: app.into(), title: title.into() }
    }

    #[test]
    fn mac_titles_get_the_app_name() {
        assert_eq!(w("Code", "main.rs").full_title(), "main.rs - Code");
        assert_eq!(w("Slack", "general - Slack").full_title(), "general - Slack");
        assert_eq!(w("Finder", "").full_title(), "Finder");
        assert_eq!(w("", "x").full_title(), "x");
    }

    #[test]
    fn detects_like_the_python_version_and_honours_the_users_choice() {
        let mut c = Config::load(Paths::in_dir(&temp_dir("ctx")));
        let s = c.settings().clone();
        assert_eq!(detect_category(&s, "main.rs - Code"), "DEV");
        assert_eq!(detect_category(&s, "Inbox - Mail"), "BIZ");
        assert_eq!(detect_category(&s, "無題 - メモ"), "DOC");
        assert_eq!(detect_category(&s, "Finder"), "STD");
        assert_eq!(detect_category(&s, ""), "STD");

        let slack = w("Slack", "general");
        c.update(detected_app_change(c.settings(), &slack).unwrap()).unwrap();
        assert_eq!(detected_app_change(c.settings(), &slack), None);
        assert_eq!(c.settings()["detected_apps"]["Slack"]["auto_category"], "BIZ");
        assert_eq!(category_for(c.settings(), &slack), "BIZ");
        let mut apps = c.settings()["detected_apps"].clone();
        apps["Slack"]["user_category"] = json!("DOC");
        c.update(json!({ "detected_apps": apps })).unwrap();
        assert_eq!(category_for(c.settings(), &slack), "DOC");
    }

    #[test]
    fn prompts_carry_the_context() {
        let mut c = Config::load(Paths::in_dir(&temp_dir("ctx2")));
        c.update(json!({"category_prompts": {"DEV": "{window_title} と {x: 1}"}})).unwrap();
        let win = w("Terminal", "zsh");
        let p = prompts_for(&c, Some(&win));
        assert_eq!(p.refine, "zsh - Terminal と {x: 1}");
        assert_eq!(p.category.as_deref(), Some("DEV"));
        let long = w("Terminal", &format!("a\n{}", "b".repeat(500)));
        let p = prompts_for(&c, Some(&long));
        assert!(p.refine.starts_with("ab") && p.refine.chars().count() < 140);
        assert_eq!(prompts_for(&c, None).category, None);
        c.update(json!({"context_aware_enabled": false})).unwrap();
        let p = prompts_for(&c, Some(&win));
        assert_eq!((p.category, p.refine), (None, c.prompt("groq_refine_system_prompt")));
    }

    #[test]
    fn dictionary_runs_in_order() {
        let d = vec![("a".into(), "b".into()), ("b".into(), "c".into())];
        assert_eq!(apply_dictionary("ab", &d), "cc");
    }

    #[test]
    fn notices_a_repeated_hint() {
        let hint =
            "あなたは一流のプロの文字起こし専門家です。音声入力による日本語の文字起こしです。";
        assert!(echoes(hint, hint));
        assert!(echoes("音声入力による日本語の文字起こし専門家です。", hint));
        assert!(!echoes("Pythonでスクリプトを書いて、GitHubにプッシュしてください。", hint));
        assert!(!echoes("今日は音声入力のテストをしています。", hint));
        assert!(!echoes("", hint));
        assert!(!echoes("こんにちは", ""));
    }
}
