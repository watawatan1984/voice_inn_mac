//! `app.log`, as before. Never holds what was said, window titles or keys.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use voice_in_core::{history::now_iso, lock};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();
const MAX_BYTES: u64 = 1_000_000;

pub fn open(path: &Path) {
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(path, path.with_extension("log.old"));
    }
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = FILE.set(Mutex::new(f));
    }
    // Where it happened, but not the message: that can quote what was said.
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(ToString::to_string).unwrap_or_default();
        write("PANIC", &place);
    }));
}

pub fn write(level: &str, text: &str) {
    let line = format!("{} [{level}] {text}\n", now_iso());
    // Unlike `eprint!`, this does not mind that nobody may be listening.
    let _ = std::io::stderr().write_all(line.as_bytes());
    if let Some(f) = FILE.get() {
        let _ = lock(f).write_all(line.as_bytes());
    }
}

macro_rules! info {
    ($($t:tt)*) => { $crate::log::write("INFO", &format!($($t)*)) };
}
macro_rules! warning {
    ($($t:tt)*) => { $crate::log::write("WARNING", &format!($($t)*)) };
}
pub(crate) use {info, warning};
