//! The three engines: Gemini, Groq and the local Whisper helper.

mod gemini;
mod groq;
pub mod http;
pub mod local;

use crate::audio;
use crate::config::{Config, Provider};
use crate::context::Prompts;
use crate::i18n::t;
use crate::session::Transcript;
use http::{Http, HttpError, Reply};
use local::LocalRun;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// Everything one transcription needs, copied out of the settings so that the
/// background thread never touches them.
#[derive(Clone, Debug)]
pub struct Job {
    pub provider: Provider,
    pub lang: String,
    pub prompts: Prompts,
    /// Leaves the words as they were heard instead of polishing them.
    verbatim: bool,
    key: Option<String>,
    base: String,
    gemini_model: String,
    groq_whisper: String,
    groq_refine: String,
    local: LocalSetup,
}

#[derive(Clone, Debug)]
pub struct LocalSetup {
    pub helper: PathBuf,
    pub model: PathBuf,
    pub gpu: bool,
}

impl Job {
    pub fn new(cfg: &Config, prompts: Prompts, helper: PathBuf) -> Self {
        let provider = cfg.provider();
        let (key, base) = match provider {
            Provider::Gemini => (cfg.gemini_key(), gemini::base(cfg)),
            Provider::Groq => (cfg.groq_key(), groq::base(cfg)),
            Provider::Local => (None, String::new()),
        };
        let (groq_whisper, groq_refine) = cfg.groq_models();
        Self {
            provider,
            lang: cfg.language(),
            prompts,
            verbatim: false,
            key,
            base,
            gemini_model: cfg.gemini_model(),
            groq_whisper,
            groq_refine,
            local: LocalSetup {
                helper,
                model: cfg.paths.models_dir().join(cfg.local_model().file),
                gpu: cfg.local_use_gpu(),
            },
        }
    }

    /// Transcribes a request made in assist mode. None of the user's prompts
    /// apply: they are made for dictation and may rewrite what was said.
    pub fn listen(cfg: &Config, helper: PathBuf) -> Self {
        let prompts = Prompts {
            whisper: String::new(),
            refine: String::new(),
            gemini: crate::assist::LISTEN.to_string(),
            category: None,
        };
        Self { verbatim: true, ..Self::new(cfg, prompts, helper) }
    }

    /// Work that can be done while the user is still talking.
    pub fn prepare(&self, http: &Http) -> Option<LocalRun> {
        match self.provider {
            Provider::Local => LocalRun::start(&self.local, &self.prompts.whisper).ok(),
            _ if self.key.is_some() => {
                http.warm_up(&self.base);
                None
            }
            _ => None,
        }
    }

    pub fn run(
        &self,
        http: &Http,
        pcm: &[i16],
        prepared: Option<LocalRun>,
    ) -> Result<Transcript, String> {
        match self.provider {
            Provider::Gemini => gemini::transcribe(self, http, pcm),
            Provider::Groq => groq::transcribe(self, http, pcm),
            Provider::Local => local::transcribe(self, pcm, prepared),
        }
    }

    /// Has the language model write something.
    pub fn write(&self, http: &Http, system: &str, text: &str) -> Result<Transcript, String> {
        match self.provider {
            Provider::Gemini => gemini::write(self, http, system, text),
            Provider::Groq => groq::write(self, http, system, text),
            // Whisper only listens. Sending the words elsewhere would break
            // the promise that they stay on this Mac.
            Provider::Local => Err(self.msg("assist_local", &[])),
        }
    }

    /// Has the language model choose tools for a request. `tools` are
    /// [`crate::tools::declarations`]; the answer is still unchecked.
    pub fn act(
        &self,
        http: &Http,
        system: &str,
        text: &str,
        tools: Vec<Value>,
    ) -> Result<Choice, String> {
        match self.provider {
            Provider::Gemini => gemini::act(self, http, system, text, tools),
            Provider::Groq => groq::act(self, http, system, text, tools),
            Provider::Local => Err(self.msg("assist_local", &[])),
        }
    }

    pub fn msg(&self, key: &str, args: &[(&str, &str)]) -> String {
        // The first one to fill a blank wins, so `args` may name something else.
        let mut all = args.to_vec();
        all.push(("name", self.provider.label()));
        t(&self.lang, key, &all)
    }

    fn key(&self) -> Result<&str, String> {
        self.key.as_deref().ok_or_else(|| self.msg("err_no_key", &[]))
    }

    fn http_error(&self, e: HttpError) -> String {
        match e {
            HttpError::Timeout => self.msg("err_timeout", &[]),
            HttpError::Network => self.msg("err_network", &[]),
        }
    }

    fn api_error(&self, r: &Reply) -> String {
        let body: Value = serde_json::from_str(&r.body).unwrap_or_default();
        let detail = body["error"]["message"].as_str().unwrap_or("").trim();
        let bad_key = r.status == 401
            || r.status == 403
            || (r.status == 400 && detail.to_lowercase().contains("api key"));
        if bad_key {
            return self.msg("err_auth", &[]);
        }
        if r.status == 429 {
            return self.msg("err_rate", &[]);
        }
        let mut detail: String = detail.chars().take(200).collect();
        if let Some(k) = &self.key {
            detail = detail.replace(k.as_str(), "***");
        }
        self.msg("err_api", &[("error", format!("HTTP {} {detail}", r.status).trim())])
    }
}

/// What the language model chose: names of tools with their arguments.
#[derive(Debug, Default)]
pub struct Choice {
    pub calls: Vec<(String, Value)>,
    /// The part of the request that is still open, for a model that can only
    /// choose one tool at a time.
    pub rest: Option<String>,
    pub note: Option<String>,
}

fn timeout_for(pcm: &[i16]) -> Duration {
    Duration::from_secs(60 + (pcm.len() / audio::RATE as usize / 2) as u64)
}

fn base_url(cfg: &Config, env: &str, default: &str) -> String {
    cfg.env(env).unwrap_or_else(|| default.to_string()).trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests;
