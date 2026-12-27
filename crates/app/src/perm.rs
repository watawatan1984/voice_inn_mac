//! The three permissions macOS asks for.
//!
//! * Microphone.
//! * Input Monitoring, to notice the recording key.
//! * Accessibility, to press ⌘V in another app. macOS 27.3 renamed it to
//!   "System & App Protection Override" and lets people allow single apps, so
//!   "is it allowed?" has to be asked per app from there on.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, Bool};
use objc2_application_services::AXIsProcessTrustedWithOptions;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_graphics::{CGPreflightListenEventAccess, CGRequestListenEventAccess};
use objc2_foundation::{NSBundle, NSString};
use std::ffi::CStr;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Granted,
    /// Since macOS 27.3: some apps are allowed, but not all.
    Partial,
    Denied,
}

// ---- Accessibility --------------------------------------------------------

unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: &'static CFString;
}

/// Constants that exist from macOS 27.3 on, looked up so that the app also
/// starts on older systems.
fn symbol(name: &CStr) -> Option<&'static CFString> {
    // SAFETY: both names are `extern CFStringRef const` in Apple's
    // AXUIElement.h: a pointer to a constant that is never released.
    unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()).cast::<*const CFString>();
        p.as_ref().and_then(|s| s.as_ref())
    }
}

struct PerApp {
    option: &'static CFString,
    all: &'static CFString,
}

fn per_app() -> Option<PerApp> {
    Some(PerApp {
        option: symbol(c"kAXTrustedCheckOptionTargetBundleIdentifier")?,
        all: symbol(c"kAXTrustedCheckTargetAllApplications")?,
    })
}

pub fn has_per_app_access() -> bool {
    per_app().is_some()
}

fn trusted(target: Option<(&CFString, &CFString)>, prompt: bool) -> bool {
    // SAFETY: a constant string exported by ApplicationServices.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let mut keys: Vec<&CFString> = vec![prompt_key];
    let mut values: Vec<&CFType> = vec![CFBoolean::new(prompt)];
    if let Some((k, v)) = target {
        keys.push(k);
        values.push(v);
    }
    let options: CFRetained<CFDictionary<CFString, CFType>> =
        CFDictionary::from_slices(&keys, &values);
    // SAFETY: keys and values have the types the header documents.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

/// Whether pasting is allowed everywhere, in some apps, or nowhere.
pub fn paste_access() -> Access {
    match per_app() {
        None if trusted(None, false) => Access::Granted,
        None => Access::Denied,
        Some(p) if trusted(Some((p.option, p.all)), false) => Access::Granted,
        // True as soon as one app is allowed.
        Some(_) if trusted(None, false) => Access::Partial,
        Some(_) => Access::Denied,
    }
}

/// Whether pasting into one app is allowed.
pub fn may_paste_into(bundle_id: Option<&str>) -> bool {
    match (paste_access(), per_app(), bundle_id) {
        (Access::Granted, _, _) => true,
        (Access::Partial, Some(p), Some(id)) => {
            trusted(Some((p.option, &CFString::from_str(id))), false)
        }
        _ => false,
    }
}

pub fn request_paste() {
    let p = per_app();
    trusted(p.as_ref().map(|p| (p.option, p.all)), true);
    open_settings("Privacy_Accessibility");
}

// ---- Input Monitoring -----------------------------------------------------

pub fn input_access() -> Access {
    if CGPreflightListenEventAccess() {
        Access::Granted
    } else {
        Access::Denied
    }
}

pub fn request_input() {
    if !CGRequestListenEventAccess() {
        open_settings("Privacy_ListenEvent");
    }
}

// ---- Microphone -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mic {
    NotAsked,
    Denied,
    Granted,
}

/// AVFoundation is loaded only when someone asks, because linking it would add
/// to the memory the app uses all day.
fn capture_device() -> Option<&'static AnyClass> {
    if AnyClass::get(c"AVCaptureDevice").is_none() {
        let path = NSString::from_str("/System/Library/Frameworks/AVFoundation.framework");
        // SAFETY: loads a system framework.
        let _ = NSBundle::bundleWithPath(&path).map(|b| unsafe { b.load() });
    }
    AnyClass::get(c"AVCaptureDevice")
}

/// The value of `AVMediaTypeAudio`.
fn audio() -> Retained<NSString> {
    NSString::from_str("soun")
}

pub fn mic_access() -> Mic {
    let Some(class) = capture_device() else { return Mic::Granted };
    // SAFETY: +[AVCaptureDevice authorizationStatusForMediaType:] returns NSInteger.
    let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: &*audio()] };
    match status {
        0 => Mic::NotAsked,
        3 => Mic::Granted,
        _ => Mic::Denied,
    }
}

pub fn request_mic() {
    if mic_access() != Mic::NotAsked {
        return open_settings("Privacy_Microphone");
    }
    let Some(class) = capture_device() else { return };
    let done = block2::RcBlock::new(|_: Bool| {});
    // SAFETY: the completion handler takes a BOOL and is copied by the callee.
    unsafe {
        let _: () =
            msg_send![class, requestAccessForMediaType: &*audio(), completionHandler: &*done];
    }
}

fn open_settings(pane: &str) {
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
    let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn().map(|mut c| {
        std::thread::spawn(move || c.wait());
    });
}
