//! Voice In for the Mac: hold a key, speak, and the text appears where you are
//! typing.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_os = "macos")]
mod mac {
    pub use crate::start::main;
}

#[cfg(target_os = "macos")]
mod ai_form;
#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod assist;
#[cfg(target_os = "macos")]
mod assist_tab;
#[cfg(target_os = "macos")]
mod download;
#[cfg(target_os = "macos")]
mod history;
#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
mod hud;
#[cfg(target_os = "macos")]
mod log;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
mod overlay;
#[cfg(target_os = "macos")]
mod perm;
#[cfg(target_os = "macos")]
mod permissions;
#[cfg(target_os = "macos")]
mod recorder;
#[cfg(target_os = "macos")]
mod settings;
#[cfg(all(target_os = "macos", feature = "snapshot"))]
mod snapshot;
#[cfg(target_os = "macos")]
mod start;
#[cfg(target_os = "macos")]
mod target;
#[cfg(target_os = "macos")]
mod ui;
#[cfg(target_os = "macos")]
mod wizard;

fn main() {
    #[cfg(target_os = "macos")]
    mac::main();
    #[cfg(not(target_os = "macos"))]
    eprintln!("This version of Voice In runs on macOS only.");
}
