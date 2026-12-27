//! Ties everything together. Lives on the main thread for the whole run.

use crate::download::Download;
use crate::history::HistoryWindow;
use crate::hotkey::{self, Hotkey};
use crate::hud::Hud;
use crate::log::{info, warning};
use crate::menu::{self, Command, MenuTarget, Tray};
use crate::overlay::Overlay;
use crate::permissions::PermissionsWindow;
use crate::recorder::{Input, Recorder};
use crate::settings::SettingsWindow;
use crate::target::{self, Target};
use crate::ui::{once, Ticker};
use crate::wizard::Wizard;
use crate::{ai_form, assist, overlay, perm, recorder};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSMenu, NSWorkspace};
use objc2_core_graphics::CGEventFlags;
use objc2_foundation::{NSPoint, NSString};
use serde_json::json;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use voice_in_core::assist::{clean, on_one_line, Mode};
use voice_in_core::audio::{Recording, SilenceRule};
use voice_in_core::config::{Ai, Config, HoldKey, InputDevice, Speech};
use voice_in_core::context::{self, Window};
use voice_in_core::providers::http::Http;
use voice_in_core::providers::local::LocalRun;
use voice_in_core::providers::Job;
use voice_in_core::session::{Host, Session, Status, Timer, Transcript, Use};
use voice_in_core::{history, lock};

thread_local! {
    static APP: OnceCell<&'static App> = const { OnceCell::new() };
}

/// Runs `f` with the app. Does nothing before start-up or off the main thread.
pub fn with(f: impl FnOnce(&'static App)) {
    if let Some(a) = APP.with(|a| a.get().copied()) {
        f(a);
    }
}

/// Runs `f` on the main thread after a delay. Callable from any thread.
pub fn later(ms: u64, f: impl FnOnce(&'static App) + Send + 'static) {
    let queue = DispatchQueue::main();
    if ms == 0 {
        return queue.exec_async(move || with(f));
    }
    if let Ok(when) = DispatchTime::try_from(Duration::from_millis(ms)) {
        let _ = queue.after(when, move || with(f));
    }
}

/// What a recording is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Dictate,
    Assist,
}

/// What a menu to choose from is about.
enum Offer {
    Files {
        files: Vec<PathBuf>,
        open: bool,
        /// For Finder's own search, when there are more than the menu shows.
        more: Option<String>,
    },
    /// Something registered, with what goes into its blank.
    Run(Mode, Option<String>),
}

/// More than any menu has entries.
const ENTRIES: usize = 100;

pub struct App {
    pub mtm: MainThreadMarker,
    pub cfg: RefCell<Config>,
    pub recorder: Recorder,
    session: RefCell<Session>,
    status: Cell<Status>,
    /// Of the current recording, or the last one.
    purpose: Cell<Purpose>,
    /// [`hotkey::keys_pressed`] when the assist key went down.
    typed: Cell<u32>,
    /// The latest offer and its number. A menu can still be open when the next
    /// one comes, and its entries must not count as an answer to that.
    offered: RefCell<Option<(usize, Offer)>>,
    offers: Cell<usize>,
    http: Arc<Http>,
    overlay: Overlay,
    tray: Tray,
    menu_target: Retained<MenuTarget>,
    hud: Hud,

    hotkey: RefCell<Option<Hotkey>>,
    /// Looks for the missing permission until the hotkey works.
    waiting: RefCell<Option<Ticker>>,
    /// Notices a key-up that never arrived.
    guard: RefCell<Option<Ticker>>,

    /// Where the current recording's text belongs.
    target: RefCell<Option<Target>>,
    title: RefCell<Arc<Mutex<Option<String>>>>,
    engine: RefCell<Option<JoinHandle<Option<LocalRun>>>>,
    /// Who worked on the latest recording, for the history.
    who: RefCell<String>,

    settings: RefCell<Option<SettingsWindow>>,
    history: RefCell<Option<HistoryWindow>>,
    wizard: RefCell<Option<Wizard>>,
    permissions: RefCell<Option<PermissionsWindow>>,
    pub download: Download,
}

pub fn helper_path() -> PathBuf {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).unwrap_or_default();
    exe.with_file_name("voice-in-whisper")
}

impl App {
    pub fn start(mtm: MainThreadMarker, cfg: Config) -> &'static App {
        let menu_target = MenuTarget::new(mtm);
        menu::install_main(mtm, &menu_target, &cfg);
        let ring = overlay::color_of(cfg.speech(), cfg.ai());
        let overlay = Overlay::new(mtm, ring, cfg.overlay_pos(), &cfg.t("tooltip_hold_key"));
        let app: &'static App = Box::leak(Box::new(App {
            mtm,
            recorder: Recorder::new(|not_started, e| {
                later(0, move |a| a.audio_trouble(not_started, &e));
            }),
            session: RefCell::new(Session::new()),
            status: Cell::new(Status::Idle),
            purpose: Cell::new(Purpose::Dictate),
            typed: Cell::new(0),
            offered: RefCell::default(),
            offers: Cell::new(0),
            http: Arc::new(Http::new()),
            overlay,
            tray: Tray::new(mtm, &menu_target),
            menu_target,
            hud: Hud::default(),
            hotkey: RefCell::default(),
            waiting: RefCell::default(),
            guard: RefCell::default(),
            target: RefCell::default(),
            title: RefCell::default(),
            engine: RefCell::default(),
            who: RefCell::default(),
            settings: RefCell::default(),
            history: RefCell::default(),
            wizard: RefCell::default(),
            permissions: RefCell::default(),
            download: Download::default(),
            cfg: RefCell::new(cfg),
        }));
        APP.with(|a| {
            let _ = a.set(app);
        });
        app.install_hotkey();
        later(700, |a| a.first_look());
        app
    }

    /// Opens whatever still needs the user's attention.
    fn first_look(&self) {
        let (setup, broken) = {
            let c = self.cfg.borrow();
            (c.needs_setup(), c.settings_were_broken)
        };
        if broken {
            self.tell(&self.t("settings_broken"), 8000);
        }
        if setup {
            self.command(Command::Setup);
        } else if self.permissions_missing() {
            self.command(Command::Permissions);
        }
    }

    pub fn t(&self, key: &str) -> String {
        self.cfg.borrow().t(key)
    }

    /// Shows a short message next to the button.
    pub fn tell(&self, text: &str, ms: u64) {
        let turn = self.hud.show(self.mtm, text, self.overlay.frame());
        later(ms, move |a| a.hud.hide(turn));
    }

    // ---- The recording key ------------------------------------------------

    fn install_hotkey(&self) {
        if self.hotkey.borrow().is_some() {
            return;
        }
        let ready = perm::input_access() == perm::Access::Granted;
        if let Some(h) = ready.then(Hotkey::install).flatten() {
            *self.hotkey.borrow_mut() = Some(h);
            later(0, |a| drop(a.waiting.take()));
        } else if self.waiting.borrow().is_none() {
            info!("waiting for the Input Monitoring permission");
            let t = Ticker::new(2.0, || with(|a| a.install_hotkey()));
            *self.waiting.borrow_mut() = Some(t);
        }
    }

    pub fn hotkey_works(&self) -> bool {
        self.hotkey.borrow().as_ref().is_some_and(Hotkey::is_enabled)
    }

    pub fn reenable_hotkey(&self) {
        if let Some(h) = &*self.hotkey.borrow() {
            h.enable();
        }
    }

    pub fn key_event(&self, code: i64, flags: CGEventFlags) {
        let (dictate, assist) = {
            let c = self.cfg.borrow();
            let assist = c.assist_enabled() && !c.assist_key_taken();
            (c.hold_key(), assist.then(|| c.assist_key()))
        };
        if let Some(down) = hotkey::change(dictate, code, flags) {
            self.key_moved(Purpose::Dictate, dictate, down);
        } else if let Some(key) = assist {
            if let Some(down) = hotkey::change(key, code, flags) {
                self.key_moved(Purpose::Assist, key, down);
            }
        }
    }

    fn key_moved(&self, purpose: Purpose, key: HoldKey, down: bool) {
        if down {
            self.key_down(purpose, key);
        } else if purpose == self.purpose.get() {
            // Letting go of the other key must not end this recording.
            self.key_up();
        }
    }

    fn key_up(&self) {
        // Another key in between makes it a shortcut such as ⌘C, not a request.
        if self.purpose.get() == Purpose::Assist && hotkey::keys_pressed() != self.typed.get() {
            info!("the assist key was part of a shortcut");
            return self.session.borrow_mut().cancel(&mut Bridge(self));
        }
        self.release();
    }

    fn key_down(&self, purpose: Purpose, key: HoldKey) {
        if !self.press(purpose) {
            return info!("still busy with the last recording; the key is ignored");
        }
        self.typed.set(hotkey::keys_pressed());
        let missed = Cell::new(0);
        let t = Ticker::new(0.25, move || {
            with(|a| {
                missed.set(if hotkey::still_down(key) { 0 } else { missed.get() + 1 });
                if missed.get() == 2 {
                    warning!("the key was let go without telling us");
                    a.key_up();
                }
            });
        });
        *self.guard.borrow_mut() = Some(t);
    }

    /// Starts recording. The hotkey calls this; so could anything else later.
    /// `false` when the last recording is not finished yet.
    pub fn press(&self, purpose: Purpose) -> bool {
        let mut session = self.session.borrow_mut();
        if session.is_busy() {
            return false;
        }
        self.purpose.set(purpose);
        session.press(&mut Bridge(self))
    }

    pub fn release(&self) {
        self.session.borrow_mut().release(&mut Bridge(self));
    }

    fn audio_trouble(&self, not_started: bool, error: &str) {
        let text = self.cfg.borrow().tr("rec_failed", &[("error", error)]);
        if self.status.get() != Status::Recording {
            // Only the microphone test can be running.
            if not_started {
                self.tell(&text, 4000);
            }
        } else if not_started {
            self.session.borrow_mut().recording_failed(&mut Bridge(self), &text);
        } else {
            // The device vanished midway. What was said so far still counts.
            self.release();
        }
    }

    /// Shows the end of something that went on after its request was over.
    pub fn report(&self, result: Result<String, String>, keep: bool) {
        let (Ok(text) | Err(text)) = &result;
        self.tell(text, 6000);
        match result {
            Ok(t) if keep => remember(self, t, String::new()),
            Ok(_) => {}
            Err(e) => remember(self, String::new(), e),
        }
    }

    // ---- Choices ----------------------------------------------------------

    pub fn offer_files(&self, files: Vec<PathBuf>, found: usize, open: bool, more: Option<String>) {
        let mut names: Vec<String> = files.iter().map(|f| file_label(f)).collect();
        if more.is_some() {
            names.push(self.t("assist_in_finder"));
        }
        let found = found.to_string();
        let title = self.cfg.borrow().tr("assist_many_files", &[("count", &found)]);
        self.offer(title, names, Offer::Files { files, open, more });
    }

    pub fn offer_run(&self, mode: Mode, words: Option<String>) {
        let (title, items) = {
            let c = self.cfg.borrow();
            let title = assist::confirm_text(&c.language(), &mode, words.as_deref());
            (title, vec![c.tr("assist_run", &[("name", mode.name())]), c.t("assist_not_run")])
        };
        self.offer(title, items, Offer::Run(mode, words));
    }

    fn offer(&self, title: String, items: Vec<String>, offer: Offer) {
        let number = self.offers.get() + 1;
        self.offers.set(number);
        *self.offered.borrow_mut() = Some((number, offer));
        // From a timer, not from the main queue: the menu holds up its caller
        // until it is closed, and the queue has to go on meanwhile.
        once(0.05, move || {
            with(|a| {
                let f = a.overlay.frame();
                let at = if a.overlay.is_visible() {
                    NSPoint::new(f.min().x, f.min().y - 4.0)
                } else {
                    NSEvent::mouseLocation()
                };
                a.hud.hide_text(&title);
                menu::offer(&a.menu_target, &title, &items, number * ENTRIES, at);
            });
        });
    }

    pub fn picked(&self, choice: usize) {
        let (number, i) = (choice / ENTRIES, choice % ENTRIES);
        let current = self.offered.borrow().as_ref().is_some_and(|o| o.0 == number);
        if !current {
            return info!("a choice from an earlier menu is ignored");
        }
        let lang = self.cfg.borrow().language();
        match self.offered.take().map(|o| o.1) {
            Some(Offer::Files { files, open, more }) => match (files.get(i).cloned(), more) {
                (Some(f), _) => {
                    std::thread::spawn(move || {
                        let result = assist::show_file(&f, open, &lang);
                        later(0, move |a| a.report(result, true));
                    });
                }
                (None, Some(words)) => {
                    let words = NSString::from_str(&words);
                    NSWorkspace::sharedWorkspace().showSearchResultsForQueryString(&words);
                }
                _ => {}
            },
            Some(Offer::Run(mode, words)) if i == 0 => {
                std::thread::spawn(move || {
                    let result = assist::carry_out(&mode, words.as_deref(), &lang);
                    later(0, move |a| a.report(result, true));
                });
            }
            _ => {}
        }
    }

    // ---- Pasting ----------------------------------------------------------

    /// `copied` is the state of the clipboard with the text on it.
    fn paste(&self, target: Option<Target>, copied: isize) {
        if !target::may_paste(target.as_ref()) {
            warning!("pasting is not allowed for this app; the text is on the clipboard");
            return self.tell(&self.t("note_copied_perm"), 5000);
        }
        let Some(t) = target else { return self.press_paste(copied) };
        if target::is_frontmost(t.pid) {
            return self.press_paste(copied);
        }
        info!("bringing the target app back to the front");
        if target::activate(t.pid) {
            paste_when_front(t.pid, copied, 40);
        } else {
            self.tell(&self.t("note_copied_gone"), 5000);
        }
    }

    fn press_paste(&self, copied: isize) {
        // Something else would end up in the user's document.
        if target::clipboard() != copied {
            warning!("the clipboard has changed; nothing is pasted");
            return self.tell(&self.t("note_changed"), 6000);
        }
        target::press_paste();
    }

    // ---- Menus and windows ------------------------------------------------

    pub fn fill_tray_menu(&self, menu: &NSMenu) {
        menu::fill_tray(menu, &self.menu_target, &self.cfg.borrow(), self.permissions_missing());
    }

    pub fn context_menu(&self) -> Retained<NSMenu> {
        menu::context(&self.menu_target, &self.cfg.borrow())
    }

    pub fn permissions_missing(&self) -> bool {
        !self.hotkey_works() || perm::paste_access() == perm::Access::Denied
    }

    pub fn command(&self, c: Command) {
        match c {
            Command::SpeechGroq => self.switch(Some(Speech::Groq), None),
            Command::SpeechLocal => self.switch(Some(Speech::Local), None),
            Command::PolishOff => self.switch(None, Some(None)),
            Command::PolishGemini => self.switch(None, Some(Some(Ai::Gemini))),
            Command::PolishOpenRouter => self.switch(None, Some(Some(Ai::OpenRouter))),
            Command::PolishNvidia => self.switch(None, Some(Some(Ai::Nvidia))),
            Command::Setup => {
                let mut w = self.wizard.borrow_mut();
                w.get_or_insert_with(|| Wizard::new(self)).show(self.mtm);
            }
            Command::Settings => {
                let mut w = self.settings.borrow_mut();
                w.get_or_insert_with(|| SettingsWindow::new(self)).show(self.mtm);
            }
            Command::History => {
                let mut w = self.history.borrow_mut();
                let w = w.get_or_insert_with(|| HistoryWindow::new(self));
                w.reload();
                w.show(self.mtm);
            }
            Command::Permissions => {
                let mut w = self.permissions.borrow_mut();
                w.get_or_insert_with(|| PermissionsWindow::new(self)).show(self.mtm);
            }
            Command::ShowHide => self.overlay.toggle_visible(),
            Command::Relaunch => self.relaunch(),
            Command::Quit => NSApplication::sharedApplication(self.mtm).terminate(None),
        }
    }

    // A window that is busy calling back is skipped rather than borrowed twice;
    // whatever wanted to refresh it comes around again.
    pub fn with_wizard(&self, f: impl FnOnce(&mut Wizard)) {
        if let Ok(Some(w)) = self.wizard.try_borrow_mut().as_deref_mut().map(Option::as_mut) {
            f(w);
        }
    }

    pub fn with_settings(&self, f: impl FnOnce(&mut SettingsWindow)) {
        if let Ok(Some(w)) = self.settings.try_borrow_mut().as_deref_mut().map(Option::as_mut) {
            f(w);
        }
    }

    pub fn with_history(&self, f: impl FnOnce(&HistoryWindow)) {
        if let Some(w) = &*self.history.borrow() {
            f(w);
        }
    }

    pub fn with_permissions(&self, f: impl FnOnce(&PermissionsWindow)) {
        if let Some(w) = &*self.permissions.borrow() {
            f(w);
        }
    }

    /// Frees closed windows, which returns the memory they used.
    pub fn close_windows(&self) {
        fn drop_closed<T>(slot: &RefCell<Option<T>>, open: impl Fn(&T) -> bool) {
            let closed = slot.borrow().as_ref().is_some_and(|w| !open(w));
            if closed {
                drop(slot.take());
            }
        }
        drop_closed(&self.settings, |w| w.win.window.isVisible());
        drop_closed(&self.history, |w| w.win.window.isVisible());
        drop_closed(&self.wizard, |w| w.win.window.isVisible());
        drop_closed(&self.permissions, |w| w.win.window.isVisible());
        give_back_memory();
    }

    /// Changes who recognizes speech or who polishes, and says at once if that
    /// one cannot work yet.
    fn switch(&self, speech: Option<Speech>, polish: Option<Option<Ai>>) {
        let saved = self.cfg.borrow_mut().choose(speech, polish);
        let (text, ms) = {
            let c = self.cfg.borrow();
            let no_key = |name: &str| c.tr("err_no_key", &[("name", name)]);
            let lacks = match (speech, polish) {
                (Some(Speech::Groq), _) if c.groq_key().is_none() => {
                    Some(no_key(Speech::Groq.label()))
                }
                (Some(Speech::Local), _) if !c.speech_is_ready() => Some(c.t("err_no_model")),
                (_, Some(Some(ai))) if c.ai_key(ai).is_none() => Some(no_key(ai.label())),
                _ => None,
            };
            let done = match (speech, polish) {
                (Some(s), _) => c.tr("switched_speech", &[("name", &ai_form::speech_name(&c, s))]),
                (_, Some(Some(ai))) => c.tr("switched_polish", &[("name", ai.label())]),
                _ => c.t("switched_off"),
            };
            match (saved, lacks) {
                (Err(e), _) => (c.tr("save_failed", &[("error", &e)]), 5000),
                (Ok(()), Some(l)) => (format!("{done}\n⚠️ {l}"), 6000),
                (Ok(()), None) => (done, 2500),
            }
        };
        self.settings_changed();
        // Saving an open settings window must not undo this.
        self.with_settings(|s| s.show_choice(&self.cfg.borrow()));
        self.tell(&text, ms);
    }

    /// Brings everything on screen in line with the settings.
    pub fn settings_changed(&self) {
        let (ring, tip, taken) = {
            let c = self.cfg.borrow();
            let ring = overlay::color_of(c.speech(), c.ai());
            (ring, c.t("tooltip_hold_key"), c.assist_key_taken())
        };
        if taken {
            self.tell(&self.t("assist_same_key"), 8000);
        }
        self.overlay.set_ring(ring);
        self.overlay.set_tip(&tip);
        menu::install_main(self.mtm, &self.menu_target, &self.cfg.borrow());
    }

    pub fn overlay_moved(&self) {
        let (x, y) = self.overlay.position();
        if let Err(e) = self.cfg.borrow_mut().set_overlay_pos(x, y) {
            warning!("could not save the position: {e}");
        }
    }

    pub fn screens_changed(&self) {
        let pos = self.cfg.borrow().overlay_pos();
        self.overlay.place(pos);
    }

    fn relaunch(&self) {
        let exe = std::env::current_exe().unwrap_or_default();
        let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
        let mut c = std::process::Command::new("/bin/sh");
        match bundle {
            Some(b) => c.args(["-c", "sleep 1; exec /usr/bin/open \"$0\""]).arg(b),
            None => c.args(["-c", "sleep 1; exec \"$0\""]).arg(exe),
        };
        if c.spawn().is_ok() {
            NSApplication::sharedApplication(self.mtm).terminate(None);
        }
    }
}

/// "見積書.pdf  –  Documents"
fn file_label(f: &std::path::Path) -> String {
    let part = |p: Option<&std::ffi::OsStr>| {
        let p = p.unwrap_or_default().to_string_lossy();
        let p: String = p.chars().filter(|c| !c.is_control()).collect();
        if p.chars().count() > 50 {
            p.chars().take(47).chain("...".chars()).collect()
        } else {
            p
        }
    };
    let folder = part(f.parent().and_then(|p| p.file_name()));
    format!("{}  –  {folder}", part(f.file_name()))
}

/// Waits for the other app to come forward, for up to `tries` × 20 ms.
fn paste_when_front(pid: i32, copied: isize, tries: u32) {
    later(20, move |a| {
        if target::is_frontmost(pid) {
            // One more moment for the app to give its text field the focus.
            later(60, move |a| a.press_paste(copied));
        } else if tries > 0 {
            paste_when_front(pid, copied, tries - 1);
        } else {
            warning!("the target app did not come forward");
            a.tell(&a.t("note_copied_gone"), 5000);
        }
    });
}

pub fn give_back_memory() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: libc::size_t)
            -> libc::size_t;
    }
    // SAFETY: a null zone and a goal of zero mean "everything you can spare".
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

/// Carries out what the session decides.
struct Bridge<'a>(&'a App);

impl Host for Bridge<'_> {
    fn start_recording(&mut self) {
        let a = self.0;
        let (input, max, plain) = {
            let c = a.cfg.borrow();
            let input = Input { device: c.input_device(), gain_db: c.gain_db() };
            let job = match a.purpose.get() {
                Purpose::Dictate => Job::new(&c, context::prompts_for(&c, None), helper_path()),
                Purpose::Assist => Job::listen(&c, helper_path()),
            };
            (input, c.max_record_seconds(), job)
        };
        a.recorder.start(input, max);

        // Everything else that can happen while the user speaks.
        let target = target::frontmost();
        let title = Arc::new(Mutex::new(None));
        if let Some(t) = &target {
            let (slot, pid) = (title.clone(), t.pid);
            std::thread::spawn(move || *lock(&slot) = target::window_title(pid));
        }
        *a.target.borrow_mut() = target;
        *a.title.borrow_mut() = title;
        let http = a.http.clone();
        *a.engine.borrow_mut() = Some(std::thread::spawn(move || plain.prepare(&http)));
    }

    fn stop_recording(&mut self, take: u64) {
        drop(self.0.guard.take());
        self.0.recorder.stop(move |r| {
            later(0, move |a| a.session.borrow_mut().recorded(&mut Bridge(a), take, r));
        });
    }

    fn silence_rule(&self) -> SilenceRule {
        let c = self.0.cfg.borrow();
        SilenceRule { energy: c.vad_energy(), peak: c.vad_peak(), min_seconds: c.min_duration() }
    }

    fn max_record_ms(&self) -> u64 {
        u64::from(self.0.cfg.borrow().max_record_seconds()) * 1000
    }

    fn transcribe(&mut self, id: u64, recording: Recording) {
        let a = self.0;
        if a.purpose.get() == Purpose::Assist {
            return self.assist(id, recording);
        }
        let window = a.target.borrow().as_ref().map(|t| Window {
            app: t.name.clone(),
            title: lock(&a.title.borrow()).clone().unwrap_or_default(),
        });
        let mut cfg = a.cfg.borrow_mut();
        let new_app = window
            .as_ref()
            .filter(|_| cfg.context_aware())
            .and_then(|w| context::detected_app_change(cfg.settings(), w));
        if let Some(change) = new_app {
            if let Err(e) = cfg.update(change) {
                warning!("could not save the detected app: {e}");
            }
        }
        let job = Job::new(&cfg, context::prompts_for(&cfg, window.as_ref()), helper_path());
        drop(cfg);
        *a.who.borrow_mut() = job.who();
        info!(
            "{:.1} s for {}, category {}",
            recording.stats.seconds,
            job.who(),
            job.prompts.category.as_deref().unwrap_or("-")
        );
        self.work(id, job, recording, |_, _, heard| Ok(heard));
    }

    fn discard(&mut self, recording: &Recording) {
        let a = self.0;
        let s = recording.stats;
        if s.seconds > 0.0 {
            info!("dropped as silence: {:.2} s, peak {:.3}, level {:.4}", s.seconds, s.peak, s.rms);
        } else {
            info!("no sound arrived from the microphone");
        }
        if let Some(e) = a.engine.take() {
            // Dropping the prepared engine ends it, off the main thread.
            std::thread::spawn(move || drop(e.join()));
        }
        let long_enough = recording.stats.seconds >= a.cfg.borrow().min_duration();
        if long_enough && recording.is_digital_zero() && perm::mic_access() != perm::Mic::Granted {
            a.tell(&a.t("note_mic_silent"), 5000);
        }
    }

    fn deliver(&mut self, t: &Transcript) {
        let a = self.0;
        if t.used_for == Use::Told {
            let shown: String = t.text.chars().take(400).collect();
            a.tell(&shown, (4000 + 80 * shown.chars().count() as u64).min(20_000));
            return remember(a, t.text.clone(), String::new());
        }
        let (mut text, auto_paste, delay) = {
            let c = a.cfg.borrow();
            let text = match t.used_for {
                Use::Dictated => context::apply_dictionary(&t.text, &c.dictionary()),
                _ => t.text.clone(),
            };
            (clean(&text), c.auto_paste(), c.paste_delay_ms())
        };
        let target = a.target.borrow().clone();
        let terminal = target.as_ref().is_some_and(target::is_terminal);
        if terminal && t.used_for == Use::Dictated {
            // A line break there would run what was said so far.
            text = on_one_line(&text);
        }
        if !text.is_empty() {
            target::copy(&text);
            let copied = target::clipboard();
            let risky = terminal && text.contains('\n');
            if t.used_for == Use::Copied {
                // Its note says so.
            } else if auto_paste && risky {
                a.tell(&a.t("assist_terminal"), 5000);
            } else if auto_paste {
                later(delay, move |a| a.paste(target, copied));
            }
        }
        if let Some(note) = &t.note {
            a.tell(note, 5000);
        }
        remember(a, text, String::new());
    }

    fn stuck_message(&self) -> String {
        self.0.t("rec_stuck")
    }

    fn failed(&mut self, message: &str) {
        let a = self.0;
        a.tell(message, 5000);
        if a.status.get() == Status::Processing {
            remember(a, String::new(), message.to_string());
        } else {
            warning!("no recording: {message}");
        }
    }

    fn show(&mut self, status: Status) {
        self.0.status.set(status);
        let assist = self.0.purpose.get() == Purpose::Assist;
        self.0.overlay.show(status, assist);
        self.0.tray.show(status, assist);
    }

    fn schedule(&mut self, after_ms: u64, timer: Timer, generation: u64) {
        later(after_ms, move |a| {
            a.session.borrow_mut().timer(&mut Bridge(a), timer, generation);
        });
    }
}

impl Bridge<'_> {
    /// Transcribes in the background, passes the result through `then`, and
    /// hands it to the session.
    fn work(
        &self,
        id: u64,
        job: Job,
        recording: Recording,
        then: impl FnOnce(&Job, &Http, Transcript) -> Result<Transcript, String> + Send + 'static,
    ) {
        let engine = self.0.engine.take();
        let http = self.0.http.clone();
        std::thread::spawn(move || {
            let begun = std::time::Instant::now();
            // Only the local engine hands something over. A cloud connection
            // still being opened is not worth waiting for.
            let prepared = (job.speech == Speech::Local)
                .then(|| engine.and_then(|e| e.join().ok()).flatten())
                .flatten();
            let heard = job.run(&http, &recording.pcm, prepared);
            drop(recording);
            match &heard {
                Ok(t) => info!(
                    "{} characters in {} ms",
                    t.text.chars().count(),
                    begun.elapsed().as_millis()
                ),
                // The reason can quote a server's answer, so it is not logged.
                Err(_) => warning!("no text; the history says why"),
            }
            let result = heard.and_then(|t| then(&job, &http, t));
            later(0, move |a| {
                a.session.borrow_mut().finished(&mut Bridge(a), id, result);
                give_back_memory();
            });
        });
    }

    fn assist(&self, id: u64, recording: Recording) {
        let (job, assist, dictionary) = {
            let c = self.0.cfg.borrow();
            (Job::listen(&c, helper_path()), c.assist(), c.dictionary())
        };
        let target = self.0.target.borrow().as_ref().map(|t| t.pid);
        *self.0.who.borrow_mut() = job.who();
        info!("{:.1} s for {}, assist mode", recording.stats.seconds, job.who());
        self.work(id, job, recording, move |job, http, heard| {
            let text = context::apply_dictionary(&heard.text, &dictionary);
            let t = assist::request(&assist, job, http, &text, target)?;
            Ok(match (t.used_for, heard.note) {
                // Shown as it is, so the note has to be part of it.
                (Use::Told, Some(n)) if !t.text.contains(&n) => {
                    Transcript { text: format!("{}\n{n}", t.text), ..t }
                }
                (_, n) => Transcript { note: t.note.or(n), ..t },
            })
        });
    }
}

/// Adds to the history without making the paste wait for the disk.
fn remember(a: &App, text: String, error: String) {
    static ORDER: Mutex<()> = Mutex::new(());
    let path = a.cfg.borrow().paths.history_file();
    let who = a.who.borrow().clone();
    std::thread::spawn(move || {
        let _one_at_a_time = lock(&ORDER);
        if let Err(e) = history::append(&path, &text, &error, &who) {
            warning!("could not save the history: {e}");
        }
    });
}

/// Choices for a microphone popup: what to show, what to save, and which one is
/// chosen now.
pub fn device_choices(cfg: &Config) -> (Vec<String>, Vec<serde_json::Value>, usize) {
    let mut names = vec![cfg.t("device_default")];
    let mut values = vec![json!(null)];
    for (id, name) in recorder::devices() {
        names.push(name);
        values.push(json!(id));
    }
    let wanted = match cfg.input_device() {
        InputDevice::Default => None,
        InputDevice::Index(i) => recorder::id_of_index(i),
        InputDevice::Id(id) => Some(id),
    };
    let mut selected = 0;
    if let Some(id) = wanted {
        selected = values.iter().position(|v| v == &json!(id)).unwrap_or_else(|| {
            // Keep the choice while the device is unplugged.
            let short = id.split_once(':').map_or(id.as_str(), |(_, n)| n);
            names.push(format!("{short} {}", cfg.t("device_missing")));
            values.push(json!(id));
            values.len() - 1
        });
    }
    (names, values, selected)
}
