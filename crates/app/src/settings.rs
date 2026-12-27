//! The settings window: AI, general, prompts, dictionary, categories, assist,
//! history.

use crate::ai_form::{PolishForm, SpeechForm, Values};
use crate::app::{self, device_choices, helper_path, App};
use crate::assist_tab::{self, AssistTab};
use crate::history::HistoryList;
use crate::recorder::Input;
use crate::ui::{self, Actions, Number, NumberSpec, Page, Popup, Table, TextArea, Ticker, Win};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Map, Value};
use voice_in_core::config::{Config, HoldKey, InputDevice};
use voice_in_core::context::{prompts_for, CATEGORIES};
use voice_in_core::i18n::LANGUAGES;
use voice_in_core::providers::http::Http;
use voice_in_core::providers::Job;

const W: f64 = 780.0;
const H: f64 = 680.0;

pub const RECORD_SECONDS: NumberSpec =
    NumberSpec { min: 5.0, max: 600.0, step: 5.0, decimals: 0, unit: "s" };

pub struct SettingsWindow {
    pub win: Win,
    #[cfg(feature = "snapshot")]
    tabs: Retained<NSTabView>,
    speech: SpeechForm,
    polish: PolishForm,
    check: Retained<NSButton>,
    device: Popup,
    device_ids: Vec<Value>,
    gain: Number,
    mic_button: Retained<NSButton>,
    mic_bar: Retained<NSLevelIndicator>,
    mic_ticker: Option<Ticker>,
    hold_key: Popup,
    max_seconds: Number,
    min_duration: Number,
    auto_paste: Retained<NSButton>,
    paste_delay: Number,
    language: Popup,
    whisper_prompt: TextArea,
    refine_prompt: TextArea,
    dictionary: Table,
    context_aware: Retained<NSButton>,
    category: Popup,
    keywords: Table,
    category_prompt: TextArea,
    detected: Table,
    assign_to: Popup,
    /// Edits per category, and the category on screen.
    categories: Vec<(Vec<String>, String)>,
    category_shown: usize,
    pub assist: AssistTab,
    history: HistoryList,
    _actions: Vec<Actions>,
}

pub fn act(f: impl Fn(&mut SettingsWindow, &'static App) + Copy + 'static) -> impl Fn() + 'static {
    move || app::with(|a| a.with_settings(|s| f(s, a)))
}

fn position<T: PartialEq>(all: &[T], one: &T) -> usize {
    all.iter().position(|x| x == one).unwrap_or(0)
}

pub fn hold_key_names(cfg: &Config) -> Vec<String> {
    HoldKey::ALL.iter().map(|k| cfg.t(&format!("hold_{}", k.id()))).collect()
}

pub fn language_names() -> Vec<String> {
    LANGUAGES.iter().map(|(name, _)| name.to_string()).collect()
}

pub fn language_index(cfg: &Config) -> usize {
    let l = cfg.language();
    LANGUAGES.iter().position(|(_, c)| *c == l).unwrap_or(0)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

impl SettingsWindow {
    pub fn new(a: &App) -> Self {
        let cfg = a.cfg.borrow();
        let mtm = a.mtm;
        let tab_w = W - 50.0;
        let t = |k: &str| cfg.t(k);
        let label = |k: &str| format!("{}:", cfg.t(k));

        // ---- AI
        let mut p = Page::new(mtm, tab_w - 20.0, 100.0);
        let values = Values::new(&cfg);
        p.heading(&t("section_speech"));
        let speech = SpeechForm::add(
            &mut p,
            &cfg,
            &values,
            act(|s, a| s.speech.show(&a.cfg.borrow())),
            act(|s, a| s.start_download(a)),
        );
        p.heading(&t("section_polish"));
        let polish =
            PolishForm::add(&mut p, &cfg, &values, act(|s, a| s.polish.show(&a.cfg.borrow())));
        let check = p.button(&t("check_button"), act(|s, a| s.try_out(a)));
        p.row_button("", &check);
        let (ai, act0) = p.finish();

        // ---- General
        let mut p = Page::new(mtm, tab_w - 20.0, 100.0);
        p.heading(&t("section_audio"));
        let (names, device_ids, chosen) = device_choices(&cfg);
        let refresh = p.button(&t("btn_refresh"), act(|s, a| s.refresh_devices(a)));
        let device = p.popup_button(&label("label_input_device"), &names, chosen, &refresh);
        let gain = p.number(
            &label("label_input_gain"),
            cfg.gain_db(),
            NumberSpec { min: -30.0, max: 30.0, step: 1.0, decimals: 1, unit: "dB" },
        );
        let mic_button = p.button(&t("setup_mic_start"), act(|s, a| s.toggle_mic(a)));
        let mic_bar = p.meter(&label("label_mic_test"), &mic_button);

        p.heading(&t("section_control"));
        let hold_key = p.popup(
            &label("label_hold_key"),
            &hold_key_names(&cfg),
            position(&HoldKey::ALL, &cfg.hold_key()),
        );
        let max_seconds = p.number(
            &label("label_max_recording"),
            f64::from(cfg.max_record_seconds()),
            RECORD_SECONDS,
        );
        let min_duration = p.number(
            &label("label_min_duration"),
            cfg.min_duration(),
            NumberSpec { min: 0.2, max: 5.0, step: 0.1, decimals: 1, unit: "s" },
        );
        let auto_paste = p.checkbox(&t("label_auto_paste"), cfg.auto_paste());
        let paste_delay = p.number(
            &label("label_paste_delay"),
            cfg.paste_delay_ms() as f64,
            NumberSpec { min: 0.0, max: 1000.0, step: 10.0, decimals: 0, unit: "ms" },
        );
        let language = p.popup(&label("label_language"), &language_names(), language_index(&cfg));
        let (general, act1) = p.finish();

        // ---- Prompts
        let mut p = Page::new(mtm, tab_w, 100.0);
        p.caption(&t("prompt_whisper"));
        let whisper_prompt = p.text_area(&cfg.prompt("groq_whisper_prompt"), 60.0, true);
        p.caption(&t("prompt_refine"));
        let refine_prompt = p.text_area(&prompts_for(&cfg, None).refine, 300.0, true);
        p.paragraph(&t("prompt_always"), 12.0);
        let (prompts, act2) = p.finish();

        // ---- Dictionary
        let mut p = Page::new(mtm, tab_w, 100.0);
        let half = (tab_w - 80.0) / 2.0;
        let dictionary = p.table(&[(t("dict_from"), half), (t("dict_to"), half)], 400.0, true);
        dictionary.set_rows(cfg.dictionary().into_iter().map(|(k, v)| vec![k, v]).collect());
        let add = p.button(&t("dict_add"), act(|s, _| s.dictionary.add_row()));
        let remove = p.button(&t("dict_remove"), act(|s, _| s.dictionary.remove_selected()));
        p.buttons(&[&add, &remove]);
        let (dict, act3) = p.finish();

        // ---- Categories
        let mut p = Page::new(mtm, tab_w, 100.0);
        let context_aware = p.checkbox(&t("cat_context_aware"), cfg.context_aware());
        let names: Vec<String> =
            CATEGORIES.iter().map(|c| t(&format!("cat_{}", c.to_lowercase()))).collect();
        let category = p.popup(&label("cat_category"), &names, 0);
        p.on_change(&category, act(|s, _| s.category_changed()));
        p.caption(&t("cat_keywords_label"));
        let keywords = p.table(&[(t("cat_keyword"), tab_w - 90.0)], 96.0, true);
        let add = p.button(&t("cat_add_keyword"), act(|s, _| s.keywords.add_row()));
        let remove = p.button(&t("cat_remove"), act(|s, _| s.keywords.remove_selected()));
        p.buttons(&[&add, &remove]);
        p.caption(&t("cat_prompt_label"));
        let category_prompt = p.text_area("", 84.0, true);
        p.caption(&t("cat_detected_apps"));
        let columns = [
            (t("cat_app_name"), 300.0),
            (t("cat_auto_category"), 150.0),
            (t("cat_assigned_category"), 150.0),
        ];
        let detected = p.table(&columns, 84.0, false);
        let assign = p.button(&t("cat_assign"), act(|s, a| s.assign(a)));
        let assign_to =
            p.popup_button(&label("cat_category"), &CATEGORIES.map(String::from), 0, &assign);
        let clear = p.button(&t("cat_clear_history"), act(|s, a| s.ask_clear_detected(a)));
        p.buttons(&[&clear]);
        let (cats, act4) = p.finish();

        // ---- Assist
        let mut p = Page::new(mtm, tab_w, 100.0);
        let assist = AssistTab::add(&mut p, &cfg);
        let (assist_view, act7) = p.finish();

        // ---- History
        let mut p = Page::new(mtm, tab_w, 100.0);
        let history = HistoryList::add(&mut p, &cfg, 210.0, 190.0);
        let copy = history.copy_button(&mut p, &cfg);
        p.buttons(&[&copy]);
        let (hist, act5) = p.finish();

        // ---- Window
        let win = Win::new(mtm, &t("settings_title"), (W, H), || {
            app::later(0, |a| {
                a.recorder.meter_off();
                a.close_windows();
            });
        });
        let mut root = Page::new(mtm, W, H);
        let tabs = NSTabView::initWithFrame(NSTabView::alloc(mtm), ui::rect(0.0, 0.0, W, H));
        for (title, view) in [
            (t("tab_ai"), &ai),
            (t("tab_general"), &general),
            (t("tab_prompts"), &prompts),
            (t("tab_dictionary"), &dict),
            (t("tab_categories"), &cats),
            (t("tab_assist"), &assist_view),
            (t("history_title"), &hist),
        ] {
            let scroll = NSScrollView::initWithFrame(
                NSScrollView::alloc(mtm),
                ui::rect(0.0, 0.0, tab_w, H - 120.0),
            );
            scroll.setHasVerticalScroller(true);
            scroll.setDrawsBackground(false);
            scroll.setDocumentView(Some(view));
            let item = NSTabViewItem::new();
            item.setLabel(&NSString::from_str(&title));
            item.setView(Some(&scroll));
            tabs.addTabViewItem(&item);
        }
        root.place(&tabs, 12.0, 8.0, W - 24.0, H - 62.0);
        let save = root.button(&t("settings_save_apply"), act(|s, a| s.save(a)));
        save.setKeyEquivalent(ns_string!("\r"));
        let close = root.button(&t("settings_close"), act(|s, _| s.close()));
        root.place(&save, W - 300.0, H - 44.0, 160.0, 30.0);
        root.place(&close, W - 132.0, H - 44.0, 116.0, 30.0);
        let (root, act6) = root.finish();
        win.window.setContentView(Some(&root));

        let categories = CATEGORIES
            .iter()
            .map(|c| {
                let words = strings(&cfg.settings()["app_categories"][*c]);
                let prompt = cfg.settings()["category_prompts"][*c].as_str().unwrap_or("");
                (words, prompt.to_string())
            })
            .collect();
        let s = Self {
            win,
            #[cfg(feature = "snapshot")]
            tabs,
            speech,
            polish,
            check,
            device,
            device_ids,
            gain,
            mic_button,
            mic_bar,
            mic_ticker: None,
            hold_key,
            max_seconds,
            min_duration,
            auto_paste,
            paste_delay,
            language,
            whisper_prompt,
            refine_prompt,
            dictionary,
            context_aware,
            category,
            keywords,
            category_prompt,
            detected,
            assign_to,
            categories,
            category_shown: 0,
            assist,
            history,
            _actions: vec![act0, act1, act2, act3, act4, act5, act6, act7],
        };
        s.show_category(0);
        s.show_detected(&cfg);
        a.download.forget_result();
        s.speech.show_download(a);
        s
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        self.history.reload();
        self.win.show(mtm);
    }

    #[cfg(feature = "snapshot")]
    pub fn select_tab(&self, i: usize) {
        self.tabs.selectTabViewItemAtIndex(i as isize);
    }

    fn close(&self) {
        close_later(&self.win.window);
    }

    /// Follows a change made in the menu.
    pub fn show_choice(&self, cfg: &Config) {
        self.speech.choose(cfg);
        self.polish.choose(cfg);
    }

    /// Saves everything and has the chosen services do a tiny piece of work.
    fn try_out(&mut self, a: &'static App) {
        self.keep_category();
        let assist = self.assist.value();
        let result = self.write(&mut a.cfg.borrow_mut(), assist);
        a.settings_changed();
        if let Err(e) = result {
            let text = a.cfg.borrow().tr("save_failed", &[("error", &e)]);
            return ui::sheet(&self.win.window, &a.t("warning_title"), &text, &[&a.t("ok")], || {});
        }
        let (job, assist) = {
            let c = a.cfg.borrow();
            (Job::new(&c, prompts_for(&c, None), helper_path()), c.assist_enabled())
        };
        self.check.setEnabled(false);
        self.check.setTitle(&NSString::from_str(&a.t("check_running")));
        std::thread::spawn(move || {
            // Connections of its own: this is not to disturb a recording.
            let (_, lines) = job.check(&Http::new(), assist);
            app::later(0, move |a| {
                a.with_settings(|s| {
                    s.check.setEnabled(true);
                    s.check.setTitle(&NSString::from_str(&a.t("check_button")));
                    let text = lines.join("\n\n");
                    ui::sheet(&s.win.window, &a.t("check_title"), &text, &[&a.t("ok")], || {});
                });
            });
        });
    }

    // ---- Local model

    fn start_download(&mut self, a: &'static App) {
        // The model named on screen, saved or not.
        let change = json!({"local": self.speech.local()});
        if let Err(e) = a.cfg.borrow_mut().update(change) {
            a.tell(&a.cfg.borrow().tr("save_failed", &[("error", &e)]), 5000);
        }
        a.download.forget_result();
        a.download.start(&a.cfg.borrow());
        self.show_download();
    }

    pub fn show_download(&mut self) {
        app::with(|a| self.speech.show_download(a));
    }

    // ---- Microphone

    fn refresh_devices(&mut self, a: &'static App) {
        let (names, ids, chosen) = device_choices(&a.cfg.borrow());
        let current = self.device_ids.get(self.device.index()).cloned();
        let chosen = ids.iter().position(|i| Some(i) == current.as_ref()).unwrap_or(chosen);
        self.device.fill(&names, chosen);
        self.device_ids = ids;
    }

    fn chosen_device(&self) -> Value {
        self.device_ids.get(self.device.index()).cloned().unwrap_or(Value::Null)
    }

    fn toggle_mic(&mut self, a: &'static App) {
        let key = if self.mic_ticker.take().is_some() {
            a.recorder.meter_off();
            self.mic_bar.setDoubleValue(0.0);
            "setup_mic_start"
        } else {
            let device = match self.chosen_device() {
                Value::String(id) => InputDevice::Id(id),
                _ => InputDevice::Default,
            };
            a.recorder.meter_on(Input { device, gain_db: self.gain.value() });
            self.mic_ticker = Some(Ticker::new(0.1, || {
                app::with(|a| {
                    let level = f64::from(a.recorder.level() * 300.0).min(100.0);
                    a.with_settings(|s| s.mic_bar.setDoubleValue(level));
                });
            }));
            "setup_mic_stop"
        };
        self.mic_button.setTitle(&NSString::from_str(&a.t(key)));
    }

    // ---- Categories

    fn show_category(&self, i: usize) {
        let (words, prompt) = &self.categories[i];
        self.keywords.set_rows(words.iter().map(|w| vec![w.clone()]).collect());
        self.category_prompt.set(prompt);
    }

    fn keep_category(&mut self) {
        self.win.commit_editing();
        let words = self.keywords.rows().into_iter().flatten();
        let words = words.map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
        self.categories[self.category_shown] = (words, self.category_prompt.value());
    }

    fn category_changed(&mut self) {
        self.keep_category();
        self.category_shown = self.category.index();
        self.show_category(self.category_shown);
    }

    fn show_detected(&self, cfg: &Config) {
        let empty = Map::new();
        let apps = cfg.settings()["detected_apps"].as_object().unwrap_or(&empty);
        let rows = apps
            .iter()
            .filter(|(_, v)| v.is_object())
            .map(|(name, v)| {
                let auto = v["auto_category"].as_str().unwrap_or("STD");
                let own = v["user_category"].as_str().unwrap_or("");
                vec![name.clone(), auto.to_string(), own.to_string()]
            })
            .collect();
        self.detected.set_rows(rows);
    }

    /// Assigns the selected app to a category and, as before, adds its name to
    /// that category's keywords.
    fn assign(&mut self, a: &'static App) {
        let Some(name) =
            self.detected.selected().and_then(|i| self.detected.rows().get(i)?.first().cloned())
        else {
            return;
        };
        self.keep_category();
        let i = self.assign_to.index();
        let category = CATEGORIES[i];
        let word = name.to_lowercase();
        if !self.categories[i].0.iter().any(|w| w.to_lowercase() == word) {
            self.categories[i].0.push(word);
        }
        let result = {
            let mut cfg = a.cfg.borrow_mut();
            let mut apps = cfg.settings()["detected_apps"].clone();
            if apps[name.as_str()].is_object() {
                apps[name.as_str()]["user_category"] = json!(category);
            }
            let words = json!({ category: self.categories[i].0 });
            cfg.update(json!({"detected_apps": apps, "app_categories": words}))
        };
        self.show_category(self.category_shown);
        self.show_detected(&a.cfg.borrow());
        let text = match result {
            Ok(()) => {
                a.cfg.borrow().tr("cat_assigned_msg", &[("app", &name), ("category", category)])
            }
            Err(e) => a.cfg.borrow().tr("save_failed", &[("error", &e)]),
        };
        ui::sheet(&self.win.window, &a.t("cat_assign"), &text, &[&a.t("ok")], || {});
    }

    fn ask_clear_detected(&self, a: &'static App) {
        let buttons = [a.t("yes"), a.t("no")];
        ui::sheet(
            &self.win.window,
            &a.t("cat_clear_history"),
            &a.t("cat_clear_confirm"),
            &[&buttons[0], &buttons[1]],
            || {
                app::later(0, |a| {
                    let _ = a.cfg.borrow_mut().update(json!({"detected_apps": {}}));
                    a.with_settings(|s| s.show_detected(&a.cfg.borrow()));
                });
            },
        );
    }

    // ---- Save

    fn save(&mut self, a: &'static App) {
        self.keep_category();
        let assist = self.assist.value();
        let result = self.write(&mut a.cfg.borrow_mut(), assist);
        a.settings_changed();
        let (title, text) = {
            let c = a.cfg.borrow();
            match &result {
                Ok(()) => {
                    let more = assist_tab::warning(&c).map(|w| format!("\n\n⚠️ {w}"));
                    (c.t("saved_title"), c.t("saved_message") + &more.unwrap_or_default())
                }
                Err(e) => (c.t("warning_title"), c.tr("save_failed", &[("error", e)])),
            }
        };
        self.history.reload();
        ui::sheet(&self.win.window, &title, &text, &[&a.t("ok")], || {});
    }

    fn write(&self, cfg: &mut Config, assist: Value) -> Result<(), String> {
        let mut values = Values::new(cfg);
        self.speech.read(&mut values);
        self.polish.read(&mut values);
        values.save(cfg)?;
        let mut dictionary = Map::new();
        for row in self.dictionary.rows() {
            let from = row[0].trim();
            if !from.is_empty() {
                dictionary.insert(from.to_string(), json!(row[1].trim()));
            }
        }
        let mut words = Map::new();
        let mut prompts = Map::new();
        for (id, (w, p)) in CATEGORIES.iter().zip(&self.categories) {
            words.insert(id.to_string(), json!(w));
            if !p.trim().is_empty() {
                prompts.insert(id.to_string(), json!(p));
            }
        }
        cfg.update(json!({
            "audio": {
                "input_gain_db": self.gain.value(),
                "max_record_seconds": self.max_seconds.value() as u32,
                "min_duration": self.min_duration.value(),
                "auto_paste": self.auto_paste.state() == NSControlStateValueOn,
                "paste_delay_ms": self.paste_delay.value() as u32,
                "hold_key": HoldKey::ALL[self.hold_key.index()].id(),
                "input_device": self.chosen_device(),
            },
            "ui": {"language": LANGUAGES[self.language.index()].1},
            "prompts": {
                "groq_whisper_prompt": self.whisper_prompt.value(),
                "groq_refine_system_prompt": self.refine_prompt.value(),
            },
            "dictionary": dictionary,
            "context_aware_enabled": self.context_aware.state() == NSControlStateValueOn,
            "app_categories": words,
            "category_prompts": prompts,
            "assist": assist,
        }))
    }
}

/// Closes a window after the current event, when nothing here is borrowed.
pub fn close_later(w: &NSWindow) {
    // SAFETY: performSelector with a method NSWindow has and no argument.
    unsafe { w.performSelector_withObject_afterDelay(objc2::sel!(close), None, 0.0) };
}
