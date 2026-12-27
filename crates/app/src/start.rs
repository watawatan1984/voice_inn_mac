use crate::app::{self, App};
use crate::log;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::fs::File;
use std::os::fd::AsRawFd;
use voice_in_core::config::Config;
use voice_in_core::paths::Paths;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VoiceInDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            let paths = Paths::from_env();
            App::start(self.mtm(), Config::load(paths));
            #[cfg(feature = "snapshot")]
            crate::snapshot::run_if_asked();
        }

        /// Opening the app again while it runs shows the settings, because the
        /// menu bar icon can be hidden behind the notch.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _: &NSApplication, _: bool) -> bool {
            app::later(0, |a| a.command(crate::menu::Command::Settings));
            false
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens(&self, _: &NSNotification) {
            app::later(0, |a| a.screens_changed());
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_state(&self, _: &NSApplication) -> bool {
            true
        }
    }
);

pub fn main() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let paths = Paths::from_env();
    paths.create();
    log::open(&paths.log_file());
    let Some(_lock) = only_one(&paths) else {
        log::warning!("already running");
        return;
    };
    log::info!("Voice In {} started", env!("CARGO_PKG_VERSION"));

    let app = NSApplication::sharedApplication(mtm);
    // In the menu bar only, like a tray program.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = Delegate::alloc(mtm).set_ivars(());
    // SAFETY: NSObject's init.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

/// Two copies would both record and both paste.
fn only_one(paths: &Paths) -> Option<File> {
    let Ok(f) = File::create(paths.state.join("voice-in.lock")) else {
        return File::open("/dev/null").ok();
    };
    // SAFETY: the descriptor is open for as long as `f` lives.
    let free = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    free.then_some(f)
}
