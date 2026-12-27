//! Shows what macOS still has to allow, with a button for each. Used by the
//! wizard and as a window of its own.

use crate::app::{self, App};
use crate::perm::{self, Access, Mic};
use crate::ui::{Actions, Page, Ticker, Win};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSButton, NSTextField};
use objc2_foundation::NSString;
use voice_in_core::config::Config;

type Row = (Retained<NSTextField>, Retained<NSButton>);

pub struct PermissionRows {
    mic: Row,
    input: Row,
    paste: Row,
}

impl PermissionRows {
    pub fn add(p: &mut Page, cfg: &Config) -> Self {
        p.heading(&cfg.t("perm_title"));
        p.paragraph(&cfg.t("perm_intro"), 13.0);
        let mut row = |name: &str, why: &str, ask: fn()| -> Row {
            let title = format!("{}: {}", cfg.t(name), cfg.t(why));
            p.paragraph(&title, 13.0);
            let button = p.button(&cfg.t("perm_grant"), ask);
            let state = p.permission_state(&button);
            (state, button)
        };
        let paste_name = if perm::has_per_app_access() { "perm_paste_27" } else { "perm_paste" };
        let mic = row("perm_mic", "perm_mic_why", perm::request_mic);
        let input = row("perm_input", "perm_input_why", perm::request_input);
        let paste = row(paste_name, "perm_paste_why", perm::request_paste);
        p.paragraph(&cfg.t("perm_note"), 12.0);
        let rows = Self { mic, input, paste };
        rows.refresh(cfg);
        rows
    }

    pub fn refresh(&self, cfg: &Config) {
        let ok = cfg.t("perm_ok");
        let set = |(label, button): &Row, text: &str, done: bool| {
            if label.stringValue().to_string() != text {
                label.setStringValue(&NSString::from_str(text));
            }
            button.setHidden(done);
        };
        let mic = perm::mic_access() == Mic::Granted;
        set(&self.mic, if mic { &ok } else { "—" }, mic);
        let input = perm::input_access() == Access::Granted;
        set(&self.input, if input { &ok } else { "—" }, input);
        match perm::paste_access() {
            Access::Granted => set(&self.paste, &ok, true),
            Access::Partial => set(&self.paste, &cfg.t("perm_partial"), false),
            Access::Denied => set(&self.paste, "—", false),
        }
    }
}

pub struct PermissionsWindow {
    pub win: Win,
    rows: PermissionRows,
    _actions: Actions,
    _tick: Ticker,
}

impl PermissionsWindow {
    pub fn new(a: &App) -> Self {
        let cfg = a.cfg.borrow();
        let mut p = Page::new(a.mtm, 560.0, 100.0);
        let rows = PermissionRows::add(&mut p, &cfg);
        let (view, actions) = p.finish();
        let size = view.frame().size;
        let win = Win::new(a.mtm, "Voice In", (size.width, size.height), || {
            app::later(0, |a| a.close_windows());
        });
        win.window.setContentView(Some(&view));
        let tick = Ticker::new(1.0, || {
            app::with(|a| a.with_permissions(|w| w.rows.refresh(&a.cfg.borrow())));
        });
        Self { win, rows, _actions: actions, _tick: tick }
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        self.win.show(mtm);
    }
}
