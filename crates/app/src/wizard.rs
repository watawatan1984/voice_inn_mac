//! The first-run wizard. Same pages as before, plus one for the permissions
//! macOS asks for.

use crate::app::{self, device_choices, App};
use crate::permissions::PermissionRows;
use crate::recorder::Input;
use crate::settings::{
    close_later, hold_key_names, language_index, language_names, provider_names, RECORD_SECONDS,
};
use crate::ui::{Actions, Number, Page, Popup, Secret, Ticker, Win};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::{ns_string, NSString};
use serde_json::{json, Value};
use voice_in_core::config::{Config, HoldKey, InputDevice, Provider};
use voice_in_core::i18n::LANGUAGES;

const W: f64 = 680.0;
const H: f64 = 500.0;
const LAST: usize = 6;

/// Answers so far; written to the settings only at the end.
struct Answers {
    provider: Provider,
    gemini_model: String,
    gemini_key: String,
    groq_key: String,
    device: Value,
    hold_key: HoldKey,
    max_seconds: u32,
    auto_paste: bool,
}

enum Fields {
    None,
    Language(Popup),
    Provider {
        provider: Popup,
        gemini_model: Retained<NSTextField>,
        gemini_key: Secret,
        groq_key: Secret,
        note: Retained<NSTextField>,
        download: Retained<NSButton>,
        status: Retained<NSTextField>,
    },
    Device {
        device: Popup,
        ids: Vec<Value>,
        button: Retained<NSButton>,
        bar: Retained<NSLevelIndicator>,
        ticker: Option<Ticker>,
    },
    Controls {
        hold_key: Popup,
        max_seconds: Number,
        auto_paste: Retained<NSButton>,
    },
    Permissions(PermissionRows, #[allow(dead_code)] Ticker),
}

pub struct Wizard {
    pub win: Win,
    page: usize,
    answers: Answers,
    fields: Fields,
    actions: Option<Actions>,
}

fn act(f: impl Fn(&mut Wizard, &'static App) + Copy + 'static) -> impl Fn() + 'static {
    move || app::with(|a| a.with_wizard(|w| f(w, a)))
}

impl Wizard {
    pub fn new(a: &App) -> Self {
        let cfg = a.cfg.borrow();
        let win = Win::new(a.mtm, &cfg.t("setup_title"), (W, H), || {
            app::later(0, |a| {
                a.recorder.meter_off();
                a.close_windows();
            });
        });
        let answers = Answers {
            provider: cfg.provider(),
            gemini_model: cfg.gemini_model(),
            gemini_key: cfg.gemini_key().unwrap_or_default(),
            groq_key: cfg.groq_key().unwrap_or_default(),
            device: match cfg.input_device() {
                InputDevice::Id(id) => json!(id),
                InputDevice::Index(i) => json!(i),
                InputDevice::Default => Value::Null,
            },
            hold_key: cfg.hold_key(),
            max_seconds: cfg.max_record_seconds(),
            auto_paste: cfg.auto_paste(),
        };
        let mut w = Self { win, page: 0, answers, fields: Fields::None, actions: None };
        a.download.forget_result();
        w.build(a.mtm, &cfg, &a.download.text(&cfg));
        w
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        self.win.show(mtm);
    }

    #[cfg(feature = "snapshot")]
    pub fn go(&mut self, a: &'static App, page: usize) {
        self.page = page;
        self.rebuild(a);
    }

    fn rebuild(&mut self, a: &'static App) {
        let cfg = a.cfg.borrow();
        self.build(a.mtm, &cfg, &a.download.text(&cfg));
    }

    fn build(&mut self, mtm: MainThreadMarker, cfg: &Config, download_text: &str) {
        let t = |k: &str| cfg.t(k);
        let mut p = Page::new(mtm, W, H);
        p.gap(12.0);
        self.win.window.setTitle(&NSString::from_str(&t("setup_title")));
        self.fields = match self.page {
            0 => {
                p.heading("🌐 Language / 言語 / Langue");
                p.paragraph("Select your preferred language / 表示言語を選択してください", 14.0);
                let l = p.popup("", &language_names(), language_index(cfg));
                p.on_change(&l, act(Self::language_changed));
                Fields::Language(l)
            }
            1 => {
                p.heading(&t("setup_welcome_title"));
                p.paragraph(&t("setup_welcome_subtitle"), 14.0);
                p.gap(12.0);
                p.paragraph(&t("setup_welcome_body"), 14.0);
                Fields::None
            }
            2 => self.provider_page(&mut p, cfg, download_text),
            3 => {
                p.heading(&t("setup_mic_title"));
                let (names, mut ids, _) = device_choices(cfg);
                if let Some(first) = ids.first_mut() {
                    *first = Value::Null;
                }
                // A position from old settings stands for the device found there.
                let wanted = match self.answers.device.as_u64() {
                    Some(i) => ids.get(i as usize + 1).cloned().unwrap_or(Value::Null),
                    None => self.answers.device.clone(),
                };
                let chosen = ids.iter().position(|i| *i == wanted).unwrap_or(0);
                let refresh = p.button(&t("setup_refresh"), act(|w, a| w.turn(a, 0)));
                let device = p.popup_button(&t("setup_input_device"), &names, chosen, &refresh);
                p.gap(12.0);
                let button = p.button(&t("setup_mic_start"), act(Self::toggle_mic));
                let bar = p.meter(&t("setup_mic_test"), &button);
                Fields::Device { device, ids, button, bar, ticker: None }
            }
            4 => {
                p.heading(&t("setup_controls_title"));
                let at = HoldKey::ALL.iter().position(|k| *k == self.answers.hold_key).unwrap_or(0);
                let hold_key = p.popup(&t("setup_hold_key"), &hold_key_names(cfg), at);
                let max_seconds = p.number(
                    &t("setup_max_recording"),
                    f64::from(self.answers.max_seconds),
                    RECORD_SECONDS,
                );
                let auto_paste = p.checkbox(&t("setup_auto_paste"), self.answers.auto_paste);
                Fields::Controls { hold_key, max_seconds, auto_paste }
            }
            5 => {
                let rows = PermissionRows::add(&mut p, cfg);
                let tick = Ticker::new(1.0, || {
                    app::with(|a| {
                        a.with_wizard(|w| {
                            if let Fields::Permissions(rows, _) = &w.fields {
                                rows.refresh(&a.cfg.borrow());
                            }
                        });
                    });
                });
                Fields::Permissions(rows, tick)
            }
            _ => {
                p.heading(&t("setup_finish_title"));
                p.gap(12.0);
                p.paragraph(&t("setup_finish_body"), 14.0);
                Fields::None
            }
        };

        let y = H - 48.0;
        let cancel = p.button(&t("setup_cancel"), act(|w, _| close_later(&w.win.window)));
        let back = p.button(&t("setup_back"), act(|w, a| w.turn(a, -1)));
        back.setEnabled(self.page > 0);
        let next = if self.page == LAST { "setup_finish" } else { "setup_next" };
        let next = p.button(&t(next), act(|w, a| w.turn(a, 1)));
        next.setKeyEquivalent(ns_string!("\r"));
        p.place(&cancel, 20.0, y, 110.0, 30.0);
        p.place(&back, W - 250.0, y, 110.0, 30.0);
        p.place(&next, W - 132.0, y, 112.0, 30.0);
        let (view, actions) = p.finish();
        self.win.window.setContentView(Some(&view));
        // The old page's closures may be running right now, so they are let go
        // after this event.
        if let Some(old) = self.actions.replace(actions) {
            old.release_later();
        }
        if let Fields::Provider { .. } = self.fields {
            self.provider_changed();
        }
    }

    fn provider_page(&self, p: &mut Page, cfg: &Config, download_text: &str) -> Fields {
        let t = |k: &str| cfg.t(k);
        let a = &self.answers;
        p.heading(&t("setup_provider_title"));
        let at = Provider::ALL.iter().position(|x| *x == a.provider).unwrap_or(0);
        let provider = p.popup(&t("setup_provider"), &provider_names(), at);
        p.on_change(&provider, act(|w, _| w.provider_changed()));
        let gemini_model = p.field(&t("setup_gemini_model"), &a.gemini_model, "");
        let gemini_key = p.secret(&t("setup_gemini_key"), &a.gemini_key, &t("key_ph_gemini"));
        let groq_key = p.secret(&t("setup_groq_key"), &a.groq_key, &t("key_ph_groq"));
        p.gap(6.0);
        let note = p.paragraph(&t("setup_local_note"), 13.0);
        let download = p.button(&t("setup_download_model"), act(|w, a| w.start_download(a)));
        p.row_button("", &download);
        let status = p.status("");
        status.setStringValue(&NSString::from_str(download_text));
        Fields::Provider { provider, gemini_model, gemini_key, groq_key, note, download, status }
    }

    fn provider_changed(&mut self) {
        let Fields::Provider {
            provider,
            gemini_model,
            gemini_key,
            groq_key,
            note,
            download,
            status,
        } = &self.fields
        else {
            return;
        };
        let p = Provider::ALL[provider.index()];
        gemini_model.setEnabled(p == Provider::Gemini);
        gemini_key.enable(p == Provider::Gemini);
        groq_key.enable(p == Provider::Groq);
        note.setHidden(p != Provider::Local);
        download.setHidden(p != Provider::Local);
        status.setHidden(p != Provider::Local);
    }

    fn start_download(&mut self, a: &'static App) {
        a.download.start(&a.cfg.borrow());
        self.show_download();
    }

    pub fn show_download(&mut self) {
        if let Fields::Provider { status, download, .. } = &self.fields {
            app::with(|a| {
                let text = a.download.text(&a.cfg.borrow());
                status.setStringValue(&NSString::from_str(&text));
                download.setEnabled(!a.download.is_running());
            });
        }
    }

    fn toggle_mic(&mut self, a: &'static App) {
        let Fields::Device { device, ids, button, bar, ticker } = &mut self.fields else { return };
        let key = if ticker.take().is_some() {
            a.recorder.meter_off();
            bar.setDoubleValue(0.0);
            "setup_mic_start"
        } else {
            let chosen = match ids.get(device.index()) {
                Some(Value::String(id)) => InputDevice::Id(id.clone()),
                _ => InputDevice::Default,
            };
            let gain_db = a.cfg.borrow().gain_db();
            a.recorder.meter_on(Input { device: chosen, gain_db });
            *ticker = Some(Ticker::new(0.1, || {
                app::with(|a| {
                    let level = f64::from(a.recorder.level() * 300.0).min(100.0);
                    a.with_wizard(|w| {
                        if let Fields::Device { bar, .. } = &w.fields {
                            bar.setDoubleValue(level);
                        }
                    });
                });
            }));
            "setup_mic_stop"
        };
        button.setTitle(&NSString::from_str(&a.t(key)));
    }

    fn language_changed(&mut self, a: &'static App) {
        let Fields::Language(l) = &self.fields else { return };
        let code = LANGUAGES[l.index()].1;
        let saved = a.cfg.borrow_mut().update(json!({"ui": {"language": code}}));
        if let Err(e) = saved {
            a.tell(&a.cfg.borrow().tr("save_failed", &[("error", &e)]), 5000);
        }
        a.settings_changed();
        self.rebuild(a);
    }

    /// Takes over what is on screen.
    fn keep(&mut self) {
        self.win.commit_editing();
        let a = &mut self.answers;
        match &self.fields {
            Fields::Provider { provider, gemini_model, gemini_key, groq_key, .. } => {
                a.provider = Provider::ALL[provider.index()];
                a.gemini_model = gemini_model.stringValue().to_string();
                a.gemini_key = gemini_key.value();
                a.groq_key = groq_key.value();
            }
            Fields::Device { device, ids, .. } => {
                a.device = ids.get(device.index()).cloned().unwrap_or(Value::Null);
            }
            Fields::Controls { hold_key, max_seconds, auto_paste } => {
                a.hold_key = HoldKey::ALL[hold_key.index()];
                a.max_seconds = max_seconds.value() as u32;
                a.auto_paste = auto_paste.state() == NSControlStateValueOn;
            }
            Fields::None | Fields::Language(_) | Fields::Permissions(..) => {}
        }
    }

    /// Moves `by` pages; zero redraws the current one.
    fn turn(&mut self, a: &'static App, by: isize) {
        self.keep();
        a.recorder.meter_off();
        if self.page == LAST && by > 0 {
            let result = self.write(&mut a.cfg.borrow_mut());
            a.settings_changed();
            match result {
                Ok(()) => close_later(&self.win.window),
                Err(e) => a.tell(&a.cfg.borrow().tr("save_failed", &[("error", &e)]), 6000),
            }
            return;
        }
        self.page = self.page.saturating_add_signed(by).min(LAST);
        self.rebuild(a);
    }

    fn write(&self, cfg: &mut Config) -> Result<(), String> {
        let w = &self.answers;
        cfg.set_env("AI_PROVIDER", w.provider.id())?;
        cfg.set_env("GEMINI_MODEL", &w.gemini_model)?;
        if !w.groq_key.is_empty() {
            cfg.set_env("GROQ_API_KEY", &w.groq_key)?;
        }
        if !w.gemini_key.is_empty() {
            cfg.set_env("GEMINI_API_KEY", &w.gemini_key)?;
        }
        cfg.update(json!({"audio": {
            "input_device": w.device,
            "max_record_seconds": w.max_seconds,
            "auto_paste": w.auto_paste,
            "hold_key": w.hold_key.id(),
        }}))
    }
}
