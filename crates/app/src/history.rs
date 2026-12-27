//! The last fifty results, with search and copy. Also a tab in the settings.

use crate::app::{self, App};
use crate::target;
use crate::ui::{Actions, Page, Table, TextArea, Win};
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::NSTextField;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use voice_in_core::config::Config;
use voice_in_core::history::{self, Item};

pub struct HistoryList(Rc<Inner>);

struct Inner {
    path: PathBuf,
    search: Retained<NSTextField>,
    table: Table,
    detail: TextArea,
    all: RefCell<Vec<Item>>,
    shown: RefCell<Vec<Item>>,
    empty: String,
    kinds: (String, String),
    error_label: String,
}

impl HistoryList {
    pub fn add(p: &mut Page, cfg: &Config, table_h: f64, detail_h: f64) -> Self {
        let search = p.field(&cfg.t("history_search"), "", &cfg.t("history_search_ph"));
        let columns = [
            (cfg.t("history_col_time"), 175.0),
            (cfg.t("history_col_provider"), 120.0),
            (cfg.t("history_col_type"), 70.0),
            (cfg.t("history_col_preview"), 380.0),
        ];
        let table = p.table(&columns, table_h, false);
        let detail = p.text_area("", detail_h, false);
        let inner = Rc::new(Inner {
            path: cfg.paths.history_file(),
            search,
            table,
            detail,
            all: RefCell::default(),
            shown: RefCell::default(),
            empty: cfg.t("history_no_history"),
            kinds: (cfg.t("kind_text"), cfg.t("kind_error")),
            error_label: cfg.t("kind_error"),
        });
        // Weak, or the table and its closure would keep each other alive.
        let weak = Rc::downgrade(&inner);
        inner.table.on_select(move || {
            if let Some(i) = weak.upgrade() {
                i.show_detail();
            }
        });
        let weak = Rc::downgrade(&inner);
        p.on_typing(&inner.search.clone(), move || {
            if let Some(i) = weak.upgrade() {
                i.filter();
            }
        });
        let list = Self(inner);
        list.reload();
        list
    }

    pub fn reload(&self) {
        *self.0.all.borrow_mut() = history::load(&self.0.path);
        self.0.filter();
    }

    pub fn copy_button(&self, p: &mut Page, cfg: &Config) -> Retained<objc2_app_kit::NSButton> {
        let weak = Rc::downgrade(&self.0);
        p.button(&cfg.t("history_copy"), move || {
            if let Some(i) = weak.upgrade() {
                i.copy();
            }
        })
    }
}

impl Inner {
    fn filter(&self) {
        let q = self.search.stringValue().to_string();
        let shown: Vec<Item> =
            self.all.borrow().iter().filter(|i| i.matches(&q)).cloned().collect();
        let rows = shown
            .iter()
            .map(|i| {
                let kind = if i.is_text() { &self.kinds.0 } else { &self.kinds.1 };
                vec![i.created_at.clone(), i.provider.clone(), kind.clone(), i.preview()]
            })
            .collect();
        *self.shown.borrow_mut() = shown;
        self.table.set_rows(rows);
        if !self.shown.borrow().is_empty() {
            self.table.select(0);
        }
        self.show_detail();
    }

    fn selected(&self) -> Option<Item> {
        self.shown.borrow().get(self.table.selected()?).cloned()
    }

    fn show_detail(&self) {
        let Some(i) = self.selected() else { return self.detail.set(&self.empty) };
        let error = if i.is_text() { String::new() } else { format!("{}:\n", self.error_label) };
        self.detail.set(&format!("{}  [{}]\n\n{error}{}", i.created_at, i.provider, i.body()));
    }

    fn copy(&self) {
        if let Some(i) = self.selected().filter(|i| !i.body().is_empty()) {
            target::copy(i.body());
        }
    }
}

pub struct HistoryWindow {
    pub win: Win,
    list: HistoryList,
    _actions: Actions,
}

impl HistoryWindow {
    pub fn new(a: &App) -> Self {
        let cfg = a.cfg.borrow();
        let mut p = Page::new(a.mtm, 800.0, 100.0);
        let list = HistoryList::add(&mut p, &cfg, 210.0, 200.0);
        let copy = list.copy_button(&mut p, &cfg);
        let close = p.button(&cfg.t("history_close"), || {
            app::with(|a| a.with_history(|w| w.win.window.close()));
        });
        p.buttons(&[&copy, &close]);
        let (view, actions) = p.finish();
        let size = view.frame().size;
        let win = Win::new(a.mtm, &cfg.t("history_title"), (size.width, size.height), || {
            app::later(0, |a| a.close_windows());
        });
        win.window.setContentView(Some(&view));
        Self { win, list, _actions: actions }
    }

    pub fn reload(&self) {
        self.list.reload();
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        self.win.show(mtm);
    }
}
