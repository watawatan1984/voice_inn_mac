//! The menu bar icon and its menu, the button's own menu, and the hidden main
//! menu that makes ⌘C and ⌘V work in text fields.

use crate::ai_form::{polish_choices, polish_name, speech_name};
use crate::app;
use crate::assist;
use crate::overlay::draw_centered;
use crate::ui::{rect, rgb};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use voice_in_core::config::{Ai, Config, Speech};
use voice_in_core::session::Status;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(isize)]
pub enum Command {
    SpeechGroq = 1,
    SpeechLocal,
    PolishOff,
    PolishGemini,
    PolishOpenRouter,
    PolishNvidia,
    Setup,
    Settings,
    History,
    ShowHide,
    Permissions,
    Relaunch,
    Quit,
}

const COMMANDS: [Command; 13] = [
    Command::SpeechGroq,
    Command::SpeechLocal,
    Command::PolishOff,
    Command::PolishGemini,
    Command::PolishOpenRouter,
    Command::PolishNvidia,
    Command::Setup,
    Command::Settings,
    Command::History,
    Command::ShowHide,
    Command::Permissions,
    Command::Relaunch,
    Command::Quit,
];

/// Numbers from here on are choices in a menu made by [`offer`].
const PICK: isize = 10_000;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VoiceInMenuTarget"]
    pub struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            // Scripts that can be stopped carry their number, made negative.
            if let Some(group) = i32::try_from(item.tag()).ok().filter(|t| *t < 0) {
                return assist::stop(-group);
            }
            if let Some(i) = item.tag().checked_sub(PICK).and_then(|i| usize::try_from(i).ok()) {
                return app::later(0, move |a| a.picked(i));
            }
            if let Some(c) = COMMANDS.into_iter().find(|c| *c as isize == item.tag()) {
                // Afterwards, so the menu is fully closed before a window opens.
                app::later(0, move |a| a.command(c));
            }
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}

    unsafe impl NSMenuDelegate for MenuTarget {
        // Built each time it opens, so it always shows the current state.
        #[unsafe(method(menuNeedsUpdate:))]
        fn update(&self, menu: &NSMenu) {
            menu.removeAllItems();
            app::with(|a| a.fill_tray_menu(menu));
        }
    }
);

impl MenuTarget {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    fn add(&self, menu: &NSMenu, title: &str, c: Command) -> Retained<NSMenuItem> {
        self.add_tag(menu, title, c as isize)
    }

    fn add_tag(&self, menu: &NSMenu, title: &str, tag: isize) -> Retained<NSMenuItem> {
        let item = plain(self.mtm(), title);
        item.setTag(tag);
        // SAFETY: `choose:` takes the item; the app keeps this object forever.
        unsafe {
            item.setTarget(Some(self));
            item.setAction(Some(sel!(choose:)));
        }
        menu.addItem(&item);
        item
    }
}

fn plain(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item
}

fn separator(menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(menu.mtm()));
}

pub fn fill_tray(menu: &NSMenu, t: &MenuTarget, cfg: &Config, permissions_missing: bool) {
    let scripts = assist::running();
    for (group, name) in &scripts {
        t.add_tag(menu, &cfg.tr("assist_stop", &[("name", name)]), -(*group as isize));
    }
    if !scripts.is_empty() {
        separator(menu);
    }
    let heading = |key: &str| {
        let item = plain(menu.mtm(), &cfg.t(key));
        item.setEnabled(false);
        menu.addItem(&item);
    };
    let choice = |name: &str, c: Command, on: bool| {
        let item = t.add(menu, name, c);
        item.setIndentationLevel(1);
        if on {
            item.setState(NSControlStateValueOn);
        }
    };
    heading("menu_speech");
    for s in Speech::ALL {
        let c = match s {
            Speech::Groq => Command::SpeechGroq,
            Speech::Local => Command::SpeechLocal,
        };
        choice(&speech_name(cfg, s), c, s == cfg.speech());
    }
    separator(menu);
    heading("menu_polish");
    for ai in polish_choices() {
        let c = match ai {
            None => Command::PolishOff,
            Some(Ai::Gemini) => Command::PolishGemini,
            Some(Ai::OpenRouter) => Command::PolishOpenRouter,
            Some(Ai::Nvidia) => Command::PolishNvidia,
        };
        choice(&polish_name(cfg, ai), c, ai == cfg.ai());
    }
    separator(menu);
    if permissions_missing {
        t.add(menu, &cfg.t("tray_permissions"), Command::Permissions);
        t.add(menu, &cfg.t("tray_relaunch"), Command::Relaunch);
        separator(menu);
    }
    t.add(menu, &cfg.t("tray_setup"), Command::Setup);
    t.add(menu, &cfg.t("tray_settings"), Command::Settings);
    t.add(menu, &cfg.t("tray_history"), Command::History);
    separator(menu);
    t.add(menu, &cfg.t("tray_show_hide"), Command::ShowHide);
    t.add(menu, &cfg.t("tray_quit"), Command::Quit);
}

pub fn context(t: &MenuTarget, cfg: &Config) -> Retained<NSMenu> {
    let menu = NSMenu::new(t.mtm());
    t.add(&menu, &cfg.t("ctx_setup"), Command::Setup);
    t.add(&menu, &cfg.t("ctx_settings"), Command::Settings);
    t.add(&menu, &cfg.t("ctx_history"), Command::History);
    separator(&menu);
    t.add(&menu, &cfg.t("ctx_quit"), Command::Quit);
    menu
}

/// Opens a menu to choose from, with its top left corner at `at`. The choice
/// goes to `App::picked` as `first` plus its place in the list. Returns when
/// the menu is closed.
pub fn offer(t: &MenuTarget, title: &str, items: &[String], first: usize, at: NSPoint) {
    let menu = NSMenu::new(t.mtm());
    menu.addItem(&plain(t.mtm(), title));
    separator(&menu);
    for (i, item) in items.iter().enumerate() {
        t.add_tag(&menu, item, PICK + (first + i) as isize);
    }
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
}

/// Text fields get ⌘C, ⌘V and the like from the main menu. The app has no menu
/// bar of its own, but without this nobody could paste an API key.
pub fn install_main(mtm: MainThreadMarker, t: &MenuTarget, cfg: &Config) {
    let bar = NSMenu::new(mtm);
    let app_menu = NSMenu::new(mtm);
    let quit = t.add(&app_menu, &cfg.t("tray_quit"), Command::Quit);
    quit.setKeyEquivalent(ns_string!("q"));
    let holder = plain(mtm, "Voice In");
    holder.setSubmenu(Some(&app_menu));
    bar.addItem(&holder);

    let edit = NSMenu::new(mtm);
    edit.setTitle(&NSString::from_str(&cfg.t("edit_menu")));
    let items: [(&str, Sel, &str); 7] = [
        ("edit_undo", sel!(undo:), "z"),
        ("edit_redo", sel!(redo:), "Z"),
        ("edit_cut", sel!(cut:), "x"),
        ("edit_copy", sel!(copy:), "c"),
        ("edit_paste", sel!(paste:), "v"),
        ("edit_select_all", sel!(selectAll:), "a"),
        ("settings_close", sel!(performClose:), "w"),
    ];
    for (key, action, shortcut) in items {
        let item = plain(mtm, &cfg.t(key));
        // SAFETY: standard responder actions, sent to whatever has the focus.
        unsafe { item.setAction(Some(action)) };
        item.setKeyEquivalent(&NSString::from_str(shortcut));
        edit.addItem(&item);
    }
    let holder = plain(mtm, &cfg.t("edit_menu"));
    holder.setSubmenu(Some(&edit));
    bar.addItem(&holder);
    NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
}

pub struct Tray {
    item: Retained<NSStatusItem>,
}

impl Tray {
    pub fn new(mtm: MainThreadMarker, target: &MenuTarget) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(true);
        menu.setDelegate(Some(ProtocolObject::from_ref(target)));
        item.setMenu(Some(&menu));
        let t = Self { item };
        t.show(Status::Idle, false);
        if let Some(b) = t.item.button(mtm) {
            b.setToolTip(Some(ns_string!("Voice In")));
        }
        t
    }

    pub fn show(&self, status: Status, assist: bool) {
        let color = match status {
            Status::Idle | Status::Success => 0x2ecc71,
            Status::Recording if assist => 0x7c3aed,
            Status::Recording => 0xdc143c,
            Status::Processing => 0xffc107,
            Status::Error => 0xb00020,
        };
        let draw = block2::RcBlock::new(move |r: NSRect| -> Bool {
            rgb(color).setFill();
            NSBezierPath::bezierPathWithOvalInRect(rect(
                1.0,
                1.0,
                r.size.width - 2.0,
                r.size.height - 2.0,
            ))
            .fill();
            draw_centered("🎤", 10.0, r);
            Bool::YES
        });
        let image =
            NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(18.0, 18.0), false, &draw);
        image.setAccessibilityDescription(Some(ns_string!("Voice In")));
        let mtm = MainThreadMarker::new().expect("the menu bar is used on the main thread");
        if let Some(b) = self.item.button(mtm) {
            b.setImage(Some(&image));
        }
    }
}
