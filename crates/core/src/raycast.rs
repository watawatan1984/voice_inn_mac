//! Takes over what the user has set up in Raycast, by the ways Raycast itself
//! offers: the file its "Export Quicklinks" command writes, and the folder with
//! the user's Script Commands. Raycast's own database is encrypted and is left
//! alone.

use crate::links::{Link, Refused};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const MOST: usize = 1000;
const LARGEST_FILE: u64 = 10_000_000;

/// What was found, as rows for the settings, and what was not taken over.
#[derive(Debug, Default, PartialEq)]
pub struct Import {
    pub rows: Vec<Value>,
    /// Names of what uses blanks that only Raycast can fill, or needs more than
    /// one thing said.
    pub unsupported: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Failed {
    Unreadable(String),
    /// Read, but there is nothing of the kind in it.
    Nothing,
}

/// Reads a quicklinks file or a folder of scripts, whichever `path` is.
pub fn import(path: &Path) -> Result<Import, Failed> {
    let unreadable = |e: std::io::Error| Failed::Unreadable(e.to_string());
    let about = fs::metadata(path).map_err(unreadable)?;
    let found = if about.is_dir() {
        scripts(path)
    } else {
        if about.len() > LARGEST_FILE {
            return Err(Failed::Nothing);
        }
        quicklinks(&fs::read(path).map_err(unreadable)?)?
    };
    if found == Import::default() {
        return Err(Failed::Nothing);
    }
    Ok(found)
}

/// Phrases are separated by commas in the settings, so a name has none.
fn name(s: &str) -> String {
    let s: String = s.chars().map(|c| if "、,，".contains(c) { ' ' } else { c }).collect();
    let s: String = s.chars().filter(|c| !c.is_control()).take(100).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The manual describes the file for "Import Quicklinks": a list of objects
/// with `name`, `link` and perhaps `openWith`.
fn quicklinks(bytes: &[u8]) -> Result<Import, Failed> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let v: Value = serde_json::from_slice(bytes).map_err(|_| Failed::Nothing)?;
    let list = v.as_array().or_else(|| v["quicklinks"].as_array()).ok_or(Failed::Nothing)?;
    let mut out = Import::default();
    for q in list.iter().take(MOST) {
        let text = |k: &str| q[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let (Some(title), Some(link)) =
            (text("name").or(text("title")), text("link").or(text("url")))
        else {
            continue;
        };
        let title = name(title);
        match Link::parse(link) {
            Ok(l) => {
                let kind = if l.is_raycast() { "raycast" } else { "link" };
                let mut row = json!({"words": [title], "kind": kind, "link": link});
                if let Some(app) = text("openWith") {
                    row["open_with"] = json!(app);
                }
                out.rows.push(row);
            }
            Err(Refused::Placeholder) => out.unsupported.push(title),
            Err(_) => out.unsupported.push(title),
        }
    }
    Ok(out)
}

fn scripts(folder: &Path) -> Import {
    let mut files = Vec::new();
    collect(folder, 3, &mut files);
    files.sort();
    let mut out = Import::default();
    for f in files {
        let Some(c) = head(&f).and_then(|h| script_command(&h)) else { continue };
        if c.needs_words {
            out.unsupported.push(c.title);
            continue;
        }
        let mut row = json!({"words": [c.title], "kind": "script", "path": f.to_string_lossy()});
        if c.needs_confirmation {
            row["confirm"] = json!(true);
        }
        if let Some(d) = c.folder {
            row["folder"] = json!(d);
        }
        out.rows.push(row);
    }
    out
}

fn collect(folder: &Path, deeper: usize, files: &mut Vec<PathBuf>) {
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let hidden = e.file_name().to_string_lossy().starts_with('.');
        // Links are not followed into folders, so there is no going in circles.
        let Ok(kind) = e.file_type() else { continue };
        if hidden || files.len() >= MOST {
            continue;
        }
        if kind.is_dir() && deeper > 0 {
            collect(&e.path(), deeper - 1, files);
        } else if e.path().is_file() && !e.file_name().to_string_lossy().contains(".template.") {
            files.push(e.path());
        }
    }
}

/// The part of a file that holds what Raycast reads.
fn head(file: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(file).ok()?.take(16 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, PartialEq)]
struct ScriptCommand {
    title: String,
    needs_confirmation: bool,
    /// It takes arguments that may not be left out.
    needs_words: bool,
    folder: Option<String>,
}

/// Reads the `# @raycast.title ...` lines, if this is a Script Command.
fn script_command(text: &str) -> Option<ScriptCommand> {
    let fields: Vec<(&str, &str)> = text
        .lines()
        .take(200)
        .filter_map(|l| {
            let (comment, rest) = l.split_once("@raycast.")?;
            comment.chars().all(|c| "#/-*;\" \t".contains(c)).then_some(())?;
            let (key, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            Some((key, value.trim()))
        })
        .collect();
    let get = |k: &str| fields.iter().find(|f| f.0 == k).map(|f| f.1).filter(|v| !v.is_empty());
    get("schemaVersion")?;
    let title = name(get("title")?);
    if title.is_empty() || get("platform").is_some_and(|p| !p.eq_ignore_ascii_case("macos")) {
        return None;
    }
    let needs_words = fields.iter().filter(|f| f.0.starts_with("argument")).any(|f| {
        let v: Value = serde_json::from_str(f.1).unwrap_or_default();
        v["optional"].as_bool() != Some(true)
    });
    Some(ScriptCommand {
        title,
        needs_confirmation: get("needsConfirmation")
            .is_some_and(|v| v.eq_ignore_ascii_case("true")),
        needs_words,
        folder: get("currentDirectoryPath").map(str::to_string),
    })
}

/// Adds what is new to the registered rows and leaves out what is there
/// already: the same link or file, or a phrase that is taken. Returns how many
/// were added.
pub fn add_new(rows: &mut Vec<Value>, found: Vec<Value>) -> usize {
    use crate::assist::plain;
    let content = |v: &Value| -> Option<String> {
        Some(v["link"].as_str().or(v["path"].as_str())?.to_string())
    };
    let phrases = |v: &Value| -> Vec<Vec<char>> {
        let words = v["words"].as_array().into_iter().flatten();
        words.filter_map(Value::as_str).map(plain).collect()
    };
    let mut there: Vec<String> = rows.iter().filter_map(content).collect();
    let mut taken: Vec<Vec<char>> = rows.iter().flat_map(phrases).collect();
    let before = rows.len();
    for row in found {
        let (Some(c), new) = (content(&row), phrases(&row)) else { continue };
        if there.contains(&c) || new.iter().any(|p| p.len() < 2 || taken.contains(p)) {
            continue;
        }
        there.push(c);
        taken.extend(new);
        rows.push(row);
    }
    rows.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::temp_dir;

    #[test]
    fn takes_over_exported_quicklinks() {
        let f = temp_dir("ql").join("Quicklinks.json");
        let list = json!([
            {"name": "DuckDuckGo", "link": "https://duckduckgo.com/?q={argument}", "iconName": "x"},
            {"name": "仕事、資料", "link": "~/Documents/仕事", "openWith": "Finder"},
            {"name": "Schedule", "link": "raycast://extensions/raycast/calendar/my-schedule"},
            {"name": "Translate", "link": "https://a.b/?t={clipboard}"},
            {"name": "Odd", "link": "javascript:alert(1)"},
            {"link": "https://no.name"}, 3
        ]);
        fs::write(&f, list.to_string()).unwrap();
        let i = import(&f).unwrap();
        assert_eq!(i.rows.len(), 3);
        assert_eq!(i.rows[0]["kind"], "link");
        assert_eq!(i.rows[1]["words"], json!(["仕事 資料"]));
        assert_eq!(i.rows[1]["open_with"], "Finder");
        assert_eq!(i.rows[2]["kind"], "raycast");
        assert_eq!(i.unsupported, ["Translate", "Odd"]);
        for bad in ["", "{", "{}", "[]", "[1]", "3"] {
            fs::write(&f, bad).unwrap();
            assert_eq!(import(&f), Err(Failed::Nothing), "{bad}");
        }
        assert!(matches!(import(&f.with_extension("gone")), Err(Failed::Unreadable(_))));
    }

    #[test]
    fn takes_over_script_commands() {
        let d = temp_dir("sc");
        let put = |name: &str, text: &str| {
            let p = d.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        let meta = |more: &str| {
            format!("#!/bin/bash\n\n# Required parameters:\n# @raycast.schemaVersion 1\n# @raycast.mode silent\n{more}\necho hi\n")
        };
        put("a.sh", &meta("# @raycast.title 日報を作る\n# @raycast.icon 📝"));
        put("sub/b.js", "#!/usr/bin/env node\n// @raycast.schemaVersion 1\n// @raycast.title Clean, up\n// @raycast.mode compact\n// @raycast.needsConfirmation true\n// @raycast.currentDirectoryPath ~/work\n");
        put("c.sh", &meta("# @raycast.title Search\n# @raycast.argument1 { \"type\": \"text\", \"placeholder\": \"q\" }"));
        put("d.sh", &meta("# @raycast.title Maybe\n# @raycast.argument1 { \"type\": \"text\", \"optional\": true }"));
        put("e.template.sh", &meta("# @raycast.title Template"));
        put("f.ps1", &meta("# @raycast.title Win\n# @raycast.platform windows"));
        put("g.sh", "#!/bin/bash\necho '@raycast.title no'\n");
        put(".git/h.sh", &meta("# @raycast.title Hidden"));
        std::os::unix::fs::symlink(&d, d.join("loop")).unwrap();
        let i = import(&d).unwrap();
        let titles: Vec<&str> = i.rows.iter().map(|r| r["words"][0].as_str().unwrap()).collect();
        assert_eq!(titles, ["日報を作る", "Maybe", "Clean up"]);
        assert_eq!(i.unsupported, ["Search"]);
        assert_eq!((&i.rows[2]["confirm"], &i.rows[2]["folder"]), (&json!(true), &json!("~/work")));
        assert!(i.rows[0]["confirm"].is_null());
        assert_eq!(import(&temp_dir("sc-empty")), Err(Failed::Nothing));
    }

    #[test]
    fn adds_only_what_is_new() {
        let row = |w: &str, l: &str| json!({"words": [w], "kind": "link", "link": l});
        let mut rows = vec![row("GitHub", "https://github.com")];
        let found = vec![
            row("GitHub 2", "https://github.com"),
            row("ギットハブ", "https://github.com/x"),
            row("ｇｉｔｈｕｂ", "https://github.com/y"),
            row("x", "https://x.com"),
            row("ギットハブ", "https://github.com/z"),
        ];
        assert_eq!(add_new(&mut rows, found.clone()), 1);
        assert_eq!(add_new(&mut rows, found), 0);
        assert_eq!(rows.len(), 2);
    }
}
