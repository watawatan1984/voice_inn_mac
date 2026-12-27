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
use crate::ui::Ticker;
use crate::wizard::Wizard;
use crate::{perm, recorder};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSMenu};
use objc2_core_graphics::CGEventFlags;
use serde_json::json;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use voice_in_core::audio::{Recording, SilenceRule};
use voice_in_core::config::{Config, InputDevice, Provider};
use voice_in_core::context::{self, Window};
use voice_in_core::providers::http::Http;
use voice_in_core::providers::local::LocalRun;
use voice_in_core::providers::Job;
use voice_in_core::session::{Host, Session, Status, Timer, Transcript};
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

pub struct App {
    pub mtm: MainThreadMarker,
    pub cfg: RefCell<Config>,
    pub recorder: Recorder,
    session: RefCell<Session>,
    status: Cell<Status>,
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
    job_provider: Cell<Provider>,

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
        let overlay =
            Overlay::new(mtm, cfg.provider(), cfg.overlay_pos(), &cfg.t("tooltip_hold_key"));
        let app: &'static App = Box::leak(Box::new(App {
            mtm,
            recorder: Recorder::new(|not_started, e| {
                later(0, move |a| a.audio_trouble(not_started, &e));
            }),
            session: RefCell::new(Session::new()),
            status: Cell::new(Status::Idle),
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
            job_provider: Cell::new(cfg.provider()),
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
        let key = self.cfg.borrow().hold_key();
        match hotkey::change(key, code, flags) {
            Some(true) => self.key_down(),
            Some(false) => self.release(),
            None => {}
        }
    }

    fn key_down(&self) {
        if !self.press() {
            return info!("still busy with the last recording; the key is ignored");
        }
        let missed = Cell::new(0);
        let t = Ticker::new(0.25, move || {
            with(|a| {
                let key = a.cfg.borrow().hold_key();
                missed.set(if hotkey::still_down(key) { 0 } else { missed.get() + 1 });
                if missed.get() == 2 {
                    warning!("the key was let go without telling us");
                    a.release();
                }
            });
        });
        *self.guard.borrow_mut() = Some(t);
    }

    /// Starts recording. The hotkey calls this; so could anything else later.
    /// `false` when the last recording is not finished yet.
    pub fn press(&self) -> bool {
        self.session.borrow_mut().press(&mut Bridge(self))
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

    // ---- Pasting ----------------------------------------------------------

    fn paste(&self, target: Option<Target>) {
        if !target::may_paste(target.as_ref()) {
            warning!("pasting is not allowed for this app; the text is on the clipboard");
            return self.tell(&self.t("note_copied_perm"), 5000);
        }
        let Some(t) = target else { return target::press_paste() };
        if target::is_frontmost(t.pid) {
            return target::press_paste();
        }
        info!("bringing the target app back to the front");
        if target::activate(t.pid) {
            paste_when_front(t.pid, 40);
        } else {
            self.tell(&self.t("note_copied_gone"), 5000);
        }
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
            Command::Gemini => self.switch_provider(Provider::Gemini),
            Command::Groq => self.switch_provider(Provider::Groq),
            Command::Local => self.switch_provider(Provider::Local),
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

    fn switch_provider(&self, p: Provider) {
        let saved = self.cfg.borrow_mut().set_env("AI_PROVIDER", p.id());
        let text = {
            let c = self.cfg.borrow();
            match saved {
                Ok(()) => c.tr("switched", &[("name", p.label())]),
                Err(e) => c.tr("save_failed", &[("error", &e)]),
            }
        };
        self.settings_changed();
        self.tell(&text, 2000);
    }

    /// Brings everything on screen in line with the settings.
    pub fn settings_changed(&self) {
        let (provider, tip) = {
            let c = self.cfg.borrow();
            (c.provider(), c.t("tooltip_hold_key"))
        };
        self.overlay.set_provider(provider);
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

/// Waits for the other app to come forward, for up to `tries` × 20 ms.
fn paste_when_front(pid: i32, tries: u32) {
    later(20, move |a| {
        if target::is_frontmost(pid) {
            // One more moment for the app to give its text field the focus.
            later(60, |_| target::press_paste());
        } else if tries > 0 {
            paste_when_front(pid, tries - 1);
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
            let job = Job::new(&c, context::prompts_for(&c, None), helper_path());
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
        a.job_provider.set(plain.provider);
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
        a.job_provider.set(job.provider);
        info!(
            "{:.1} s for {}, category {}",
            recording.stats.seconds,
            job.provider.id(),
            job.prompts.category.as_deref().unwrap_or("-")
        );
        let engine = a.engine.take();
        let http = a.http.clone();
        std::thread::spawn(move || {
            let begun = std::time::Instant::now();
            // Only the local engine hands something over. A cloud connection
            // still being opened is not worth waiting for.
            let prepared = (job.provider == Provider::Local)
                .then(|| engine.and_then(|e| e.join().ok()).flatten())
                .flatten();
            let result = job.run(&http, &recording.pcm, prepared);
            drop(recording);
            match &result {
                Ok(t) => info!(
                    "{} characters in {} ms",
                    t.text.chars().count(),
                    begun.elapsed().as_millis()
                ),
                Err(e) => warning!("no text: {e}"),
            }
            later(0, move |a| {
                a.session.borrow_mut().finished(&mut Bridge(a), id, result);
                give_back_memory();
            });
        });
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
        let (text, auto_paste, delay) = {
            let c = a.cfg.borrow();
            let text = context::apply_dictionary(&t.text, &c.dictionary());
            (text, c.auto_paste(), c.paste_delay_ms())
        };
        if !text.is_empty() {
            target::copy(&text);
            if auto_paste {
                let target = a.target.borrow().clone();
                later(delay, move |a| a.paste(target));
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
        self.0.overlay.show(status);
        self.0.tray.show(status);
    }

    fn schedule(&mut self, after_ms: u64, timer: Timer, generation: u64) {
        later(after_ms, move |a| {
            a.session.borrow_mut().timer(&mut Bridge(a), timer, generation);
        });
    }
}

/// Adds to the history without making the paste wait for the disk.
fn remember(a: &App, text: String, error: String) {
    static ORDER: Mutex<()> = Mutex::new(());
    let path = a.cfg.borrow().paths.history_file();
    let provider = a.job_provider.get().id();
    std::thread::spawn(move || {
        let _one_at_a_time = lock(&ORDER);
        if let Err(e) = history::append(&path, &text, &error, provider) {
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
