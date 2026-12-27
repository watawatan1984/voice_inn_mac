//! The "Assist" tab of the settings: which phrases do what.

use crate::app::{self, App};
use crate::settings::act;
use crate::ui::{self, Page, Popup, Table, TextArea};
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::path::Path;
use voice_in_core::assist::Assist;
use voice_in_core::config::{Config, HoldKey};
use voice_in_core::raycast::{self, Failed, Import};

/// What a row does is kept apart from its phrases, which are typed right in
/// the table.
struct Row {
    /// As saved, so that anything a later version added survives this one.
    saved: Value,
    kind: String,
    content: String,
    confirm: bool,
}

pub struct AssistTab {
    enabled: Retained<NSButton>,
    key: Popup,
    free: Retained<NSButton>,
    table: Table,
    detail: TextArea,
    confirm: Retained<NSButton>,
    rows: Vec<Row>,
    /// The row whose content is in the text area.
    shown: Option<usize>,
}

const KIND: usize = 1;
const CONTENT: usize = 2;

/// Where the content of a kind is kept in the settings file.
fn field(kind: &str) -> Option<&'static str> {
    match kind {
        "app" | "script" => Some("path"),
        "link" | "raycast" => Some("link"),
        "ai" => Some("prompt"),
        _ => None,
    }
}

fn kind_name(cfg: &Config, kind: &str) -> String {
    cfg.t(match kind {
        "app" => "assist_app",
        "script" => "assist_script",
        "link" => "assist_link",
        "raycast" => "assist_raycast",
        "ai" => "assist_ai",
        _ => "assist_other",
    })
}

fn cells(cfg: &Config, words: &str, row: &Row) -> Vec<String> {
    vec![words.to_string(), kind_name(cfg, &row.kind), row.content.replace('\n', " ")]
}

/// A row as it is saved, and its phrases.
fn row(m: &Value) -> (String, Row) {
    let kind = m["kind"].as_str().unwrap_or("").to_string();
    let content = field(&kind).and_then(|f| m[f].as_str()).unwrap_or("").to_string();
    let words: Vec<&str> =
        m["words"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let confirm = m["confirm"].as_bool().unwrap_or(false);
    (words.join("、"), Row { saved: m.clone(), kind, content, confirm })
}

impl AssistTab {
    pub fn add(p: &mut Page, cfg: &Config) -> Self {
        let t = |k: &str| cfg.t(k);
        let enabled = p.checkbox(&t("assist_enable"), cfg.assist_enabled());
        let names: Vec<String> =
            HoldKey::ASSIST.iter().map(|k| t(&format!("hold_{}", k.id()))).collect();
        let at = HoldKey::ASSIST.iter().position(|k| *k == cfg.assist_key()).unwrap_or(0);
        let key = p.popup(&format!("{}:", t("assist_key")), &names, at);
        let free = p.checkbox(&t("assist_free"), cfg.assist().free);
        p.paragraph(&t("assist_help"), 12.0);
        let columns =
            [(t("assist_words"), 230.0), (t("assist_does"), 150.0), (t("assist_content"), 280.0)];
        let table = p.table(&columns, 130.0, true);
        table.lock(&[KIND, CONTENT]);
        table.on_select(act(|s, _| s.assist.selected()));
        let app = p.button(&t("assist_add_app"), act(|s, a| s.assist.choose(a, "app")));
        let script = p.button(&t("assist_add_script"), act(|s, a| s.assist.choose(a, "script")));
        let link = p.button(
            &t("assist_add_link"),
            act(|s, a| s.assist.add_row(a, "link", "", "https://".into())),
        );
        let raycast = p.button(
            &t("assist_add_raycast"),
            act(|s, a| s.assist.add_row(a, "raycast", "", "raycast://".into())),
        );
        let ai = p.button(
            &t("assist_add_ai"),
            act(|s, a| {
                let (words, prompt) = (a.t("assist_example_words"), a.t("assist_example_prompt"));
                s.assist.add_row(a, "ai", &words, prompt);
            }),
        );
        let remove = p.button(&t("dict_remove"), act(|s, _| s.assist.remove()));
        p.buttons(&[&app, &script, &link, &raycast, &ai, &remove]);
        let import = p.button(&t("assist_import"), act(|s, a| s.assist.choose_import(a)));
        p.buttons(&[&import]);
        p.caption(&t("assist_detail"));
        let detail = p.text_area("", 60.0, true);
        let confirm = p.checkbox(&t("assist_confirm_row"), false);

        let mut rows = Vec::new();
        let mut shown = Vec::new();
        for m in cfg.settings()["assist"]["modes"].as_array().into_iter().flatten() {
            let (words, row) = row(m);
            shown.push(cells(cfg, &words, &row));
            rows.push(row);
        }
        table.set_rows(shown);
        let mut tab = Self { enabled, key, free, table, detail, confirm, rows, shown: None };
        tab.show(None);
        tab
    }

    /// Puts the content of a row into the text area.
    fn show(&mut self, i: Option<usize>) {
        let row = i.and_then(|i| self.rows.get(i));
        self.detail.set(row.map_or("", |r| &r.content));
        self.detail.enable(row.is_some_and(|r| field(&r.kind).is_some()));
        let on = row.is_some_and(|r| r.confirm);
        self.confirm.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        // What the AI writes is not something to ask about.
        self.confirm.setEnabled(row.is_some_and(|r| field(&r.kind).is_some() && r.kind != "ai"));
        self.shown = i.filter(|_| row.is_some());
    }

    /// Takes over what was typed in the text area.
    fn keep(&mut self) {
        let Some(i) = self.shown else { return };
        let row = &mut self.rows[i];
        if field(&row.kind).is_some() {
            row.content = self.detail.value().trim().to_string();
            row.confirm = self.confirm.state() == NSControlStateValueOn;
            self.table.set_cell(i, CONTENT, &row.content.replace('\n', " "));
        }
    }

    fn selected(&mut self) {
        let now = self.table.selected();
        if now != self.shown {
            self.keep();
            self.show(now);
        }
    }

    fn remove(&mut self) {
        self.keep();
        let Some(i) = self.table.selected().filter(|i| *i < self.rows.len()) else { return };
        self.table.remove_selected();
        self.rows.remove(i);
        let next = i.min(self.rows.len().saturating_sub(1));
        if self.rows.is_empty() {
            return self.show(None);
        }
        self.table.select(next);
        self.show(Some(next));
    }

    fn add_row(&mut self, a: &App, kind: &str, words: &str, content: String) {
        self.keep();
        let row = Row { saved: json!({}), kind: kind.to_string(), content, confirm: false };
        self.table.end_editing();
        let mut all = self.table.rows();
        all.push(cells(&a.cfg.borrow(), words, &row));
        self.rows.push(row);
        let last = self.rows.len() - 1;
        self.table.set_rows(all);
        self.show(Some(last));
        self.table.edit(last);
    }

    /// Asks for the app or script. The row is added once it is chosen.
    fn choose(&self, a: &'static App, kind: &'static str) {
        let Some(window) = self.detail.scroll.window() else { return };
        let panel = NSOpenPanel::openPanel(a.mtm);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if kind == "app" {
            #[allow(deprecated)] // Its successor needs one more framework.
            panel.setAllowedFileTypes(Some(&NSArray::from_slice(&[ns_string!("app")])));
            let folder = NSURL::fileURLWithPath(ns_string!("/Applications"));
            panel.setDirectoryURL(Some(&folder));
        }
        let chosen = panel.clone();
        let done = block2::RcBlock::new(move |answer: NSModalResponse| {
            if answer != NSModalResponseOK {
                return;
            }
            let Some(path) = chosen.URL().and_then(|u| u.path()) else { return };
            let words = words_for(&path, kind);
            let path = path.to_string();
            app::later(0, move |a| a.with_settings(|s| s.assist.add_row(a, kind, &words, path)));
        });
        panel.beginSheetModalForWindow_completionHandler(&window, &done);
    }

    /// Asks for what Raycast exported, or for a folder with Script Commands.
    fn choose_import(&self, a: &'static App) {
        let Some(window) = self.detail.scroll.window() else { return };
        let panel = NSOpenPanel::openPanel(a.mtm);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(false);
        panel.setMessage(Some(&NSString::from_str(&a.t("assist_import_help"))));
        let chosen = panel.clone();
        let done = block2::RcBlock::new(move |answer: NSModalResponse| {
            if answer != NSModalResponseOK {
                return;
            }
            let Some(path) = chosen.URL().and_then(|u| u.path()) else { return };
            let path = std::path::PathBuf::from(path.to_string());
            // Reading takes a while where the folder is on another machine.
            std::thread::spawn(move || {
                let found = raycast::import(&path);
                app::later(0, move |a| a.with_settings(|s| s.assist.import(a, found)));
            });
        });
        panel.beginSheetModalForWindow_completionHandler(&window, &done);
    }

    fn import(&mut self, a: &App, found: Result<Import, Failed>) {
        let Some(window) = self.detail.scroll.window() else { return };
        let cfg = a.cfg.borrow();
        let text = match found {
            Err(Failed::Nothing) => cfg.t("assist_import_none"),
            Err(Failed::Unreadable(e)) => format!("{}\n{e}", cfg.t("assist_import_none")),
            Ok(found) => self.take_over(&cfg, found),
        };
        ui::sheet(&window, &cfg.t("assist_import"), &text, &[&cfg.t("ok")], || {});
    }

    /// Adds what is new to the table, unsaved, and tells what became of it all.
    pub fn take_over(&mut self, cfg: &Config, found: Import) -> String {
        self.table.end_editing();
        let mut modes = self.value()["modes"].as_array().cloned().unwrap_or_default();
        let (before, all) = (modes.len(), found.rows.len());
        let added = raycast::add_new(&mut modes, found.rows);
        let mut shown = self.table.rows();
        for m in &modes[before..] {
            let (words, row) = row(m);
            shown.push(cells(cfg, &words, &row));
            self.rows.push(row);
        }
        self.table.set_rows(shown);
        self.show(None);
        if added > 0 {
            self.table.select(before);
            self.show(Some(before));
        }
        let count = |key: &str, n: usize| cfg.tr(key, &[("count", &n.to_string())]);
        let mut lines = vec![count("assist_imported", added)];
        if added < all {
            lines.push(count("assist_import_same", all - added));
        }
        if !found.unsupported.is_empty() {
            const MOST: usize = 15;
            let mut names = found.unsupported.iter().take(MOST).cloned().collect::<Vec<_>>();
            if found.unsupported.len() > MOST {
                names.push(format!("... (+{})", found.unsupported.len() - MOST));
            }
            lines.push(cfg.tr("assist_import_not", &[("names", &names.join("、"))]));
        }
        lines.join("\n\n")
    }

    pub fn value(&mut self) -> Value {
        self.keep();
        let words = self.table.rows();
        let modes: Vec<Value> = self
            .rows
            .iter()
            .zip(&words)
            .map(|(row, cells)| {
                let words: Vec<&str> = cells[0]
                    .split(['、', ',', '，', '\n'])
                    .map(str::trim)
                    .filter(|w| !w.is_empty())
                    .collect();
                let mut v = row.saved.clone();
                if !v.is_object() {
                    return v;
                }
                v["words"] = json!(words);
                if let Some(f) = field(&row.kind) {
                    v["kind"] = json!(row.kind);
                    v[f] = json!(row.content);
                    if row.confirm || v["confirm"].is_boolean() {
                        v["confirm"] = json!(row.confirm);
                    }
                }
                v
            })
            .collect();
        json!({
            "enabled": self.enabled.state() == NSControlStateValueOn,
            "key": HoldKey::ASSIST[self.key.index()].id(),
            "free_ai": self.free.state() == NSControlStateValueOn,
            "modes": modes,
        })
    }
}

/// What the user should know about the rows just saved.
pub fn warning(cfg: &Config) -> Option<String> {
    if !cfg.assist_enabled() {
        return None;
    }
    if cfg.assist_key_taken() {
        return Some(cfg.t("assist_same_key"));
    }
    let assist: Assist = cfg.assist();
    assist.problem().map(|(key, name)| cfg.tr(key, &[("name", &name)]))
}

/// A first suggestion for the phrases: the name shown in Finder and, where it
/// differs, the name of the file. "ターミナル、Terminal", for instance.
fn words_for(path: &NSString, kind: &str) -> String {
    let name = |s: &str| {
        let s = s.strip_suffix(".app").unwrap_or(s);
        // File names can hold "ダ" as "タ" and a separate mark.
        let s = NSString::from_str(s).precomposedStringWithCanonicalMapping().to_string();
        s.replace(['、', ',', '，'], " ").trim().to_string()
    };
    let text = path.to_string();
    let file = Path::new(&text).file_stem().and_then(|f| f.to_str()).unwrap_or("");
    let file = name(file);
    if kind != "app" {
        return file;
    }
    let shown = name(&NSFileManager::defaultManager().displayNameAtPath(path).to_string());
    if shown.is_empty() || shown == file {
        file
    } else {
        format!("{shown}、{file}")
    }
}

#[cfg(feature = "snapshot")]
impl AssistTab {
    /// Fills in rows, so that the test pictures show the tab in use.
    pub fn example(&mut self, a: &App) {
        let path = "/System/Applications/Utilities/Terminal.app";
        let words = words_for(&NSString::from_str(path), "app");
        self.add_row(a, "app", &words, path.to_string());
        self.add_row(a, "script", "日報", "/Users/me/bin/nippo.sh".to_string());
        let map = "https://www.google.com/maps/search/{argument name=\"場所\"}".to_string();
        self.add_row(a, "link", "地図", map);
        let clip = "raycast://extensions/raycast/clipboard-history/clipboard-history";
        self.add_row(a, "raycast", "コピーの履歴", clip.to_string());
        let prompt = a.t("assist_example_prompt");
        self.add_row(a, "ai", &a.t("assist_example_words"), prompt);
        self.enabled.setState(NSControlStateValueOn);
    }
}
