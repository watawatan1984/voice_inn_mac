//! The app being typed into: what it is, and putting the text there.

use crate::log::{info, warning};
use crate::perm;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardTypeString, NSRunningApplication,
    NSWorkspace,
};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};
use objc2_foundation::NSString;
use std::ptr::NonNull;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub pid: i32,
    pub name: String,
    pub bundle_id: Option<String>,
}

pub fn frontmost() -> Option<Target> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    Some(Target {
        pid: app.processIdentifier(),
        name: app.localizedName().map(|n| n.to_string()).unwrap_or_default(),
        bundle_id: app.bundleIdentifier().map(|b| b.to_string()),
    })
}

fn element(pid: i32) -> CFRetained<AXUIElement> {
    // SAFETY: any number is allowed; a wrong one makes later calls fail.
    unsafe {
        let e = AXUIElement::new_application(pid);
        // An app that hangs would otherwise block the caller for six seconds.
        e.set_messaging_timeout(0.5);
        e
    }
}

fn attribute(e: &AXUIElement, name: &str) -> Result<CFRetained<CFType>, AXError> {
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: `value` is a valid place for the result, which we then own.
    unsafe {
        let r = e.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value));
        if r != AXError::Success {
            return Err(r);
        }
        NonNull::new(value.cast_mut()).map(|v| CFRetained::from_raw(v)).ok_or(AXError::NoValue)
    }
}

/// The title of the window in front. Talks to the other app, so call it from a
/// background thread. With "Ask First" on macOS 27.3 this is also what brings
/// up the system's question, while the user is still speaking.
pub fn window_title(pid: i32) -> Option<String> {
    let app = element(pid);
    let window =
        attribute(&app, "AXFocusedWindow").or_else(|_| attribute(&app, "AXMainWindow")).ok()?;
    let window = window.downcast::<AXUIElement>().ok()?;
    // SAFETY: the window element is valid.
    unsafe { window.set_messaging_timeout(0.5) };
    let title = attribute(&window, "AXTitle").ok()?.downcast::<CFString>().ok()?;
    Some(title.to_string()).filter(|t| !t.trim().is_empty())
}

/// The text selected in the app. Not every app tells.
pub fn selected_text(pid: i32) -> Option<String> {
    let focus = attribute(&element(pid), "AXFocusedUIElement").ok()?;
    let focus = focus.downcast::<AXUIElement>().ok()?;
    // SAFETY: the element is valid.
    unsafe { focus.set_messaging_timeout(1.0) };
    let text = attribute(&focus, "AXSelectedText").ok()?.downcast::<CFString>().ok()?;
    Some(text.to_string())
}

/// Which state of the clipboard this is. Any change gives a new number.
pub fn clipboard() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

pub fn copy(text: &str) {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: a constant string exported by AppKit.
    if !board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString }) {
        warning!("could not write to the clipboard");
    }
}

/// In a terminal a line break can start a command.
pub fn is_terminal(t: &Target) -> bool {
    const TERMINALS: [&str; 10] = [
        "com.apple.terminal",
        "com.googlecode.iterm2",
        "com.mitchellh.ghostty",
        "com.github.wez.wezterm",
        "net.kovidgoyal.kitty",
        "org.alacritty",
        "io.alacritty",
        "co.zeit.hyper",
        "org.tabby",
        "com.raphaelamorim.rio",
    ];
    let id = t.bundle_id.as_deref().unwrap_or("").to_lowercase();
    // Warp has one identifier per release channel.
    TERMINALS.contains(&id.as_str()) || id.starts_with("dev.warp.")
}

fn running(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).filter(|a| !a.isTerminated())
}

pub fn is_frontmost(pid: i32) -> bool {
    frontmost().is_some_and(|t| t.pid == pid)
}

/// Brings the app back in front. `false` when it has quit.
pub fn activate(pid: i32) -> bool {
    let Some(app) = running(pid) else { return false };
    app.activateWithOptions(NSApplicationActivationOptions::empty());
    // Since macOS 14 a background app's request may be ignored. Setting the
    // attribute through Accessibility is not.
    // SAFETY: a boolean is the documented type of this attribute.
    unsafe {
        element(pid)
            .set_attribute_value(&CFString::from_static_str("AXFrontmost"), CFBoolean::new(true));
    }
    true
}

/// Whether the keystroke would arrive. Only macOS 27.3's per-app permission
/// needs the closer look: under "Ask First" an app counts as allowed while
/// everything sent to it is still being dropped.
pub fn may_paste(target: Option<&Target>) -> bool {
    let id = target.and_then(|t| t.bundle_id.as_deref());
    if !perm::may_paste_into(id) {
        return false;
    }
    if perm::paste_access() == perm::Access::Granted {
        return true;
    }
    let Some(t) = target else { return false };
    attribute(&element(t.pid), "AXRole") != Err(AXError::APIDisabled)
}

/// Presses ⌘V.
pub fn press_paste() {
    const KEY_V: u16 = 9;
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState);
    for down in [true, false] {
        let Some(e) = CGEvent::new_keyboard_event(source.as_deref(), KEY_V, down) else {
            warning!("could not create the paste keystroke");
            return;
        };
        // Exactly Command, whatever else is being held at this moment.
        CGEvent::set_flags(Some(&e), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&e));
    }
    info!("pasted");
}
