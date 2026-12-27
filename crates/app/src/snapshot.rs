//! Built only for tests: draws every window into a PNG file and quits.

use crate::app::{self, App};
use crate::assist_tab::AssistTab;
use crate::menu::Command;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::path::PathBuf;

pub fn run_if_asked() {
    let Some(dir) = std::env::var_os("VOICEIN_SNAPSHOT_DIR").map(PathBuf::from) else { return };
    let _ = std::fs::create_dir_all(&dir);
    app::later(1500, move |a| {
        for c in [Command::Setup, Command::Settings, Command::History, Command::Permissions] {
            a.command(c);
        }
        step(dir, 0);
    });
}

fn step(dir: PathBuf, n: usize) {
    app::later(400, move |a| {
        let more = take(a, &dir, n);
        if more {
            step(dir, n + 1);
        } else {
            a.command(Command::Quit);
        }
    });
}

/// Each round first saves what the previous one put on screen.
fn take(a: &'static App, dir: &std::path::Path, n: usize) -> bool {
    match n {
        0..=7 => {
            a.with_wizard(|w| w.go(a, n));
            a.with_wizard(|w| save(&w.win.window, dir, &format!("wizard-{n}")));
        }
        8..=14 => a.with_settings(|s| {
            s.select_tab(n - 8);
            if n == 13 {
                s.assist.example(a);
                import(&mut s.assist, a, dir);
            }
            save(&s.win.window, dir, &format!("settings-{}", n - 8));
        }),
        15 => a.with_history(|h| save(&h.win.window, dir, "history")),
        16 => a.with_permissions(|p| save(&p.win.window, dir, "permissions")),
        _ => return false,
    }
    true
}

fn save(w: &NSWindow, dir: &std::path::Path, name: &str) {
    let Some(v) = w.contentView() else { return };
    v.layoutSubtreeIfNeeded();
    v.displayIfNeeded();
    let bounds = v.bounds();
    let Some(rep) = v.bitmapImageRepForCachingDisplayInRect(bounds) else { return };
    v.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    // SAFETY: no properties are passed.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    if let Some(png) = png {
        let _ = std::fs::write(dir.join(format!("{name}.png")), png.to_vec());
    }
}

/// Takes over a file from Raycast and writes down what the user would be told,
/// and what would be saved.
fn import(tab: &mut AssistTab, a: &App, dir: &std::path::Path) {
    let Some(file) = std::env::var_os("VOICEIN_SNAPSHOT_IMPORT") else { return };
    let Ok(found) = voice_in_core::raycast::import(file.as_ref()) else { return };
    let told = tab.take_over(&a.cfg.borrow(), found);
    let _ = std::fs::write(dir.join("import.txt"), format!("{told}\n{}\n", tab.value()));
}
