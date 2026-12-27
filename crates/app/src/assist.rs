//! Carries out requests made in assist mode. Runs on a background thread, so
//! nothing here holds up the screen.
//!
//! [`request`] decides who answers (a registered phrase, an app's name, or the
//! AI). `perform` is the one place where the tools in `voice_in_core::tools` do
//! something, and [`carry_out`] the one for what the user registered.

use crate::app;
use crate::log::{info, warning};
use crate::target;
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSFileManager, NSString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use voice_in_core::assist::{names, on_one_line, write, written, Action, Assist, Mode, Plan};
use voice_in_core::i18n::t;
use voice_in_core::links::{self, Target};
use voice_in_core::lock;
use voice_in_core::providers::http::Http;
use voice_in_core::providers::Job;
use voice_in_core::script::{self, output_of, succeeds, Ended, Refused};
use voice_in_core::session::{Transcript, Use};
use voice_in_core::tools::{
    check, declarations, instructions, is_document, is_users_file, pick_app, Call, FileSearch,
    Source, Volume, LONGEST_TEXT, MOST_CALLS,
};

/// A script that ends sooner than this is reported once, with its result.
const QUICK: Duration = Duration::from_millis(400);
/// How many files a menu offers.
const MOST_FILES: usize = 12;

/// What a tool came to.
enum Done {
    /// To be told to the user.
    Said(String),
    /// To be typed.
    Text(Transcript),
}

struct Helper<'a> {
    assist: &'a Assist,
    job: &'a Job,
    http: &'a Http,
    /// The app in front when the key went down.
    target: Option<i32>,
}

/// Does what was asked for, and returns the text to type or what to tell.
pub fn request(
    assist: &Assist,
    job: &Job,
    http: &Http,
    heard: &str,
    target: Option<i32>,
) -> Result<Transcript, String> {
    let h = Helper { assist, job, http, target };
    let short: String = heard.trim().chars().take(40).collect();
    match assist.plan(heard) {
        Plan::Run(mode, words) if mode.confirm => Ok(said(h.confirm(mode, words))),
        Plan::Run(mode, words) => carry_out(mode, words.as_deref(), &job.lang).map(said),
        Plan::Write { instruction, text } => write(job, http, instruction, &text),
        Plan::Twice => Err(h.say("assist_twice", &[("heard", &short)])),
        Plan::Nothing => Err(h.say("assist_nothing", &[])),
        Plan::Ask { name, near } => {
            // Much faster than asking, and it works without the internet.
            if let Some(path) = name.and_then(|n| app_called(&n, true)) {
                info!("an app by its name");
                return h.open_app(&path).map(|n| said(h.say("assist_opened", &[("names", &n)])));
            }
            if assist.free && job.ai.is_some() {
                return h.ask(heard);
            }
            Err(match near {
                Some(m) => h.say("assist_near", &[("heard", &short), ("name", m.name())]),
                None if assist.free && job.ai.is_none() => h.say("assist_local", &[]),
                None => h.say("assist_unknown", &[("heard", &short)]),
            })
        }
    }
}

fn said(text: String) -> Transcript {
    Transcript { text, note: None, used_for: Use::Told }
}

impl Helper<'_> {
    fn say(&self, key: &str, args: &[(&str, &str)]) -> String {
        t(&self.job.lang, key, args)
    }

    /// Offers to do it, and returns what to tell meanwhile.
    fn confirm(&self, mode: &Mode, words: Option<String>) -> String {
        let text = confirm_text(&self.job.lang, mode, words.as_deref());
        let mode = mode.clone();
        app::later(0, move |a| a.offer_run(mode, words));
        text
    }

    /// Has the AI choose the tools and uses them.
    fn ask(&self, heard: &str) -> Result<Transcript, String> {
        let names = names(self.assist, heard);
        let mut text = heard.trim().to_string();
        let mut told: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut typed: Option<Transcript> = None;
        // More than one round only for a model that chooses one tool at a time.
        for _ in 0..3 {
            let choice = self.job.act(self.http, &instructions(), &text, declarations(&names));
            let choice = match choice {
                Ok(c) => c,
                Err(e) => {
                    failed.push(e);
                    break;
                }
            };
            if choice.calls.is_empty() {
                failed.push(self.say("assist_odd", &[]));
            }
            for (name, args) in choice.calls.iter().take(MOST_CALLS) {
                let Some(call) = check(name, args) else {
                    warning!("the AI chose something that cannot be done");
                    failed.push(self.say("assist_odd", &[]));
                    continue;
                };
                match self.perform(call) {
                    Ok(Done::Said(s)) => told.push(s),
                    Ok(Done::Text(t)) => match &mut typed {
                        Some(first) => first.text = format!("{}\n\n{}", first.text, t.text),
                        None => typed = Some(t),
                    },
                    Err(e) => failed.push(e),
                }
            }
            told.extend(choice.note);
            match choice.rest {
                Some(rest) if rest != text => text = rest,
                _ => break,
            }
        }
        failed.dedup();
        let worked = !told.is_empty();
        told.append(&mut failed);
        let all = told.join("\n");
        match typed {
            Some(t) if all.is_empty() => Ok(t),
            // Something else may be in front now. Whether the text belongs
            // there or where the user was is for the user to say.
            Some(t) if worked => {
                let note = format!("{all}\n{}", self.say("assist_copied", &[]));
                Ok(Transcript { note: Some(note), used_for: Use::Copied, ..t })
            }
            Some(t) => Ok(Transcript { note: Some(all), ..t }),
            None if worked => Ok(said(all)),
            None => Err(all),
        }
    }

    fn perform(&self, call: Call) -> Result<Done, String> {
        let opened = |names: &str| self.say("assist_opened", &[("names", names)]);
        let open = |what: &str| open(&[what]).map_err(|e| e.to_string());
        Ok(Done::Said(match call {
            Call::OpenApps(names) => {
                info!("tool: apps");
                let (mut done, mut lines) = (Vec::new(), Vec::new());
                for name in &names {
                    let result = app_called(name, false)
                        .ok_or_else(|| self.say("assist_no_app", &[("name", name)]))
                        .and_then(|path| self.open_app(&path));
                    match result {
                        Ok(name) => done.push(name),
                        Err(e) => lines.push(e),
                    }
                }
                if done.is_empty() {
                    return Err(lines.join("\n"));
                }
                lines.insert(0, opened(&done.join("、")));
                lines.join("\n")
            }
            Call::OpenWebsite { url, host } => {
                info!("tool: website");
                open(&url)?;
                opened(&host)
            }
            Call::SearchWeb { url, query } => {
                info!("tool: web search");
                open(&url)?;
                self.say("assist_searched", &[("query", &query)])
            }
            Call::FindFiles(search) => {
                info!("tool: files");
                self.find_files(search)?
            }
            Call::OpenFolder(folder) => {
                info!("tool: folder");
                let path = folder.path(&home());
                open(&path.to_string_lossy())?;
                opened(&shown_name(&path))
            }
            Call::WriteText(text) => {
                info!("tool: write");
                let t = Transcript { text, ..Default::default() };
                return written(self.job, t).map(Done::Text);
            }
            Call::UseText { source, instruction, show } => {
                info!("tool: use text");
                let t = write(self.job, self.http, &instruction, &self.text_from(source)?)?;
                if !show {
                    return Ok(Done::Text(t));
                }
                t.text
            }
            Call::ComposeEmail(address) => {
                info!("tool: email draft");
                open(&address)?;
                self.say("assist_draft", &[])
            }
            Call::SetVolume(v) => {
                info!("tool: volume");
                let line = match v {
                    Volume::To(n) => format!("set volume output volume {n}"),
                    Volume::By(n) => format!(
                        "set volume output volume ((output volume of (get volume settings)) + ({n}))"
                    ),
                    Volume::Muted(m) => format!("set volume output muted {m}"),
                };
                output_of("/usr/bin/osascript", &["-e", &line], Duration::from_secs(5))
                    .ok_or_else(|| self.say("assist_odd", &[]))?;
                self.say("assist_volume", &[])
            }
            Call::RunRegistered { name, words } => {
                info!("tool: something registered");
                let is_it = |m: &&Mode| !matches!(m.action, Action::Ai(_)) && m.name() == name;
                let mut hits = self.assist.modes.iter().filter(is_it);
                let (Some(mode), None) = (hits.next(), hits.next()) else {
                    return Err(self.say("assist_odd", &[]));
                };
                if mode.is_harmless() {
                    return carry_out(mode, words.as_deref(), &self.job.lang).map(Done::Said);
                }
                self.confirm(mode, words)
            }
            Call::Answer(text) => text,
            Call::Cannot(reason) => {
                return Err(self.say("assist_cannot", &[("reason", &reason)]));
            }
        }))
    }

    /// Returns the name to show.
    fn open_app(&self, path: &Path) -> Result<String, String> {
        let name = shown_name(path);
        match open(&[&path.to_string_lossy()]) {
            Ok(()) => Ok(name),
            Err(e) => Err(self.say("assist_failed", &[("name", &name), ("error", &e)])),
        }
    }

    fn find_files(&self, search: FileSearch) -> Result<String, String> {
        let mut files = find(&search);
        match files.len() {
            0 => Err(self.say("assist_no_files", &[])),
            1 => show_file(&files.remove(0), search.open, &self.job.lang),
            n => {
                let more = (n > MOST_FILES).then(|| search.for_finder());
                files.truncate(MOST_FILES);
                app::later(0, move |a| a.offer_files(files, n, search.open, more));
                Ok(self.say("assist_many_files", &[("count", &n.to_string())]))
            }
        }
    }

    fn text_from(&self, source: Source) -> Result<String, String> {
        let (text, missing) = match source {
            Source::Selection => {
                (self.target.and_then(target::selected_text), "assist_no_selection")
            }
            // Since macOS 26 the system may ask the user first, hence the wait.
            Source::Clipboard => (
                output_of("/usr/bin/pbpaste", &["-Prefer", "txt"], Duration::from_secs(30))
                    .map(|b| String::from_utf8_lossy(&b).into_owned()),
                "assist_no_copy",
            ),
        };
        let text = text.filter(|t| !t.trim().is_empty()).ok_or_else(|| self.say(missing, &[]))?;
        if text.chars().count() > LONGEST_TEXT {
            return Err(self.say("assist_too_long", &[("count", &LONGEST_TEXT.to_string())]));
        }
        Ok(text)
    }
}

/// Hands something to the system's `open`. Each argument is a path starting
/// with a slash, a checked address, `-a` or `-R`.
fn open(what: &[&str]) -> Result<(), String> {
    // It waits for the app to answer, and an app that hangs never does.
    succeeds("/usr/bin/open", what, Duration::from_secs(15))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").unwrap_or_default().into()
}

/// The name Finder shows, in the user's language.
fn shown_name(path: &Path) -> String {
    let name = autoreleasepool(|_| {
        let path = NSString::from_str(&path.to_string_lossy());
        NSFileManager::defaultManager().displayNameAtPath(&path).to_string()
    });
    name.strip_suffix(".app").map(str::to_string).unwrap_or(name)
}

// ---- Apps -----------------------------------------------------------------

fn app_called(name: &str, exact: bool) -> Option<PathBuf> {
    let paths = installed_apps();
    let names: Vec<Vec<String>> = paths
        .iter()
        .map(|p| {
            let file = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            vec![shown_name(p), file]
        })
        .collect();
    // "Slackのアプリ", in the form requests are compared in.
    let bare =
        ["のあぷり", "あぷり", "のアプリ", "アプリ"].iter().find_map(|e| name.strip_suffix(e));
    [Some(name), bare]
        .into_iter()
        .flatten()
        .find_map(|n| pick_app(n, &names, exact))
        .map(|i| paths[i].clone())
}

fn installed_apps() -> Vec<PathBuf> {
    let own = home().join("Applications");
    let folders = [
        Path::new("/Applications"),
        &own,
        Path::new("/System/Applications"),
        Path::new("/System/Cryptexes/App/System/Applications"),
        Path::new("/System/Library/CoreServices/Applications"),
    ];
    let mut apps = vec![PathBuf::from("/System/Library/CoreServices/Finder.app")];
    for folder in folders {
        add_apps(folder, true, &mut apps);
    }
    apps
}

fn add_apps(folder: &Path, deeper: bool, apps: &mut Vec<PathBuf>) {
    for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()) {
        match path.extension() {
            Some(e) if e == "app" => apps.push(path),
            None if deeper && path.is_dir() => add_apps(&path, false, apps),
            _ => {}
        }
    }
}

// ---- Files ----------------------------------------------------------------

/// The user's files that fit, the last changed first.
fn find(search: &FileSearch) -> Vec<PathBuf> {
    let home = home();
    for query in search.queries() {
        let args = ["-0", "-onlyin", &home.to_string_lossy(), &query];
        let Some(out) = output_of("/usr/bin/mdfind", &args, Duration::from_secs(8)) else {
            warning!("the file search did not finish");
            continue;
        };
        let text = String::from_utf8_lossy(&out);
        let mut files: Vec<(SystemTime, PathBuf)> = text
            .split('\0')
            .map(PathBuf::from)
            .filter(|p| is_users_file(p, &home))
            .filter_map(|p| Some((p.symlink_metadata().ok()?.modified().ok()?, p)))
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        if !files.is_empty() {
            return files.into_iter().map(|f| f.1).collect();
        }
    }
    Vec::new()
}

/// Opens a document or folder. Anything that could run is only shown.
pub fn show_file(path: &Path, open_it: bool, lang: &str) -> Result<String, String> {
    let name = shown_name(path);
    let real = path.canonicalize().unwrap_or_default();
    let opens = (is_document(&real) || is_folder(&real)) && !names_its_opener(&real);
    let (result, key) = if open_it && opens {
        (open(&[&real.to_string_lossy()]), "assist_opened")
    } else {
        (open(&["-R", &path.to_string_lossy()]), "assist_shown")
    };
    match result {
        Ok(()) => Ok(t(lang, key, &[("names", &name)])),
        Err(e) => Err(t(lang, "assist_failed", &[("name", &name), ("error", &e)])),
    }
}

/// Whether it is a plain folder. One with a dot in its name can also be an app
/// or another package, which only the system can tell.
fn is_folder(path: &Path) -> bool {
    path.is_dir() && !path.join("Contents").exists() && {
        let path = NSString::from_str(&path.to_string_lossy());
        autoreleasepool(|_| !NSWorkspace::sharedWorkspace().isFilePackageAtPath(&path))
    }
}

/// Whether the file could start as a program under a harmless name: it may be
/// run, and it carries a note saying which app is to open it, such as Terminal.
fn names_its_opener(path: &Path) -> bool {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    let runs = path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    let Ok(file) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return true };
    let note = c"com.apple.LaunchServices.OpenWith";
    // SAFETY: both strings end in a null byte, and only the size is asked for.
    let size =
        unsafe { libc::getxattr(file.as_ptr(), note.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
    runs && size >= 0
}

// ---- What the user registered ---------------------------------------------

/// The question before something registered is done.
pub fn confirm_text(lang: &str, mode: &Mode, words: Option<&str>) -> String {
    let takes =
        |m: &Mode| matches!(&m.action, Action::Link { link: Some(l), .. } if l.takes_words());
    let name = ("name", mode.name());
    match words.filter(|_| takes(mode)) {
        Some(w) => {
            let w: String = on_one_line(w).chars().take(60).collect();
            t(lang, "assist_confirm_words", &[name, ("words", &w)])
        }
        None => t(lang, "assist_confirm", &[name]),
    }
}

struct Running {
    name: String,
    path: PathBuf,
    group: i32,
    stopped: bool,
}

static RUNNING: Mutex<Vec<Running>> = Mutex::new(Vec::new());

/// `(process group, name)` of every script that has not ended yet.
pub fn running() -> Vec<(i32, String)> {
    lock(&RUNNING).iter().map(|r| (r.group, r.name.clone())).collect()
}

pub fn stop(group: i32) {
    if let Some(r) = lock(&RUNNING).iter_mut().find(|r| r.group == group) {
        r.stopped = true;
        script::stop(group);
    }
}

/// Opens the app or the link or runs the script, and says what was done or why
/// not. Only a link takes `words`.
pub fn carry_out(mode: &Mode, words: Option<&str>, lang: &str) -> Result<String, String> {
    let name = mode.name();
    let say = |key: &str| t(lang, key, &[("name", name)]);
    let failed = |e: &str| t(lang, "assist_failed", &[("name", name), ("error", e)]);
    match &mode.action {
        Action::App(path) => {
            let is_app = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
            if !is_app || !path.is_absolute() || !path.is_dir() {
                return Err(say("assist_missing"));
            }
            open(&[&path.to_string_lossy()]).map_err(|e| failed(&e))?;
            info!("opened a registered app");
            Ok(say("assist_ran_app"))
        }
        Action::Link { link: None, .. } => Err(say("assist_warn_link")),
        Action::Link { link: Some(link), open_with } => {
            let target = link.fill(words, &home()).map_err(|e| match e {
                links::Refused::NeedsWords => say("assist_needs_words"),
                links::Refused::BadWords => say("assist_bad_words"),
                links::Refused::Placeholder | links::Refused::NotALink => say("assist_warn_link"),
            })?;
            open_link(&target, open_with.as_deref(), lang, name)
        }
        Action::Script { path, folder } => {
            if lock(&RUNNING).iter().any(|r| r.path == *path) {
                return Err(say("assist_still_running"));
            }
            let folder = folder.as_deref().map(|f| match f.strip_prefix("~/") {
                Some(rest) => home().join(rest),
                None if f == "~" => home(),
                None => f.into(),
            });
            let script = script::start(path, folder.as_deref()).map_err(|e| match e {
                Refused::Missing => say("assist_missing"),
                Refused::NotExecutable => say("assist_not_executable"),
                Refused::Other(e) => failed(&e.to_string()),
            })?;
            info!("started a script");
            match watch(script, name, path) {
                Some((ended, stopped)) => {
                    let text = tell(lang, name, &ended, stopped);
                    if ended.ok || stopped {
                        Ok(text)
                    } else {
                        Err(text)
                    }
                }
                None => Ok(say("assist_ran_script")),
            }
        }
        // Written by the AI, not carried out here.
        Action::Ai(_) => Err(say("assist_odd")),
    }
}

fn open_link(
    target: &Target,
    open_with: Option<&str>,
    lang: &str,
    name: &str,
) -> Result<String, String> {
    let say = |key: &str| t(lang, key, &[("name", name)]);
    let failed = |e: String| t(lang, "assist_failed", &[("name", name), ("error", &e)]);
    info!("opening a registered link");
    let what = match target {
        Target::Raycast(url) => {
            // Fails when no app knows the address.
            open(&[url]).map_err(|_| say("assist_no_raycast"))?;
            return Ok(say("assist_ran_raycast"));
        }
        Target::Web(url) | Target::App(url) => url.clone(),
        Target::File(path) if path.exists() => path.to_string_lossy().into_owned(),
        Target::File(_) => return Err(say("assist_missing")),
    };
    let app = open_with.map(|a| (a, app_called(a, false)));
    if let Some((_, Some(app))) = &app {
        open(&["-a", &app.to_string_lossy(), &what]).map_err(failed)?;
        return Ok(say("assist_ran_link"));
    }
    let done = match target {
        // An app is registered in order to start it.
        Target::File(path) if !path.extension().is_some_and(|e| e == "app") => {
            show_file(path, true, lang)?
        }
        _ => {
            open(&[&what]).map_err(failed)?;
            say("assist_ran_link")
        }
    };
    Ok(match app {
        Some((app, _)) => format!("{done}\n{}", t(lang, "assist_no_open_with", &[("app", app)])),
        None => done,
    })
}

/// Follows a script to its end. The result comes back from here when it is a
/// quick one, and is shown later when not.
fn watch(script: script::Script, name: &str, path: &Path) -> Option<(Ended, bool)> {
    let group = script.group();
    lock(&RUNNING).push(Running {
        name: name.to_string(),
        path: path.to_path_buf(),
        group,
        stopped: false,
    });
    let (tx, rx) = sync_channel(0);
    let name = name.to_string();
    std::thread::spawn(move || {
        let ended = script.wait();
        let stopped = {
            let mut all = lock(&RUNNING);
            let at = all.iter().position(|r| r.group == group);
            at.is_some_and(|i| all.remove(i).stopped)
        };
        info!("the script ended: {:?}", ended.code);
        // Fails when nobody is waiting any more.
        if let Err(e) = tx.send((ended, stopped)) {
            let (ended, stopped) = e.0;
            app::later(50, move |a| {
                let lang = a.cfg.borrow().language();
                let text = tell(&lang, &name, &ended, stopped);
                a.report(if ended.ok || stopped { Ok(text) } else { Err(text) }, false);
            });
        }
    });
    rx.recv_timeout(QUICK).ok()
}

fn tell(lang: &str, name: &str, ended: &Ended, stopped: bool) -> String {
    let say = |key: &str, code: &str| t(lang, key, &[("name", name), ("code", code)]);
    if stopped {
        return say("assist_script_stopped", "");
    }
    let text = match ended.code {
        _ if ended.ok => say("assist_script_ok", ""),
        Some(c) => say("assist_script_failed", &c.to_string()),
        None => say("assist_script_ended", ""),
    };
    if ended.last_line.is_empty() {
        text
    } else {
        format!("{text}\n{}", ended.last_line)
    }
}
