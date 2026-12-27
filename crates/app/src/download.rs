//! Fetches the local model through the helper program.

use crate::app::{self, helper_path};
use crate::log::{info, warning};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use voice_in_core::config::Config;

#[derive(Default)]
pub struct Download {
    running: Cell<bool>,
    text: RefCell<String>,
}

impl Download {
    pub fn is_running(&self) -> bool {
        self.running.get()
    }

    /// What to show under the button.
    pub fn text(&self, cfg: &Config) -> String {
        let t = self.text.borrow();
        if t.is_empty() && cfg.local_model_file().is_file() {
            return cfg.t("setup_download_success");
        }
        t.clone()
    }

    pub fn forget_result(&self) {
        if !self.is_running() {
            self.text.borrow_mut().clear();
        }
    }

    pub fn start(&self, cfg: &Config) {
        if self.running.get() {
            return;
        }
        let model = cfg.local_model();
        let file = cfg.paths.models_dir().join(&model.file);
        if !helper_path().is_file() {
            *self.text.borrow_mut() = cfg.t("err_no_helper");
            return;
        }
        let child = Command::new(helper_path())
            .arg("download")
            .arg(model.url())
            .arg(&file)
            .arg(model.sha256)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                *self.text.borrow_mut() = format!("❌ {e}");
                return;
            }
        };
        info!("downloading {}", model.file);
        self.running.set(true);
        *self.text.borrow_mut() = cfg.t("setup_downloading");
        std::thread::spawn(move || {
            let out = child.stdout.take().map(BufReader::new);
            for line in out.into_iter().flat_map(BufRead::lines).map_while(Result::ok) {
                let mut n = line.split(' ').filter_map(|n| n.parse::<u64>().ok());
                if let (Some(done), Some(total @ 1..)) = (n.next(), n.next()) {
                    app::later(0, move |a| a.download.progress(done, total));
                }
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            let ok = child.wait().is_ok_and(|s| s.success());
            if !ok {
                warning!("model download failed: {}", err.trim());
            }
            app::later(0, move |a| a.download.finished(ok, err.trim()));
        });
    }

    fn progress(&self, done: u64, total: u64) {
        app::with(|a| {
            let mb = |b: u64| (b / 1_000_000).to_string();
            *self.text.borrow_mut() = a.cfg.borrow().tr(
                "dl_progress",
                &[
                    ("percent", &(done * 100 / total).to_string()),
                    ("done", &mb(done)),
                    ("total", &mb(total)),
                ],
            );
            show(a);
        });
    }

    fn finished(&self, ok: bool, error: &str) {
        app::with(|a| {
            self.running.set(false);
            let key = if ok { "setup_download_success" } else { "setup_download_failed" };
            let mut text = a.t(key);
            if !ok && !error.is_empty() {
                text = format!("{text}\n{error}");
            }
            *self.text.borrow_mut() = text.clone();
            show(a);
            a.tell(&text, 5000);
        });
    }
}

fn show(a: &'static app::App) {
    a.with_wizard(|w| w.show_download());
    a.with_settings(|s| s.show_download());
}
