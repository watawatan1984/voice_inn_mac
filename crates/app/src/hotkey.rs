//! Watches for the recording key.
//!
//! The event tap is asked for "a modifier key changed" and nothing else, so
//! letters typed anywhere never reach this program. It only listens and cannot
//! hold up or alter input.

use crate::app;
use crate::log::{info, warning};
use objc2_core_foundation::{
    kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use voice_in_core::config::HoldKey;

/// Virtual key code, the bit for exactly this key, the bit for its twin, and
/// the bit for "either of them".
fn codes(k: HoldKey) -> (i64, u64, u64, CGEventFlags) {
    const L_CTRL: u64 = 0x1;
    const L_ALT: u64 = 0x20;
    const R_ALT: u64 = 0x40;
    const R_CTRL: u64 = 0x2000;
    const L_CMD: u64 = 0x8;
    const R_CMD: u64 = 0x10;
    match k {
        HoldKey::AltL => (58, L_ALT, R_ALT, CGEventFlags::MaskAlternate),
        HoldKey::AltR => (61, R_ALT, L_ALT, CGEventFlags::MaskAlternate),
        HoldKey::CtrlL => (59, L_CTRL, R_CTRL, CGEventFlags::MaskControl),
        HoldKey::CtrlR => (62, R_CTRL, L_CTRL, CGEventFlags::MaskControl),
        HoldKey::CmdR => (54, R_CMD, L_CMD, CGEventFlags::MaskCommand),
    }
}

/// `Some(true)` for down, `Some(false)` for up, `None` for another key.
pub fn change(key: HoldKey, code: i64, flags: CGEventFlags) -> Option<bool> {
    let (want, own, twin, either) = codes(key);
    if code != want {
        return None;
    }
    let bits = flags.0;
    // Events made by other software often carry only the general bit.
    Some(if bits & (own | twin) != 0 { bits & own != 0 } else { flags.contains(either) })
}

/// Whether the key still counts as held. A key-up can get lost, for instance
/// when the screen locks or a password field takes over the keyboard.
pub fn still_down(key: HoldKey) -> bool {
    let state = CGEventSourceStateID::CombinedSessionState;
    CGEventSource::flags_state(state).contains(codes(key).3)
}

/// How many ordinary keys and mouse clicks there were since the Mac started. The
/// system only tells the number, not which keys or where.
pub fn keys_pressed() -> u32 {
    let state = CGEventSourceStateID::CombinedSessionState;
    let count = |kind| CGEventSource::counter_for_event_type(state, kind);
    count(CGEventType::KeyDown).wrapping_add(count(CGEventType::LeftMouseDown))
}

pub struct Hotkey {
    tap: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

impl Hotkey {
    /// `None` until Input Monitoring is allowed.
    pub fn install() -> Option<Self> {
        let mask = 1u64 << CGEventType::FlagsChanged.0;
        // SAFETY: `on_event` has the signature a tap needs and uses no user data.
        let tap = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::ListenOnly,
                mask,
                Some(on_event),
                std::ptr::null_mut(),
            )
        }?;
        let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0)?;
        // SAFETY: a constant string exported by CoreFoundation.
        CFRunLoop::main()?.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&tap, true);
        info!("listening for the recording key");
        Some(Self { tap, source })
    }

    pub fn is_enabled(&self) -> bool {
        CGEvent::tap_is_enabled(&self.tap)
    }

    pub fn enable(&self) {
        CGEvent::tap_enable(&self.tap, true);
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        self.source.invalidate();
        self.tap.invalidate();
    }
}

unsafe extern "C-unwind" fn on_event(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: the system passes a valid event for the duration of the call.
    let e = unsafe { event.as_ref() };
    if kind == CGEventType::FlagsChanged {
        let code = CGEvent::integer_value_field(Some(e), CGEventField::KeyboardEventKeycode);
        let flags = CGEvent::flags(Some(e));
        app::with(|a| a.key_event(code, flags));
    } else if kind == CGEventType::TapDisabledByTimeout
        || kind == CGEventType::TapDisabledByUserInput
    {
        warning!("the key listener was switched off by the system; switching it on again");
        app::with(|a| a.reenable_hotkey());
    }
    event.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_left_from_right() {
        let f = |b: u64| CGEventFlags(b);
        let alt = CGEventFlags::MaskAlternate.0;
        assert_eq!(change(HoldKey::AltL, 58, f(alt | 0x20)), Some(true));
        assert_eq!(change(HoldKey::AltL, 58, f(0)), Some(false));
        assert_eq!(change(HoldKey::AltL, 61, f(alt | 0x40)), None);
        // Left goes up while right is still held: "either" stays set.
        assert_eq!(change(HoldKey::AltL, 58, f(alt | 0x40)), Some(false));
        // No left/right detail at all.
        assert_eq!(change(HoldKey::AltR, 61, f(alt)), Some(true));
        let cmd = CGEventFlags::MaskCommand.0;
        assert_eq!(change(HoldKey::CmdR, 54, f(cmd | 0x10)), Some(true));
        assert_eq!(change(HoldKey::CmdR, 54, f(cmd | 0x8)), Some(false));
        assert_eq!(change(HoldKey::CmdR, 55, f(cmd | 0x8)), None);
        assert_eq!(change(HoldKey::CtrlR, 62, f(CGEventFlags::MaskControl.0 | 0x2000)), Some(true));
    }
}
