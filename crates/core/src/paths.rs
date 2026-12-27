//! File locations. The same ones the Python version used, so existing
//! settings, API keys and history are picked up as they are.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
    pub data: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        if std::env::var("VOICEIN_PORTABLE").is_ok_and(|v| v.trim() == "1") {
            let dir = app_dir();
            return Self { config: dir.clone(), state: dir.clone(), data: dir };
        }
        Self {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            state: xdg("XDG_STATE_HOME", ".local/state"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
        }
    }

    pub fn in_dir(dir: &Path) -> Self {
        Self { config: dir.into(), state: dir.into(), data: dir.into() }
    }

    /// Makes the folders, and what is in them unreadable for other users. The
    /// Python version, or an editor, may have left the keys open to everyone.
    pub fn create(&self) {
        use std::os::unix::fs::PermissionsExt;
        let only_me = |p: &Path, mode: u32| {
            if let Ok(m) = fs::metadata(p) {
                if m.permissions().mode() & 0o077 != 0 {
                    let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
                }
            }
        };
        for d in [&self.config, &self.state] {
            let _ = fs::create_dir_all(d);
            // With VOICEIN_PORTABLE this is a folder that others may use too.
            if d.file_name().is_some_and(|n| n == "voice-in") {
                only_me(d, 0o700);
            }
        }
        for f in [self.env_file(), self.settings_file(), self.history_file(), self.log_file()] {
            only_me(&f, 0o600);
        }
    }

    pub fn env_file(&self) -> PathBuf {
        self.config.join(".env")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }
    pub fn history_file(&self) -> PathBuf {
        self.state.join("history.json")
    }
    pub fn log_file(&self) -> PathBuf {
        self.state.join("app.log")
    }
    pub fn models_dir(&self) -> PathBuf {
        self.data.join("models")
    }
}

/// The folder that holds the app: next to `Voice In.app` when bundled, since
/// writing inside a signed bundle would break its signature.
fn app_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .unwrap_or(&exe)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn xdg(key: &str, fallback: &str) -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let base = match std::env::var(key) {
        Ok(v) if v.starts_with("~/") => home.join(&v[2..]),
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home.join(fallback),
    };
    base.join("voice-in")
}

/// Keeps a file that could not be read under another name, and the ones kept
/// before as well: the first of them may be the only good copy.
pub fn put_aside(file: &Path) {
    let name = |n: u32| {
        let mut aside = file.as_os_str().to_owned();
        aside.push(if n == 1 { ".broken".to_string() } else { format!(".broken-{n}") });
        PathBuf::from(aside)
    };
    let free = (1..100).map(name).find(|p| fs::symlink_metadata(p).is_err());
    let _ = fs::rename(file, free.unwrap_or_else(|| name(100)));
}

/// Writes through a temporary file, so a crash never leaves half a file behind.
/// The result is readable by its owner only.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    // Follow a symlink (dotfiles setups) instead of replacing it with a file.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    // One left behind by a crash. A new file is always a file of our own.
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("voicein-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn atomic_write_is_private_and_keeps_symlinks() {
        let d = temp_dir("atomic");
        let real = d.join("real.json");
        let link = d.join("link.json");
        fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
    }

    #[test]
    fn nothing_put_aside_is_lost_to_the_next() {
        let f = temp_dir("aside").join("s.json");
        for text in ["one", "two"] {
            fs::write(&f, text).unwrap();
            put_aside(&f);
        }
        assert!(!f.exists());
        assert_eq!(fs::read_to_string(f.with_extension("json.broken")).unwrap(), "one");
        assert_eq!(fs::read_to_string(f.with_extension("json.broken-2")).unwrap(), "two");
    }

    #[test]
    fn what_is_private_is_closed_to_others() {
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let base = temp_dir("private");
        let p = Paths::in_dir(&base.join("voice-in"));
        fs::create_dir_all(&p.config).unwrap();
        for f in [p.env_file(), p.settings_file(), p.history_file(), p.log_file()] {
            fs::write(&f, "x").unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        }
        fs::set_permissions(&p.config, fs::Permissions::from_mode(0o755)).unwrap();
        p.create();
        assert_eq!((mode(&p.config), mode(&p.env_file())), (0o700, 0o600));
        assert_eq!((mode(&p.history_file()), mode(&p.log_file())), (0o600, 0o600));
        // A folder that is not ours alone stays as it is.
        fs::set_permissions(&base, fs::Permissions::from_mode(0o755)).unwrap();
        Paths::in_dir(&base).create();
        assert_eq!(mode(&base), 0o755);
    }
}
