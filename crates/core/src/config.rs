//! `settings.json` and `.env`, with the same keys and defaults as before.

use crate::assist::Assist;
use crate::dotenv;
use crate::models;
use crate::paths::{put_aside, write_atomic, Paths};
use serde_json::{json, Map, Value};
use std::fs;

const DEFAULTS: &str = include_str!("defaults.json");

/// These are edited as a whole, so a saved value replaces the old one. Merging
/// them key by key (as the Python version did) made deleted entries come back.
const REPLACED_WHOLE: [&str; 2] = ["dictionary", "detected_apps"];

/// Who turns speech into text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speech {
    Groq,
    Local,
}

impl Speech {
    pub const ALL: [Speech; 2] = [Speech::Groq, Speech::Local];

    pub fn id(self) -> &'static str {
        match self {
            Speech::Groq => "groq",
            Speech::Local => "local",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Speech::Groq => "Groq",
            Speech::Local => "Local",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// Who polishes the text, and in assist mode chooses the tools and writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ai {
    Gemini,
    OpenRouter,
    Nvidia,
}

impl Ai {
    pub const ALL: [Ai; 3] = [Ai::Gemini, Ai::OpenRouter, Ai::Nvidia];
    /// What the settings file says when nobody polishes.
    pub const OFF: &'static str = "off";

    pub fn id(self) -> &'static str {
        match self {
            Ai::Gemini => "gemini",
            Ai::OpenRouter => "openrouter",
            Ai::Nvidia => "nvidia",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Ai::Gemini => "Gemini",
            Ai::OpenRouter => "OpenRouter",
            Ai::Nvidia => "NVIDIA",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id().eq_ignore_ascii_case(id.trim()))
    }

    /// Names to suggest. Any other may be typed.
    pub fn models(self) -> &'static [&'static str] {
        match self {
            Ai::Gemini => &models::GEMINI,
            Ai::OpenRouter => &models::OPENROUTER,
            Ai::Nvidia => &models::NVIDIA,
        }
    }

    fn key_name(self) -> &'static str {
        match self {
            Ai::Gemini => "GEMINI_API_KEY",
            Ai::OpenRouter => "OPENROUTER_API_KEY",
            Ai::Nvidia => "NVIDIA_API_KEY",
        }
    }

    fn model_name(self) -> &'static str {
        match self {
            Ai::Gemini => "GEMINI_MODEL",
            Ai::OpenRouter => "OPENROUTER_MODEL",
            Ai::Nvidia => "NVIDIA_MODEL",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HoldKey {
    AltL,
    AltR,
    CtrlL,
    CtrlR,
    /// For assist mode only. Japanese MacBooks have no right Option key, but
    /// every one has a right Command key.
    CmdR,
}

impl HoldKey {
    pub const ALL: [HoldKey; 4] = [HoldKey::AltL, HoldKey::AltR, HoldKey::CtrlL, HoldKey::CtrlR];
    pub const ASSIST: [HoldKey; 5] =
        [HoldKey::CmdR, HoldKey::AltR, HoldKey::CtrlL, HoldKey::CtrlR, HoldKey::AltL];

    pub fn id(self) -> &'static str {
        match self {
            HoldKey::AltL => "alt_l",
            HoldKey::AltR => "alt_r",
            HoldKey::CtrlL => "ctrl_l",
            HoldKey::CtrlR => "ctrl_r",
            HoldKey::CmdR => "cmd_r",
        }
    }
}

/// What to record from. Older settings hold a position in the device list,
/// newer ones the device's own identifier, which survives plugging and unplugging.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum InputDevice {
    Default,
    Index(usize),
    Id(String),
}

pub struct Config {
    pub paths: Paths,
    settings: Value,
    env: Vec<(String, String)>,
    /// Set when settings.json could not be read. What was there is kept in
    /// `settings.json.broken`.
    pub settings_were_broken: bool,
}

impl Config {
    pub fn load(paths: Paths) -> Self {
        paths.create();
        let env = fs::read_to_string(paths.env_file()).unwrap_or_default();
        let env = dotenv::parse(env.trim_start_matches('\u{feff}'));
        let (saved, broken) = saved_settings(&paths);
        let settings = merge(defaults(), saved.unwrap_or(Value::Null));
        Self { paths, settings, env, settings_were_broken: broken }
    }

    // ---- .env -------------------------------------------------------------

    /// A value from `.env`, or from the environment when `.env` lacks the key.
    pub fn env(&self, key: &str) -> Option<String> {
        let v = match self.env.iter().rev().find(|(k, _)| k == key) {
            Some((_, v)) => v.clone(),
            None => std::env::var(key).ok()?,
        };
        let v = v.trim();
        (!v.is_empty()).then(|| v.to_string())
    }

    pub fn set_env(&mut self, key: &str, value: &str) -> Result<(), String> {
        let file = self.paths.env_file();
        // Read again first: the user may have edited the file by hand.
        let text = match fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let text = dotenv::set(&text, key, value.trim());
        write_atomic(&file, text.as_bytes()).map_err(|e| e.to_string())?;
        self.env = dotenv::parse(&text);
        Ok(())
    }

    /// The template `.env` ships with Japanese placeholder text as values. A
    /// real key or model name is plain ASCII, and nothing in it is invisible.
    fn ascii(v: Option<String>) -> Option<String> {
        v.filter(|v| v.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
    }

    fn setting_or_env(&self, setting: &str, env: &str) -> Option<String> {
        let own = self.settings[setting].as_str().map(str::trim).filter(|s| !s.is_empty());
        Self::ascii(own.map(str::to_string).or_else(|| self.env(env)))
    }

    /// Saves a key or model where the user can see it, and drops one of the same
    /// kind in the settings file, which would win over it.
    fn set_own(&mut self, setting: &str, env: &str, value: &str) -> Result<(), String> {
        if self.env(env).as_deref().unwrap_or("") != value.trim() {
            self.set_env(env, value)?;
        }
        if self.settings[setting].as_str().is_some_and(|s| !s.is_empty()) {
            self.update(json!({ setting: "" }))?;
        }
        Ok(())
    }

    // ---- Who does what ----------------------------------------------------

    /// What was chosen while one provider still did everything.
    fn old_choice(&self) -> Option<String> {
        self.env("AI_PROVIDER").map(|v| v.to_lowercase())
    }

    pub fn speech(&self) -> Speech {
        if let Some(s) = self.settings["speech"]["provider"].as_str().and_then(Speech::from_id) {
            return s;
        }
        match self.old_choice().as_deref() {
            Some("local") => Speech::Local,
            _ => Speech::Groq,
        }
    }

    /// `None` when the text stays as it was recognized.
    pub fn ai(&self) -> Option<Ai> {
        if let Some(s) = self.settings["polish"]["provider"].as_str() {
            return Ai::from_id(s);
        }
        // Whoever chose Local before was promised that nothing leaves the Mac.
        if self.old_choice().as_deref() == Some("local") {
            return None;
        }
        Ai::ALL.into_iter().find(|a| self.ai_key(*a).is_some())
    }

    pub fn groq_key(&self) -> Option<String> {
        self.setting_or_env("groq_key", "GROQ_API_KEY")
    }

    pub fn groq_model(&self) -> String {
        let v = self.settings["groq"]["whisper_model"].as_str().map(str::trim);
        v.filter(|s| !s.is_empty()).unwrap_or(models::GROQ_WHISPER).to_string()
    }

    pub fn ai_key(&self, ai: Ai) -> Option<String> {
        match ai {
            Ai::Gemini => self.setting_or_env("gemini_key", ai.key_name()),
            _ => Self::ascii(self.env(ai.key_name())),
        }
    }

    pub fn ai_model(&self, ai: Ai) -> String {
        let own = if ai == Ai::Gemini { "gemini_model" } else { "" };
        self.setting_or_env(own, ai.model_name())
            .map(|m| match ai {
                Ai::Gemini => m.trim_start_matches("models/").to_string(),
                _ => m,
            })
            .unwrap_or_else(|| ai.models()[0].to_string())
    }

    /// An empty key removes the saved one.
    pub fn set_groq_key(&mut self, key: &str) -> Result<(), String> {
        self.set_own("groq_key", "GROQ_API_KEY", key)
    }

    pub fn set_ai(&mut self, ai: Ai, key: &str, model: &str) -> Result<(), String> {
        let own = |s| if ai == Ai::Gemini { s } else { "" };
        self.set_own(own("gemini_key"), ai.key_name(), key)?;
        self.set_own(own("gemini_model"), ai.model_name(), model)
    }

    /// Changes who does what. `None` leaves a choice as it is.
    pub fn choose(
        &mut self,
        speech: Option<Speech>,
        polish: Option<Option<Ai>>,
    ) -> Result<(), String> {
        let mut change = json!({});
        if let Some(s) = speech {
            change["speech"] = json!({"provider": s.id()});
        }
        if let Some(ai) = polish {
            change["polish"] = json!({"provider": ai.map_or(Ai::OFF, Ai::id)});
            if let Some(p) = self.inherited_prompt() {
                change["prompts"] = json!({"groq_refine_system_prompt": p});
            }
        }
        self.update(change)
    }

    /// Whether OpenRouter may pick a provider that keeps what it is sent.
    pub fn may_be_kept(&self) -> bool {
        self.settings["polish"]["allow_data_collection"].as_bool().unwrap_or(false)
    }

    pub fn speech_is_ready(&self) -> bool {
        match self.speech() {
            Speech::Groq => self.groq_key().is_some(),
            Speech::Local => self.local_model_file().is_file(),
        }
    }

    pub fn local_model_file(&self) -> std::path::PathBuf {
        self.paths.models_dir().join(self.local_model().file)
    }

    /// Whether the setup has to be opened: speech cannot be recognized yet, or
    /// Groq used to polish as well and nobody was chosen for that since.
    pub fn needs_setup(&self) -> bool {
        let polish_open = self.settings["polish"]["provider"].is_null()
            && self.ai().is_none()
            && self.old_choice().as_deref() != Some("local");
        !self.speech_is_ready() || polish_open
    }

    /// Whether an earlier version was in use, with one provider for everything.
    pub fn is_from_before(&self) -> bool {
        self.settings["speech"]["provider"].is_null()
            && self.old_choice().is_some_and(|c| ["gemini", "groq", "local"].contains(&&*c))
    }

    /// Someone who made the Gemini prompt their own finds it again as the prompt
    /// for polishing, unless they changed that one too.
    pub fn inherited_prompt(&self) -> Option<String> {
        let d = defaults();
        let own = |k: &str| {
            let p = self.prompt(k);
            (d["prompts"][k] != p.as_str() && !p.trim().is_empty()).then_some(p)
        };
        let gemini = own("gemini_transcribe_prompt")?;
        let was_gemini = !matches!(self.old_choice().as_deref(), Some("groq" | "local"));
        let open = self.settings["polish"]["provider"].is_null();
        (open && was_gemini && own("groq_refine_system_prompt").is_none()).then_some(gemini)
    }

    // ---- settings.json ----------------------------------------------------

    pub fn settings(&self) -> &Value {
        &self.settings
    }

    /// Merges a change in and saves the file. Reads it again first, as the user
    /// may have edited it by hand.
    pub fn update(&mut self, change: Value) -> Result<(), String> {
        if let (Some(saved), _) = saved_settings(&self.paths) {
            self.settings = merge(defaults(), saved);
        }
        self.settings = merge(std::mem::take(&mut self.settings), change);
        let mut text = serde_json::to_string_pretty(&self.settings).map_err(|e| e.to_string())?;
        text.push('\n');
        write_atomic(&self.paths.settings_file(), text.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn language(&self) -> String {
        let l = self.settings["ui"]["language"].as_str().unwrap_or("").trim();
        let known = crate::i18n::LANGUAGES.iter().any(|(_, c)| *c == l);
        if known { l } else { "ja" }.to_string()
    }

    pub fn t(&self, key: &str) -> String {
        crate::i18n::t(&self.language(), key, &[])
    }

    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        crate::i18n::t(&self.language(), key, args)
    }

    fn audio_f64(&self, key: &str, fallback: f64, min: f64, max: f64) -> f64 {
        self.settings["audio"][key]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or(fallback)
            .clamp(min, max)
    }

    pub fn max_record_seconds(&self) -> u32 {
        self.audio_f64("max_record_seconds", 60.0, 1.0, 600.0) as u32
    }
    pub fn min_duration(&self) -> f64 {
        self.audio_f64("min_duration", 0.2, 0.0, 60.0)
    }
    pub fn gain_db(&self) -> f64 {
        self.audio_f64("input_gain_db", 0.0, -30.0, 30.0)
    }
    pub fn vad_energy(&self) -> f64 {
        self.audio_f64("vad_energy_threshold", 0.005, 0.0, 1.0)
    }
    pub fn vad_peak(&self) -> f64 {
        self.audio_f64("vad_peak_threshold", 0.02, 0.0, 1.0)
    }
    pub fn paste_delay_ms(&self) -> u64 {
        self.audio_f64("paste_delay_ms", 60.0, 0.0, 10_000.0) as u64
    }
    pub fn auto_paste(&self) -> bool {
        self.settings["audio"]["auto_paste"].as_bool().unwrap_or(true)
    }

    pub fn hold_key(&self) -> HoldKey {
        let id = self.settings["audio"]["hold_key"].as_str().unwrap_or("");
        HoldKey::ALL.into_iter().find(|k| k.id() == id).unwrap_or(HoldKey::AltL)
    }

    pub fn assist_enabled(&self) -> bool {
        self.settings["assist"]["enabled"].as_bool().unwrap_or(false)
    }

    pub fn assist_key(&self) -> HoldKey {
        let id = self.settings["assist"]["key"].as_str().unwrap_or("");
        HoldKey::ASSIST.into_iter().find(|k| k.id() == id).unwrap_or(HoldKey::CmdR)
    }

    /// One key cannot do both. The recording key keeps working as before.
    pub fn assist_key_taken(&self) -> bool {
        self.assist_enabled() && self.assist_key() == self.hold_key()
    }

    pub fn assist(&self) -> Assist {
        Assist::from_json(&self.settings["assist"])
    }

    pub fn input_device(&self) -> InputDevice {
        match &self.settings["audio"]["input_device"] {
            Value::Number(n) => {
                n.as_u64().map_or(InputDevice::Default, |i| InputDevice::Index(i as usize))
            }
            Value::String(s) if !s.is_empty() => InputDevice::Id(s.clone()),
            _ => InputDevice::Default,
        }
    }

    /// Top-left corner of the floating button, measured from the top left of
    /// the main screen.
    pub fn overlay_pos(&self) -> Option<(f64, f64)> {
        let p = self.settings["ui"]["overlay_pos"].as_array()?;
        match p.as_slice() {
            [x, y] => Some((x.as_f64()?, y.as_f64()?)),
            _ => None,
        }
    }

    pub fn prompt(&self, key: &str) -> String {
        self.settings["prompts"][key].as_str().unwrap_or("").to_string()
    }

    pub fn context_aware(&self) -> bool {
        self.settings["context_aware_enabled"].as_bool().unwrap_or(true)
    }

    pub fn dictionary(&self) -> Vec<(String, String)> {
        let empty = Map::new();
        let d = self.settings["dictionary"].as_object().unwrap_or(&empty);
        d.iter()
            .filter(|(k, _)| !k.is_empty())
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect()
    }

    pub fn local_model(&self) -> models::LocalModel {
        let l = &self.settings["local"];
        models::LocalModel::new(
            l["model_size"].as_str().unwrap_or("large-v3-turbo"),
            l["compute_type"].as_str().unwrap_or("int8"),
        )
    }

    /// "cuda" from a Linux settings file means "use the GPU", which is Metal here.
    pub fn local_use_gpu(&self) -> bool {
        self.settings["local"]["device"].as_str() != Some("cpu")
    }

    pub fn set_overlay_pos(&mut self, x: i64, y: i64) -> Result<(), String> {
        self.update(json!({"ui": {"overlay_pos": [x, y]}}))
    }
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS).expect("built-in defaults are valid JSON")
}

/// The settings file, if it is there and fine; and whether it was not, in which
/// case it is moved aside so that nothing overwrites it.
fn saved_settings(paths: &Paths) -> (Option<Value>, bool) {
    let file = paths.settings_file();
    let bytes = match fs::read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, false),
        Err(_) => {
            put_aside(&file);
            return (None, true);
        }
    };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    match serde_json::from_slice::<Value>(bytes) {
        Ok(saved @ Value::Object(_)) => (Some(saved), false),
        _ => {
            put_aside(&file);
            (None, true)
        }
    }
}

fn merge(base: Value, change: Value) -> Value {
    match (base, change) {
        (Value::Object(mut b), Value::Object(c)) => {
            for (k, v) in c {
                let old = b.get_mut(&k).map(Value::take);
                let new = match old {
                    Some(old) if !REPLACED_WHOLE.contains(&k.as_str()) => merge(old, v),
                    _ => v,
                };
                b.insert(k, new);
            }
            Value::Object(b)
        }
        // A section replaced by something that is not a section would break
        // every lookup below it, so the known-good one stays.
        (b @ Value::Object(_), _) => b,
        (_, c) => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::temp_dir;

    fn cfg(name: &str) -> Config {
        Config::load(Paths::in_dir(&temp_dir(name)))
    }

    #[test]
    fn defaults_match_the_python_version() {
        let c = cfg("defaults");
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, None));
        assert_eq!(c.hold_key(), HoldKey::AltL);
        assert_eq!(c.max_record_seconds(), 60);
        assert_eq!(c.paste_delay_ms(), 60);
        assert!(c.auto_paste() && c.context_aware());
        assert_eq!((c.vad_energy(), c.vad_peak(), c.min_duration()), (0.005, 0.02, 0.2));
        assert_eq!(c.language(), "ja");
        assert!(c.prompt("groq_refine_system_prompt").contains("音声認識"));
        assert!(c.needs_setup());
    }

    #[test]
    fn loads_a_python_settings_file() {
        let d = temp_dir("py");
        fs::write(
            d.join("settings.json"),
            r#"{"audio":{"input_device":2,"hold_key":"ctrl_r","paste_delay_ms":120},
               "local":{"model_size":"small","device":"cuda","compute_type":"float16"},
               "ui":{"overlay_pos":[10,20]},"dictionary":{"a":"b"},"my_own":1}"#,
        )
        .unwrap();
        fs::write(d.join(".env"), "AI_PROVIDER='groq'\nGROQ_API_KEY='gsk_x'\n").unwrap();
        let mut c = Config::load(Paths::in_dir(&d));
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, None));
        assert_eq!(c.groq_key().unwrap(), "gsk_x");
        assert_eq!(c.input_device(), InputDevice::Index(2));
        assert_eq!(c.hold_key(), HoldKey::CtrlR);
        assert_eq!(c.overlay_pos(), Some((10.0, 20.0)));
        assert!(c.local_use_gpu() && c.needs_setup(), "nobody polishes any more");
        assert_eq!(c.max_record_seconds(), 60);
        c.set_overlay_pos(1, 2).unwrap();
        let again = Config::load(Paths::in_dir(&d));
        assert_eq!(again.settings()["my_own"], 1);
        assert_eq!(again.overlay_pos(), Some((1.0, 2.0)));
        assert_eq!(again.settings()["audio"]["paste_delay_ms"], 120);
    }

    #[test]
    fn deleted_entries_stay_deleted() {
        let mut c = cfg("delete");
        c.update(json!({"dictionary": {"a": "1", "b": "2"}, "detected_apps": {"X": {}}})).unwrap();
        c.update(json!({"dictionary": {"b": "2"}, "detected_apps": {}})).unwrap();
        let c = Config::load(c.paths.clone());
        assert_eq!(c.dictionary(), vec![("b".to_string(), "2".to_string())]);
        assert_eq!(c.settings()["detected_apps"], json!({}));
    }

    #[test]
    fn broken_files_do_not_stop_the_app_or_lose_data() {
        let d = temp_dir("broken");
        fs::write(d.join("settings.json"), "{oops").unwrap();
        let c = Config::load(Paths::in_dir(&d));
        assert!(c.settings_were_broken);
        assert_eq!(c.max_record_seconds(), 60);
        assert_eq!(fs::read_to_string(d.join("settings.json.broken")).unwrap(), "{oops");

        let d = temp_dir("types");
        fs::write(
            d.join("settings.json"),
            r#"{"audio":null,"ui":[],"prompts":"x","dictionary":{"a":1},"local":{"device":3}}"#,
        )
        .unwrap();
        let c = Config::load(Paths::in_dir(&d));
        assert!(!c.settings_were_broken);
        assert_eq!(c.max_record_seconds(), 60);
        assert_eq!(c.language(), "ja");
        assert!(!c.prompt("groq_refine_system_prompt").is_empty());
        assert!(c.dictionary().is_empty());
    }

    #[test]
    fn the_untouched_env_template_counts_as_not_set_up() {
        let d = temp_dir("template");
        let s = "GROQ_API_KEY=ここにGroq APIキーを入力してください\nAI_PROVIDER=ここに\nGEMINI_MODEL=ここに\n";
        fs::write(d.join(".env"), s).unwrap();
        let mut c = Config::load(Paths::in_dir(&d));
        assert_eq!(c.groq_key(), None);
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, None));
        assert_eq!(c.ai_model(Ai::Gemini), models::GEMINI_DEFAULT);
        assert!(c.needs_setup());
        c.set_env("GROQ_API_KEY", " gsk_1\n").unwrap();
        assert_eq!(c.groq_key().unwrap(), "gsk_1");
        assert_eq!(Config::load(Paths::in_dir(&d)).groq_key().unwrap(), "gsk_1");
    }

    #[test]
    fn assist_mode_is_off_until_chosen_and_never_takes_the_recording_key() {
        let mut c = cfg("assist");
        assert!(!c.assist_enabled() && !c.assist_key_taken());
        assert_eq!(c.assist_key(), HoldKey::CmdR);
        assert_eq!(c.assist(), Assist { modes: vec![], free: true });
        let modes = json!([{"words": ["a b"], "kind": "ai", "prompt": "p"}]);
        c.update(json!({"assist": {"enabled": true, "key": "alt_l", "modes": modes}})).unwrap();
        let mut c = Config::load(c.paths.clone());
        assert!(c.assist_enabled() && c.assist_key_taken());
        assert_eq!(c.assist().modes.len(), 1);
        c.update(json!({"assist": {"key": "ctrl_l", "modes": []}})).unwrap();
        assert!(!c.assist_key_taken() && c.assist().modes.is_empty());
        // Right Command is not offered for dictation.
        c.update(json!({"audio": {"hold_key": "cmd_r"}, "assist": 3})).unwrap();
        assert_eq!((c.hold_key(), c.assist_key()), (HoldKey::AltL, HoldKey::CtrlL));
    }

    fn from_before(name: &str, env: &str) -> Config {
        let d = temp_dir(name);
        fs::write(d.join(".env"), env).unwrap();
        Config::load(Paths::in_dir(&d))
    }

    #[test]
    fn an_update_keeps_what_works_and_asks_for_what_is_missing() {
        // Gemini did everything. It goes on polishing; speech needs a choice.
        let c = from_before("up1", "AI_PROVIDER='gemini'\nGEMINI_API_KEY='g'\n");
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, Some(Ai::Gemini)));
        assert!(c.needs_setup() && c.is_from_before());
        // With a Groq key as well, everything is there already.
        let c = from_before("up2", "AI_PROVIDER='gemini'\nGEMINI_API_KEY='g'\nGROQ_API_KEY='q'\n");
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, Some(Ai::Gemini)));
        assert!(!c.needs_setup());
        // Groq did everything. Now somebody else has to polish.
        let mut c = from_before("up3", "AI_PROVIDER='groq'\nGROQ_API_KEY='q'\n");
        assert_eq!((c.speech(), c.ai()), (Speech::Groq, None));
        assert!(c.needs_setup());
        c.update(json!({"speech": {"provider": "groq"}, "polish": {"provider": "off"}})).unwrap();
        assert!(!c.needs_setup() && !c.is_from_before() && c.ai().is_none());
        // Local keeps its promise, even with keys lying around.
        let c = from_before("up4", "AI_PROVIDER='local'\nGEMINI_API_KEY='g'\nGROQ_API_KEY='q'\n");
        assert_eq!((c.speech(), c.ai()), (Speech::Local, None));
        assert!(c.needs_setup(), "the model is not there");
        fs::create_dir_all(c.paths.models_dir()).unwrap();
        fs::write(c.local_model_file(), "x").unwrap();
        assert!(!c.needs_setup());
        // The old version still finds its settings.
        assert_eq!(c.env("AI_PROVIDER").unwrap(), "local");
    }

    #[test]
    fn a_prompt_of_their_own_moves_along() {
        let mut c = from_before("prompt", "AI_PROVIDER='gemini'\nGEMINI_API_KEY='g'\n");
        assert_eq!(c.inherited_prompt(), None);
        c.update(json!({"prompts": {"gemini_transcribe_prompt": "mine"}})).unwrap();
        assert_eq!(c.inherited_prompt().unwrap(), "mine");
        c.update(json!({"prompts": {"groq_refine_system_prompt": "also mine"}})).unwrap();
        assert_eq!(c.inherited_prompt(), None);
    }

    #[test]
    fn keys_and_models_can_be_changed_and_removed() {
        let d = temp_dir("keys");
        fs::write(d.join("settings.json"), r#"{"gemini_key":"old","gemini_model":"m-old"}"#)
            .unwrap();
        let mut c = Config::load(Paths::in_dir(&d));
        assert_eq!(
            (c.ai_key(Ai::Gemini).unwrap(), c.ai_model(Ai::Gemini)),
            ("old".into(), "m-old".into())
        );
        c.set_ai(Ai::Gemini, "new", "models/m-new").unwrap();
        c.set_ai(Ai::OpenRouter, "o", "a/b:free").unwrap();
        c.set_groq_key("q").unwrap();
        let mut c = Config::load(Paths::in_dir(&d));
        assert_eq!(
            (c.ai_key(Ai::Gemini).unwrap(), c.ai_model(Ai::Gemini)),
            ("new".into(), "m-new".into())
        );
        assert_eq!(c.ai_model(Ai::OpenRouter), "a/b:free");
        assert_eq!(c.ai_model(Ai::Nvidia), models::NVIDIA_DEFAULT);
        c.set_ai(Ai::OpenRouter, "", "").unwrap();
        c.set_groq_key("").unwrap();
        let c = Config::load(Paths::in_dir(&d));
        assert_eq!((c.ai_key(Ai::OpenRouter), c.groq_key()), (None, None));
        assert_eq!(c.ai_model(Ai::OpenRouter), models::OPENROUTER_DEFAULT);
        assert!(!c.may_be_kept());
    }

    #[test]
    fn edits_by_hand_survive_while_the_app_runs() {
        let mut c = cfg("hand");
        c.update(json!({"dictionary": {"a": "1"}})).unwrap();
        fs::write(c.paths.settings_file(), r#"{"dictionary":{"b":"2"},"mine":5}"#).unwrap();
        c.set_overlay_pos(1, 2).unwrap();
        assert_eq!(c.dictionary(), vec![("b".to_string(), "2".to_string())]);
        assert_eq!(c.settings()["mine"], 5);
        // A slip of the pen does not cost the file.
        fs::write(c.paths.settings_file(), r#"{"mine":6,}"#).unwrap();
        c.set_overlay_pos(3, 4).unwrap();
        let aside = c.paths.config.join("settings.json.broken");
        assert_eq!(fs::read_to_string(aside).unwrap(), r#"{"mine":6,}"#);
        assert_eq!(Config::load(c.paths.clone()).settings()["mine"], 5);
    }
}
