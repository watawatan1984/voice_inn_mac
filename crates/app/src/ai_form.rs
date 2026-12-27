//! Who recognizes speech and who polishes the text, with their keys and
//! models. The settings and the setup show the same two forms.

use crate::app::App;
use crate::ui::{Combo, Page, Popup, Secret, Stack};
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::NSString;
use serde_json::{json, Value};
use voice_in_core::config::{Ai, Config, Speech};
use voice_in_core::models::{GROQ, LOCAL_COMPUTE, LOCAL_SIZES};

/// What the forms hold.
pub struct Values {
    pub speech: Speech,
    groq_key: String,
    groq_model: String,
    local: Value,
    pub polish: Option<Ai>,
    /// Key and model, in the order of `Ai::ALL`.
    ais: Vec<(String, String)>,
    may_be_kept: bool,
}

impl Values {
    pub fn new(cfg: &Config) -> Self {
        let one = |ai| (cfg.ai_key(ai).unwrap_or_default(), cfg.ai_model(ai));
        Self {
            speech: cfg.speech(),
            groq_key: cfg.groq_key().unwrap_or_default(),
            groq_model: cfg.groq_model(),
            local: cfg.settings()["local"].clone(),
            polish: cfg.ai(),
            ais: Ai::ALL.into_iter().map(one).collect(),
            may_be_kept: cfg.may_be_kept(),
        }
    }

    pub fn save(&self, cfg: &mut Config) -> Result<(), String> {
        // The usual model is saved as nothing, so that a better one in a later
        // version reaches everybody who never chose.
        fn own<'a>(model: &'a str, usual: &str) -> &'a str {
            Some(model.trim()).filter(|m| *m != usual).unwrap_or("")
        }
        cfg.set_groq_key(&self.groq_key)?;
        for (ai, (key, model)) in Ai::ALL.into_iter().zip(&self.ais) {
            cfg.set_ai(ai, key, own(model, ai.models()[0]))?;
        }
        cfg.update(json!({
            "groq": {"whisper_model": self.groq_model.trim()},
            "local": self.local,
            "polish": {"allow_data_collection": self.may_be_kept},
        }))?;
        cfg.choose(Some(self.speech), Some(self.polish))
    }

    pub fn speech_lacks_key(&self) -> Option<&'static str> {
        let lacks = self.speech == Speech::Groq && self.groq_key.is_empty();
        lacks.then(|| self.speech.label())
    }

    pub fn polish_lacks_key(&self) -> Option<&'static str> {
        let i = Ai::ALL.iter().position(|a| Some(*a) == self.polish)?;
        self.ais[i].0.is_empty().then(|| Ai::ALL[i].label())
    }
}

fn at<T: PartialEq>(all: &[T], one: &T) -> usize {
    all.iter().position(|x| x == one).unwrap_or(0)
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// The names of the choices, as the menu and the forms show them.
pub fn speech_name(cfg: &Config, s: Speech) -> String {
    match s {
        Speech::Groq => s.label().to_string(),
        Speech::Local => cfg.t("local_option"),
    }
}

pub fn polish_name(cfg: &Config, ai: Option<Ai>) -> String {
    ai.map_or_else(|| cfg.t("polish_off"), |a| a.label().to_string())
}

/// "Off" and then every AI, in the order they are shown.
pub fn polish_choices() -> [Option<Ai>; 4] {
    let [a, b, c] = Ai::ALL.map(Some);
    [None, a, b, c]
}

pub struct SpeechForm {
    who: Popup,
    about: Retained<NSTextField>,
    parts: Stack,
    key: Secret,
    model: Combo,
    size: Popup,
    device: Popup,
    compute: Popup,
    download: Retained<NSButton>,
    status: Retained<NSTextField>,
}

impl SpeechForm {
    /// `changed` has to call [`Self::show`]; `fetch` starts the download.
    pub fn add(
        p: &mut Page,
        cfg: &Config,
        v: &Values,
        changed: impl Fn() + 'static,
        fetch: impl Fn() + 'static,
    ) -> Self {
        let t = |k: &str| format!("{}:", cfg.t(k));
        let groq = |k: &str| format!("{}:", cfg.tr(k, &[("name", Speech::Groq.label())]));
        let names = Speech::ALL.map(|s| speech_name(cfg, s));
        let who = p.popup(&t("label_speech"), &names, at(&Speech::ALL, &v.speech));
        p.on_change(&who, changed);
        let about = p.note(3);

        let mut g = p.inner();
        let hint = cfg.tr("ph_key", &[("name", Speech::Groq.label())]);
        let key = g.secret(&groq("label_key"), &v.groq_key, &hint);
        let model = g.combo(&groq("label_model"), &v.groq_model, &GROQ);

        let mut l = p.inner();
        let saved = |k: &str, usual: &'static str| v.local[k].as_str().unwrap_or(usual).to_string();
        let size = l.popup(
            &t("label_local_model_size"),
            &owned(&LOCAL_SIZES),
            at(&LOCAL_SIZES, &saved("model_size", "large-v3-turbo").as_str()),
        );
        let device = l.popup(
            &t("label_local_device"),
            &[cfg.t("device_auto"), cfg.t("device_cpu")],
            usize::from(saved("device", "auto") == "cpu"),
        );
        let compute = l.popup(
            &t("label_local_compute_type"),
            &owned(&LOCAL_COMPUTE),
            at(&LOCAL_COMPUTE, &saved("compute_type", "int8").as_str()),
        );
        let download = l.button(&cfg.t("setup_download_model"), fetch);
        let status = l.button_status(&download);

        let parts = p.stack(vec![g, l]);
        let f = Self { who, about, parts, key, model, size, device, compute, download, status };
        f.show(cfg);
        f
    }

    fn chosen(&self) -> Speech {
        Speech::ALL[self.who.index()]
    }

    /// Shows what belongs to the choice.
    pub fn show(&self, cfg: &Config) {
        self.parts.show(self.who.index());
        let about = match self.chosen() {
            Speech::Groq => "about_groq",
            Speech::Local => "about_local",
        };
        self.about.setStringValue(&NSString::from_str(&cfg.t(about)));
    }

    pub fn choose(&self, cfg: &Config) {
        self.who.select(at(&Speech::ALL, &cfg.speech()));
        self.show(cfg);
    }

    pub fn show_download(&self, a: &App) {
        let text = a.download.text(&a.cfg.borrow());
        self.status.setStringValue(&NSString::from_str(&text));
        self.download.setEnabled(!a.download.is_running());
    }

    pub fn local(&self) -> Value {
        json!({
            "model_size": LOCAL_SIZES[self.size.index()],
            "device": if self.device.index() == 1 { "cpu" } else { "auto" },
            "compute_type": LOCAL_COMPUTE[self.compute.index()],
        })
    }

    pub fn read(&self, v: &mut Values) {
        v.speech = self.chosen();
        v.groq_key = self.key.value();
        v.groq_model = self.model.value();
        v.local = self.local();
    }
}

pub struct PolishForm {
    who: Popup,
    about: Retained<NSTextField>,
    parts: Stack,
    fields: Vec<(Secret, Combo)>,
    may_be_kept: Retained<NSButton>,
}

impl PolishForm {
    pub fn add(p: &mut Page, cfg: &Config, v: &Values, changed: impl Fn() + 'static) -> Self {
        let names = polish_choices().map(|a| polish_name(cfg, a));
        let label = format!("{}:", cfg.t("label_polish"));
        let who = p.popup(&label, &names, at(&polish_choices(), &v.polish));
        p.on_change(&who, changed);
        let about = p.note(3);
        let mut pages = vec![p.inner()];
        let mut fields = Vec::new();
        let mut may_be_kept = None;
        for (ai, (key, model)) in Ai::ALL.into_iter().zip(&v.ais) {
            let name = [("name", ai.label())];
            let mut q = p.inner();
            let label = |k: &str| format!("{}:", cfg.tr(k, &name));
            let key = q.secret(&label("label_key"), key, &cfg.tr("ph_key", &name));
            let model = q.combo(&label("label_model"), model, ai.models());
            fields.push((key, model));
            if ai == Ai::OpenRouter {
                may_be_kept = Some(q.checkbox(&cfg.t("openrouter_keep"), v.may_be_kept));
            }
            pages.push(q);
        }
        let parts = p.stack(pages);
        let may_be_kept = may_be_kept.expect("OpenRouter is one of them");
        let f = Self { who, about, parts, fields, may_be_kept };
        f.show(cfg);
        f
    }

    pub fn show(&self, cfg: &Config) {
        self.parts.show(self.who.index());
        let about = match polish_choices()[self.who.index()] {
            None => "about_off",
            Some(Ai::Gemini) => "about_gemini",
            Some(Ai::OpenRouter) => "about_openrouter",
            Some(Ai::Nvidia) => "about_nvidia",
        };
        self.about.setStringValue(&NSString::from_str(&cfg.t(about)));
    }

    pub fn choose(&self, cfg: &Config) {
        self.who.select(at(&polish_choices(), &cfg.ai()));
        self.show(cfg);
    }

    pub fn read(&self, v: &mut Values) {
        v.polish = polish_choices()[self.who.index()];
        v.ais = self.fields.iter().map(|(k, m)| (k.value(), m.value())).collect();
        v.may_be_kept = self.may_be_kept.state() == NSControlStateValueOn;
    }
}
