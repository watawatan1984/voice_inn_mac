//! Everything in Voice In that does not depend on macOS, so it can be tested
//! on any machine.

pub mod assist;
pub mod audio;
pub mod config;
pub mod context;
pub mod dotenv;
pub mod history;
pub mod i18n;
pub mod links;
pub mod models;
pub mod paths;
pub mod providers;
pub mod raycast;
pub mod script;
pub mod session;
pub mod tools;

/// Lets a panic elsewhere never take the whole app down through a poisoned lock.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
