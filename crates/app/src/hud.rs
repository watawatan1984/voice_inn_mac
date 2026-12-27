//! A short message next to the floating button. Stands in for the desktop
//! notifications of the Python version, which on a Mac need a permission of
//! their own.

use crate::overlay::floating_panel;
use crate::ui::rect;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;

const WIDTH: f64 = 280.0;
const PAD: f64 = 12.0;

#[derive(Default)]
pub struct Hud {
    panel: RefCell<Option<Retained<NSPanel>>>,
    turn: std::cell::Cell<u64>,
    text: RefCell<String>,
}

impl Hud {
    /// Shows a message and returns its number, for [`Self::hide`].
    pub fn show(&self, mtm: MainThreadMarker, text: &str, near: NSRect) -> u64 {
        let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
        label.setTextColor(Some(&NSColor::whiteColor()));
        label.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        label.setSelectable(false);
        let inner = WIDTH - 2.0 * PAD;
        label.setPreferredMaxLayoutWidth(inner);
        let h = label.sizeThatFits(NSSize::new(inner, 1000.0)).height.ceil();
        let size = NSSize::new(WIDTH, h + 2.0 * PAD);

        // Above the button if there is room, and always fully on the screen.
        let mut x = near.max().x - size.width;
        let mut y = near.max().y + 8.0;
        let center = NSPoint::new(near.mid().x, near.mid().y);
        let screen = NSScreen::screens(mtm).iter().find(|s| {
            let f = s.frame();
            (f.min().x..f.max().x).contains(&center.x) && (f.min().y..f.max().y).contains(&center.y)
        });
        if let Some(area) = screen.map(|s| s.visibleFrame()) {
            if y + size.height > area.max().y {
                y = near.min().y - 8.0 - size.height;
            }
            x = x.clamp(area.min().x, (area.max().x - size.width).max(area.min().x));
            y = y.clamp(area.min().y, (area.max().y - size.height).max(area.min().y));
        }

        let panel = floating_panel(mtm, NSRect::new(NSPoint::new(x, y), size));
        panel.setIgnoresMouseEvents(true);
        let back = NSView::new(mtm);
        back.setWantsLayer(true);
        if let Some(l) = back.layer() {
            let dark = NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.12, 0.12, 0.94);
            l.setBackgroundColor(Some(&dark.CGColor()));
            l.setCornerRadius(10.0);
        }
        label.setFrame(rect(PAD, PAD, inner, h));
        back.addSubview(&label);
        panel.setContentView(Some(&back));
        panel.orderFrontRegardless();
        if let Some(old) = self.panel.replace(Some(panel)) {
            old.close();
        }
        *self.text.borrow_mut() = text.to_string();
        self.turn.set(self.turn.get() + 1);
        self.turn.get()
    }

    /// Removes the message if it says just this, as a menu with that heading opens.
    pub fn hide_text(&self, text: &str) {
        if *self.text.borrow() == text {
            self.hide(self.turn.get());
        }
    }

    /// Removes the message unless a newer one has taken its place.
    pub fn hide(&self, turn: u64) {
        if turn == self.turn.get() {
            if let Some(p) = self.panel.take() {
                p.close();
            }
        }
    }
}
