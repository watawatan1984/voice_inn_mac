//! The round floating button that shows what is going on.

use crate::app;
use crate::ui::{rect, rgb, rgba};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::{
    kCAMediaTimingFunctionEaseInEaseOut, CABasicAnimation, CAMediaTiming, CAMediaTimingFunction,
};
use std::cell::Cell;
use voice_in_core::config::{Ai, Speech};
use voice_in_core::session::Status;

const SIZE: f64 = 60.0;
const IDLE_ALPHA: f64 = 0.85;
const HOVER_ALPHA: f64 = 0.95;

struct Look {
    emoji: &'static str,
    top: u32,
    bottom: u32,
    alpha: f64,
    border: u32,
}

/// Who is at work, as the colour of the ring: the AI that polishes, or else
/// whoever recognizes speech. Grey means that nothing leaves this Mac.
pub fn color_of(speech: Speech, ai: Option<Ai>) -> u32 {
    match (ai, speech) {
        (Some(Ai::Gemini), _) => 0x4285f4,
        (Some(Ai::OpenRouter), _) => 0x14b8a6,
        (Some(Ai::Nvidia), _) => 0x76b900,
        (None, Speech::Groq) => 0xf55036,
        (None, Speech::Local) => 0x888888,
    }
}

fn look(status: Status, ring: u32, assist: bool) -> Look {
    let l = |emoji, top, bottom, border| Look { emoji, top, bottom, border, alpha: 0.94 };
    match status {
        Status::Idle => {
            Look { emoji: "🎤", top: 0x3c3c3c, bottom: 0x282828, alpha: 0.86, border: ring }
        }
        Status::Recording if assist => l("✨", 0x7c3aed, 0x5b21b6, 0xa78bfa),
        Status::Recording => l("🎙️", 0xdc143c, 0xb40a28, 0xff6b6b),
        Status::Processing => l("⏳", 0xffc107, 0xe6aa00, 0xffd93d),
        Status::Success => l("✅", 0x2ecc71, 0x23a05a, 0x4ade80),
        Status::Error => l("❌", 0xb00020, 0x8c0014, 0xef4444),
    }
}

pub struct ViewState {
    status: Cell<Status>,
    ring: Cell<u32>,
    /// Whether a recording is a request in assist mode.
    assist: Cell<bool>,
    /// Pointer position inside the button while it is being dragged.
    grab: Cell<Option<NSPoint>>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ViewState]
    #[name = "VoiceInOverlayView"]
    struct OverlayView;

    impl OverlayView {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let s = self.ivars();
            let l = look(s.status.get(), s.ring.get(), s.assist.get());
            draw_button(&l, self.bounds());
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.ivars().grab.set(Some(e.locationInWindow()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _: &NSEvent) {
            let (Some(g), Some(w)) = (self.ivars().grab.get(), self.window()) else { return };
            let m = NSEvent::mouseLocation();
            w.setFrameOrigin(NSPoint::new(m.x - g.x, m.y - g.y));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {
            if self.ivars().grab.take().is_some() {
                app::with(|a| a.overlay_moved());
            }
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for(&self, _: &NSEvent) -> Option<Retained<NSMenu>> {
            let mut menu = None;
            app::with(|a| menu = Some(a.context_menu()));
            menu
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) {
            self.hover(HOVER_ALPHA);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            self.hover(IDLE_ALPHA);
        }
    }
);

impl OverlayView {
    fn hover(&self, alpha: f64) {
        if self.ivars().status.get() == Status::Idle {
            if let Some(w) = self.window() {
                w.setAlphaValue(alpha);
            }
        }
    }
}

fn draw_button(l: &Look, bounds: NSRect) {
    let (w, h) = (bounds.size.width, bounds.size.height);
    let circle = NSBezierPath::bezierPathWithOvalInRect(rect(1.0, 1.0, w - 2.0, h - 2.0));
    if let Some(g) = NSGradient::initWithStartingColor_endingColor(
        NSGradient::alloc(),
        &rgba(l.bottom, l.alpha),
        &rgba(l.top, l.alpha),
    ) {
        g.drawInBezierPath_angle(&circle, 90.0);
    }
    rgb(l.border).setStroke();
    circle.setLineWidth(2.0);
    circle.stroke();
    draw_centered(l.emoji, w * 26.0 / 60.0, bounds);
}

pub fn draw_centered(text: &str, size: f64, bounds: NSRect) {
    let font = NSFont::systemFontOfSize(size);
    // SAFETY: the value has the type this attribute requires.
    let attributes = unsafe {
        NSDictionary::<NSAttributedStringKey, AnyObject>::from_slices(
            &[NSFontAttributeName],
            &[&*font as &AnyObject],
        )
    };
    let s = NSString::from_str(text);
    // SAFETY: as above.
    unsafe {
        let used = s.sizeWithAttributes(Some(&attributes));
        let p = NSPoint::new(
            bounds.origin.x + (bounds.size.width - used.width) / 2.0,
            bounds.origin.y + (bounds.size.height - used.height) / 2.0,
        );
        s.drawAtPoint_withAttributes(p, Some(&attributes));
    }
}

pub struct Overlay {
    panel: Retained<NSPanel>,
    view: Retained<OverlayView>,
}

/// A small window that never takes the keyboard away from the app in use, and
/// that shows on every desktop and over full-screen apps.
pub fn floating_panel(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSPanel> {
    let p = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: AppKit must not release a window that is also owned here.
    unsafe { p.setReleasedWhenClosed(false) };
    p.setLevel(NSStatusWindowLevel);
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setHidesOnDeactivate(false);
    p.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    p
}

impl Overlay {
    pub fn new(mtm: MainThreadMarker, ring: u32, pos: Option<(f64, f64)>, tip: &str) -> Self {
        let panel = floating_panel(mtm, rect(0.0, 0.0, SIZE, SIZE));
        panel.setHasShadow(false);
        let view = OverlayView::alloc(mtm).set_ivars(ViewState {
            status: Cell::new(Status::Idle),
            ring: Cell::new(ring),
            assist: Cell::new(false),
            grab: Cell::new(None),
        });
        // SAFETY: NSView's designated initializer.
        let view: Retained<OverlayView> =
            unsafe { msg_send![super(view), initWithFrame: rect(0.0, 0.0, SIZE, SIZE)] };
        view.setWantsLayer(true);
        // SAFETY: the owner is the view itself, which outlives its own area.
        unsafe {
            let area = NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveAlways
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&view),
                None,
            );
            view.addTrackingArea(&area);
        }
        panel.setContentView(Some(&view));
        let o = Self { panel, view };
        o.set_tip(tip);
        o.place(pos);
        o.panel.setAlphaValue(IDLE_ALPHA);
        o.panel.orderFrontRegardless();
        o
    }

    pub fn set_tip(&self, tip: &str) {
        self.view.setToolTip(Some(&NSString::from_str(tip)));
    }

    /// Puts the button where it was left, or in the bottom right corner when
    /// that place is not on any connected screen.
    pub fn place(&self, pos: Option<(f64, f64)>) {
        let mtm = self.panel.mtm();
        let screens = NSScreen::screens(mtm);
        // The first screen is the one with the menu bar; coordinates start there.
        let Some(main) = screens.firstObject() else { return };
        let top = main.frame().size.height;
        if let Some((x, y)) = pos {
            let origin = NSPoint::new(x, top - y - SIZE);
            let center = NSPoint::new(origin.x + SIZE / 2.0, origin.y + SIZE / 2.0);
            let visible = screens.iter().any(|s| {
                let f = s.frame();
                (f.min().x..f.max().x).contains(&center.x)
                    && (f.min().y..f.max().y).contains(&center.y)
            });
            if visible {
                return self.panel.setFrameOrigin(origin);
            }
        }
        let area = main.visibleFrame();
        self.panel.setFrameOrigin(NSPoint::new(area.max().x - SIZE - 20.0, area.min().y + 50.0));
    }

    /// Top-left corner from the top left of the main screen, as saved.
    pub fn position(&self) -> (i64, i64) {
        let top = NSScreen::screens(self.panel.mtm())
            .firstObject()
            .map_or(0.0, |s| s.frame().size.height);
        let o = self.panel.frame().origin;
        (o.x.round() as i64, (top - o.y - SIZE).round() as i64)
    }

    pub fn frame(&self) -> NSRect {
        self.panel.frame()
    }

    pub fn is_visible(&self) -> bool {
        self.panel.isVisible()
    }

    pub fn toggle_visible(&self) {
        if self.panel.isVisible() {
            self.panel.orderOut(None);
        } else {
            self.panel.orderFrontRegardless();
        }
    }

    pub fn set_ring(&self, color: u32) {
        self.view.ivars().ring.set(color);
        self.view.setNeedsDisplay(true);
    }

    pub fn show(&self, status: Status, assist: bool) {
        self.view.ivars().assist.set(assist);
        self.view.ivars().status.set(status);
        self.view.setNeedsDisplay(true);
        let idle = status == Status::Idle;
        self.panel.setAlphaValue(if idle { IDLE_ALPHA } else { 1.0 });
        let Some(layer) = self.view.layer() else { return };
        let key = ns_string!("pulse");
        if status != Status::Recording {
            return layer.removeAnimationForKey(key);
        }
        // Runs inside the window server, so pulsing costs this app nothing.
        let a = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
        // SAFETY: opacity is a number; the timing name is a system constant.
        unsafe {
            a.setFromValue(Some(&NSNumber::new_f64(IDLE_ALPHA)));
            a.setToValue(Some(&NSNumber::new_f64(1.0)));
            a.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(
                kCAMediaTimingFunctionEaseInEaseOut,
            )));
        }
        a.setDuration(0.8);
        a.setAutoreverses(true);
        a.setRepeatCount(f32::INFINITY);
        layer.addAnimation_forKey(&a, Some(key));
    }
}
