//! Thin helpers over AppKit: just the controls the three windows need.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

pub fn rgb(hex: u32) -> Retained<NSColor> {
    rgba(hex, 1.0)
}

pub fn rgba(hex: u32, alpha: f64) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((hex >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), alpha)
}

// ---- Objective-C classes --------------------------------------------------

type Handler = Box<dyn Fn()>;

define_class!(
    /// Calls a closure when a control is used.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Handler]
    #[name = "VoiceInAction"]
    pub struct Action;

    impl Action {
        #[unsafe(method(fire:))]
        fn fire(&self, _sender: Option<&AnyObject>) {
            (self.ivars())();
        }
    }
);

impl Action {
    pub fn new(mtm: MainThreadMarker, f: impl Fn() + 'static) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Box::new(f));
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// A view whose y axis points down, so pages can be laid out from the top.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VoiceInPage"]
    pub struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl Flipped {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Handler]
    #[name = "VoiceInWindowDelegate"]
    pub struct OnClose;

    unsafe impl NSObjectProtocol for OnClose {}

    unsafe impl NSWindowDelegate for OnClose {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) {
            (self.ivars())();
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Handler]
    #[name = "VoiceInTyping"]
    pub struct OnTyping;

    unsafe impl NSObjectProtocol for OnTyping {}

    unsafe impl NSControlTextEditingDelegate for OnTyping {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, _: &NSNotification) {
            (self.ivars())();
        }
    }

    unsafe impl NSTextFieldDelegate for OnTyping {}
);

pub struct Rows {
    rows: RefCell<Vec<Vec<String>>>,
    editable: bool,
    /// Columns that cannot be edited although the table can.
    locked: RefCell<Vec<usize>>,
    on_select: RefCell<Option<Handler>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rows]
    #[name = "VoiceInRows"]
    pub struct RowSource;

    unsafe impl NSObjectProtocol for RowSource {}

    unsafe impl NSTableViewDataSource for RowSource {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn count(&self, _: &NSTableView) -> NSInteger {
            self.ivars().rows.borrow().len() as NSInteger
        }

        #[unsafe(method_id(tableView:objectValueForTableColumn:row:))]
        fn value(
            &self,
            _: &NSTableView,
            column: Option<&NSTableColumn>,
            row: NSInteger,
        ) -> Option<Retained<AnyObject>> {
            self.cell(column, row)
        }

        #[unsafe(method(tableView:setObjectValue:forTableColumn:row:))]
        fn set_value(
            &self,
            _: &NSTableView,
            value: Option<&AnyObject>,
            column: Option<&NSTableColumn>,
            row: NSInteger,
        ) {
            let text = value.and_then(|v| v.downcast_ref::<NSString>()).map(|s| s.to_string());
            let mut rows = self.ivars().rows.borrow_mut();
            let cell = usize::try_from(row)
                .ok()
                .and_then(|r| rows.get_mut(r))
                .and_then(|r| r.get_mut(index(column?)?));
            if let (Some(cell), Some(text)) = (cell, text) {
                *cell = text;
            }
        }
    }

    unsafe impl NSControlTextEditingDelegate for RowSource {}

    unsafe impl NSTableViewDelegate for RowSource {
        #[unsafe(method(tableView:shouldEditTableColumn:row:))]
        fn should_edit(&self, _: &NSTableView, c: Option<&NSTableColumn>, _: NSInteger) -> bool {
            let locked = self.ivars().locked.borrow();
            self.ivars().editable && !c.and_then(index).is_some_and(|c| locked.contains(&c))
        }

        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selected(&self, _: &NSNotification) {
            if let Some(f) = &*self.ivars().on_select.borrow() {
                f();
            }
        }
    }
);

impl RowSource {
    fn cell(&self, column: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
        let rows = self.ivars().rows.borrow();
        let text = rows.get(usize::try_from(row).ok()?)?.get(index(column?)?)?;
        Some(NSString::from_str(text).into())
    }
}

fn index(c: &NSTableColumn) -> Option<usize> {
    c.identifier().to_string().parse().ok()
}

// ---- Windows --------------------------------------------------------------

/// A titled window that keeps itself and everything in it alive until closed.
pub struct Win {
    pub window: Retained<NSWindow>,
    _delegate: Retained<OnClose>,
}

impl Win {
    pub fn new(
        mtm: MainThreadMarker,
        title: &str,
        size: (f64, f64),
        on_close: impl Fn() + 'static,
    ) -> Self {
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        // SAFETY: AppKit must not release a window that is also owned here.
        let window = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, size.0, size.1),
                style,
                NSBackingStoreType::Buffered,
                true,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        window.setTitle(&NSString::from_str(title));
        let delegate = OnClose::alloc(mtm).set_ivars(Box::new(on_close) as Handler);
        // SAFETY: NSObject's init.
        let delegate: Retained<OnClose> = unsafe { msg_send![super(delegate), init] };
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        window.center();
        Self { window, _delegate: delegate }
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        #[allow(deprecated)] // The replacement is a request that may be refused.
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
    }

    /// Takes over a value still being typed in a table or field.
    pub fn commit_editing(&self) {
        self.window.makeFirstResponder(None);
    }
}

/// A message attached to a window. Unlike a modal alert it does not hold up the
/// rest of the app. `on_first` runs when the first button is chosen.
pub fn sheet(
    w: &NSWindow,
    title: &str,
    text: &str,
    buttons: &[&str],
    on_first: impl Fn() + 'static,
) {
    let a = NSAlert::new(w.mtm());
    a.setMessageText(&NSString::from_str(title));
    a.setInformativeText(&NSString::from_str(text));
    for b in buttons {
        a.addButtonWithTitle(&NSString::from_str(b));
    }
    let done = block2::RcBlock::new(move |answer: NSModalResponse| {
        if answer == NSAlertFirstButtonReturn {
            on_first();
        }
    });
    a.beginSheetModalForWindow_completionHandler(w, Some(&done));
}

// ---- Page layout ----------------------------------------------------------

pub const MARGIN: f64 = 24.0;
const LABEL_W: f64 = 170.0;
const GAP: f64 = 12.0;

/// Places controls from top to bottom and keeps their closures alive.
pub struct Page {
    pub view: Retained<Flipped>,
    mtm: MainThreadMarker,
    width: f64,
    pub y: f64,
    actions: Vec<Retained<Action>>,
    typing: Vec<Retained<OnTyping>>,
}

/// The objects behind a page's controls. AppKit does not retain them.
pub struct Actions(Vec<Retained<Action>>, #[allow(dead_code)] Vec<Retained<OnTyping>>);

impl Actions {
    /// Keeps the closures until the event being handled is over.
    pub fn release_later(self) {
        for a in self.0 {
            // SAFETY: a selector every object has, which takes no argument. The
            // run loop retains the object until then.
            unsafe { a.performSelector_withObject_afterDelay(sel!(class), None, 0.0) };
        }
    }
}

impl Page {
    pub fn new(mtm: MainThreadMarker, width: f64, height: f64) -> Self {
        let view = Flipped::new(mtm, rect(0.0, 0.0, width, height));
        Self { view, mtm, width, y: MARGIN, actions: Vec::new(), typing: Vec::new() }
    }

    /// The closures behind the controls. Must live as long as the view.
    pub fn finish(self) -> (Retained<Flipped>, Actions) {
        let mut size = self.view.frame().size;
        size.height = size.height.max(self.y + MARGIN);
        self.view.setFrameSize(size);
        (self.view, Actions(self.actions, self.typing))
    }

    fn full(&self) -> f64 {
        self.width - 2.0 * MARGIN
    }

    fn put(&self, v: &NSView, x: f64, y: f64, w: f64, h: f64) {
        v.setFrame(rect(x, y, w, h));
        self.view.addSubview(v);
    }

    fn action(&mut self, c: &NSControl, f: impl Fn() + 'static) {
        let a = Action::new(self.mtm, f);
        // SAFETY: `fire:` takes the sender. The control does not retain its
        // target, which is why `actions` does.
        unsafe {
            c.setTarget(Some(&a));
            c.setAction(Some(sel!(fire:)));
        }
        self.actions.push(a);
    }

    fn text(&self, s: &str) -> Retained<NSTextField> {
        NSTextField::wrappingLabelWithString(&NSString::from_str(s), self.mtm)
    }

    pub fn heading(&mut self, s: &str) {
        let t = self.text(s);
        t.setFont(Some(&NSFont::boldSystemFontOfSize(16.0)));
        t.setTextColor(Some(&NSColor::controlAccentColor()));
        self.put(&t, MARGIN, self.y, self.full(), 22.0);
        self.y += 22.0 + GAP;
    }

    /// Text as tall as it needs to be.
    pub fn paragraph(&mut self, s: &str, size: f64) -> Retained<NSTextField> {
        let t = self.text(s);
        t.setFont(Some(&NSFont::systemFontOfSize(size)));
        let h = height(&t, self.full());
        self.put(&t, MARGIN, self.y, self.full(), h);
        self.y += h + GAP;
        t
    }

    pub fn gap(&mut self, h: f64) {
        self.y += h;
    }

    fn row_label(&self, s: &str, h: f64) {
        if s.is_empty() {
            return;
        }
        let t = self.text(s);
        t.setAlignment(NSTextAlignment::Right);
        let need = height(&t, LABEL_W);
        self.put(&t, MARGIN, self.y + ((h - need) / 2.0).max(0.0), LABEL_W, need);
    }

    /// Adds a labelled row. `parts` are placed left to right by width; a width
    /// of zero takes what is left.
    fn row(&mut self, label: &str, h: f64, parts: &[(&NSView, f64)]) {
        self.row_label(label, h);
        let mut x = MARGIN + LABEL_W + GAP;
        let fixed: f64 = parts.iter().map(|p| p.1 + 8.0).sum();
        let left = (self.width - MARGIN - x - fixed + 8.0).max(40.0);
        for (v, w) in parts {
            let w = if *w == 0.0 { left } else { *w };
            self.put(v, x, self.y, w, h);
            x += w + 8.0;
        }
        self.y += h + GAP;
    }

    pub fn button(&mut self, title: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
        // SAFETY: target and action are set right after.
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(title),
                None,
                None,
                self.mtm,
            )
        };
        self.action(&b, f);
        b
    }

    /// Buttons side by side.
    pub fn buttons(&mut self, list: &[&NSButton]) {
        let mut x = MARGIN;
        for b in list {
            let w = b.fittingSize().width.max(80.0) + 12.0;
            self.put(b, x, self.y, w, 28.0);
            x += w + 8.0;
        }
        self.y += 28.0 + GAP;
    }

    pub fn place(&mut self, v: &NSView, x: f64, y: f64, w: f64, h: f64) {
        self.put(v, x, y, w, h);
    }

    pub fn popup(&mut self, label: &str, choices: &[String], selected: usize) -> Popup {
        let p = Popup::new(self.mtm, choices, selected);
        self.row(label, 26.0, &[(&p.0, 260.0)]);
        p
    }

    /// A popup followed by a button.
    pub fn popup_button(
        &mut self,
        label: &str,
        choices: &[String],
        selected: usize,
        b: &NSButton,
    ) -> Popup {
        let p = Popup::new(self.mtm, choices, selected);
        let w = b.fittingSize().width + 12.0;
        self.row(label, 26.0, &[(&p.0, 0.0), (b, w)]);
        p
    }

    pub fn on_change(&mut self, p: &Popup, f: impl Fn() + 'static) {
        self.action(&p.0.clone(), f);
    }

    /// Calls `f` while the user types, not only after Return.
    pub fn on_typing(&mut self, f: &NSTextField, changed: impl Fn() + 'static) {
        let d = OnTyping::alloc(self.mtm).set_ivars(Box::new(changed) as Handler);
        // SAFETY: NSObject's init. The field does not retain its delegate, so
        // `typing` does.
        unsafe {
            let d: Retained<OnTyping> = msg_send![super(d), init];
            f.setDelegate(Some(ProtocolObject::from_ref(&*d)));
            self.typing.push(d);
        }
    }

    /// The state of a permission, with its button on the right.
    pub fn permission_state(&mut self, b: &NSButton) -> Retained<NSTextField> {
        let t = self.text("");
        self.y -= 4.0;
        self.put(&t, MARGIN + 16.0, self.y + 5.0, 200.0, 18.0);
        let w = b.fittingSize().width + 12.0;
        self.put(b, self.width - MARGIN - w, self.y, w, 28.0);
        self.y += 28.0 + GAP;
        t
    }

    pub fn field(&mut self, label: &str, value: &str, hint: &str) -> Retained<NSTextField> {
        let f = NSTextField::textFieldWithString(&NSString::from_str(value), self.mtm);
        f.setPlaceholderString(Some(&NSString::from_str(hint)));
        self.row(label, 24.0, &[(&f, 0.0)]);
        f
    }

    /// A field that suggests values and takes any other as well.
    pub fn combo(&mut self, label: &str, value: &str, choices: &[&str]) -> Combo {
        let c = NSComboBox::new(self.mtm);
        for s in choices {
            // SAFETY: strings are what a combo box shows.
            unsafe { c.addItemWithObjectValue(&NSString::from_str(s)) };
        }
        c.setNumberOfVisibleItems(choices.len() as NSInteger);
        c.setStringValue(&NSString::from_str(value));
        self.row(label, 26.0, &[(&c, 0.0)]);
        Combo(c)
    }

    pub fn secret(&mut self, label: &str, value: &str, hint: &str) -> Secret {
        let y = self.y;
        let plain = self.field(label, value, hint);
        plain.setHidden(true);
        self.y = y;
        let hidden = NSSecureTextField::new(self.mtm);
        hidden.setStringValue(&NSString::from_str(value));
        hidden.setPlaceholderString(Some(&NSString::from_str(hint)));
        // SAFETY: target and action are set below.
        let eye = unsafe {
            NSButton::buttonWithTitle_target_action(ns_string!("👁"), None, None, self.mtm)
        };
        self.row("", 24.0, &[(&hidden, 0.0), (&eye, 40.0)]);
        plain.setFrame(hidden.frame());
        let s = Secret { plain, hidden };
        let t = s.clone();
        self.action(&eye, move || t.toggle());
        s
    }

    pub fn number(&mut self, label: &str, value: f64, spec: NumberSpec) -> Number {
        let field = NSTextField::textFieldWithString(ns_string!(""), self.mtm);
        field.setAlignment(NSTextAlignment::Right);
        let stepper = NSStepper::new(self.mtm);
        stepper.setMinValue(spec.min);
        stepper.setMaxValue(spec.max);
        stepper.setIncrement(spec.step);
        stepper.setValueWraps(false);
        let unit = self.text(spec.unit);
        self.row(label, 24.0, &[(&field, 80.0), (&stepper, 16.0), (&unit, 60.0)]);
        let n = Number { field, stepper: stepper.clone(), last: Rc::default(), spec };
        n.set(value);
        let m = n.clone();
        self.action(&stepper, move || m.step());
        let m = n.clone();
        self.action(&n.field.clone(), move || m.set(m.value()));
        n
    }

    pub fn checkbox(&mut self, label: &str, on: bool) -> Retained<NSButton> {
        // SAFETY: no target or action.
        let b = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(label),
                None,
                None,
                self.mtm,
            )
        };
        b.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        self.row("", 22.0, &[(&b, 0.0)]);
        b
    }

    /// Loudness bar next to its button.
    pub fn meter(&mut self, label: &str, b: &NSButton) -> Retained<NSLevelIndicator> {
        let m = NSLevelIndicator::new(self.mtm);
        m.setLevelIndicatorStyle(NSLevelIndicatorStyle::ContinuousCapacity);
        m.setMaxValue(100.0);
        self.row(label, 26.0, &[(b, 130.0), (&m, 0.0)]);
        m
    }

    pub fn row_button(&mut self, label: &str, b: &NSButton) {
        let w = b.fittingSize().width + 16.0;
        self.row(label, 28.0, &[(b, w)]);
    }

    /// A button with room for its result next to it.
    pub fn button_status(&mut self, b: &NSButton) -> Retained<NSTextField> {
        let t = self.text("");
        let w = b.fittingSize().width + 16.0;
        self.row("", 34.0, &[(b, w), (&t, 0.0)]);
        t
    }

    /// Small print of up to so many lines, filled in later.
    pub fn note(&mut self, lines: usize) -> Retained<NSTextField> {
        let t = self.text("");
        t.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        t.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let x = MARGIN + LABEL_W + GAP;
        let h = 15.0 * lines as f64;
        self.put(&t, x, self.y - 4.0, self.width - MARGIN - x, h);
        self.y += h + GAP - 4.0;
        t
    }

    /// An empty page as wide as this one, for [`Self::stack`].
    pub fn inner(&self) -> Page {
        let mut p = Page::new(self.mtm, self.width, 0.0);
        p.y = 0.0;
        p
    }

    /// Puts several pages in the same place. One of them is shown at a time.
    pub fn stack(&mut self, pages: Vec<Page>) -> Stack {
        let h = pages.iter().map(|p| p.y).fold(0.0, f64::max);
        let mut views = Vec::new();
        for p in pages {
            self.put(&p.view, 0.0, self.y, self.width, h);
            self.actions.extend(p.actions);
            self.typing.extend(p.typing);
            views.push(p.view);
        }
        self.y += h;
        Stack(views)
    }

    pub fn caption(&mut self, s: &str) {
        let t = self.text(s);
        self.put(&t, MARGIN, self.y, self.full(), 18.0);
        self.y += 22.0;
    }

    pub fn text_area(&mut self, value: &str, h: f64, editable: bool) -> TextArea {
        let a = TextArea::new(self.mtm, rect(0.0, 0.0, self.full(), h), value, editable);
        self.put(&a.scroll, MARGIN, self.y, self.full(), h);
        self.y += h + GAP;
        a
    }

    pub fn table(&mut self, columns: &[(String, f64)], h: f64, editable: bool) -> Table {
        let t = Table::new(self.mtm, columns, rect(0.0, 0.0, self.full(), h), editable);
        self.put(&t.scroll, MARGIN, self.y, self.full(), h);
        self.y += h + GAP;
        t
    }
}

fn height(t: &NSTextField, width: f64) -> f64 {
    t.setPreferredMaxLayoutWidth(width);
    t.sizeThatFits(NSSize::new(width, 10_000.0)).height.max(17.0).ceil()
}

pub struct Stack(Vec<Retained<Flipped>>);

impl Stack {
    pub fn show(&self, i: usize) {
        for (n, v) in self.0.iter().enumerate() {
            v.setHidden(n != i);
        }
    }
}

pub struct Combo(Retained<NSComboBox>);

impl Combo {
    pub fn value(&self) -> String {
        self.0.stringValue().to_string().trim().to_string()
    }
}

#[derive(Clone)]
pub struct Popup(Retained<NSPopUpButton>);

impl Popup {
    fn new(mtm: MainThreadMarker, choices: &[String], selected: usize) -> Self {
        let p = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(0.0, 0.0, 100.0, 26.0),
            false,
        );
        let p = Self(p);
        p.fill(choices, selected);
        p
    }

    pub fn fill(&self, choices: &[String], selected: usize) {
        self.0.removeAllItems();
        let Some(menu) = self.0.menu() else { return };
        for c in choices {
            // Added through the menu: addItemWithTitle: drops equal names, and
            // two microphones can be called the same.
            let item = NSMenuItem::new(self.0.mtm());
            item.setTitle(&NSString::from_str(c));
            menu.addItem(&item);
        }
        self.0.selectItemAtIndex(selected as NSInteger);
    }

    pub fn index(&self) -> usize {
        usize::try_from(self.0.indexOfSelectedItem()).unwrap_or(0)
    }

    pub fn select(&self, i: usize) {
        self.0.selectItemAtIndex(i as NSInteger);
    }
}

#[derive(Clone)]
pub struct Secret {
    plain: Retained<NSTextField>,
    hidden: Retained<NSSecureTextField>,
}

impl Secret {
    pub fn value(&self) -> String {
        let shown = !self.plain.isHidden();
        let v = if shown { self.plain.stringValue() } else { self.hidden.stringValue() };
        v.to_string().trim().to_string()
    }

    fn toggle(&self) {
        let show = self.plain.isHidden();
        if show {
            self.plain.setStringValue(&self.hidden.stringValue());
        } else {
            self.hidden.setStringValue(&self.plain.stringValue());
        }
        self.plain.setHidden(!show);
        self.hidden.setHidden(show);
    }
}

#[derive(Clone, Copy)]
pub struct NumberSpec {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub decimals: usize,
    pub unit: &'static str,
}

#[derive(Clone)]
pub struct Number {
    field: Retained<NSTextField>,
    stepper: Retained<NSStepper>,
    /// Where the stepper stood before it was clicked.
    last: Rc<Cell<f64>>,
    spec: NumberSpec,
}

impl Number {
    pub fn value(&self) -> f64 {
        let typed = self.field.stringValue().to_string();
        let v = typed.trim().parse().ok().filter(|v: &f64| v.is_finite());
        let v = v.unwrap_or_else(|| self.stepper.doubleValue());
        let p = 10f64.powi(self.spec.decimals as i32);
        ((v * p).round() / p).clamp(self.spec.min, self.spec.max)
    }

    /// Steps from the number in the field, which may have just been typed.
    fn step(&self) {
        let by = self.stepper.doubleValue() - self.last.get();
        let v = (self.value() + by).clamp(self.spec.min, self.spec.max);
        self.set(v);
    }

    fn set(&self, v: f64) {
        self.last.set(v);
        self.stepper.setDoubleValue(v);
        let text = format!("{:.*}", self.spec.decimals, v);
        self.field.setStringValue(&NSString::from_str(&text));
    }
}

#[derive(Clone)]
pub struct TextArea {
    pub scroll: Retained<NSScrollView>,
    text: Retained<NSTextView>,
}

impl TextArea {
    fn new(mtm: MainThreadMarker, frame: NSRect, value: &str, editable: bool) -> Self {
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
        scroll.setHasVerticalScroller(true);
        scroll.setBorderType(NSBorderType::BezelBorder);
        let size = scroll.contentSize();
        let text = NSTextView::initWithFrame(
            NSTextView::alloc(mtm),
            rect(0.0, 0.0, size.width, size.height),
        );
        text.setMinSize(NSSize::new(0.0, size.height));
        text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
        text.setVerticallyResizable(true);
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        text.setRichText(false);
        text.setAllowsUndo(true);
        text.setEditable(editable);
        text.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        // Prompts are code-like: straight quotes and dashes must stay as typed.
        text.setAutomaticQuoteSubstitutionEnabled(false);
        text.setAutomaticDashSubstitutionEnabled(false);
        text.setAutomaticTextReplacementEnabled(false);
        text.setAutomaticSpellingCorrectionEnabled(false);
        scroll.setDocumentView(Some(&text));
        let a = Self { scroll, text };
        a.set(value);
        a
    }

    pub fn set(&self, s: &str) {
        self.text.setString(&NSString::from_str(s));
    }

    pub fn value(&self) -> String {
        self.text.string().to_string()
    }

    pub fn enable(&self, on: bool) {
        self.text.setEditable(on);
    }
}

#[derive(Clone)]
pub struct Table {
    pub scroll: Retained<NSScrollView>,
    table: Retained<NSTableView>,
    source: Retained<RowSource>,
}

impl Table {
    fn new(
        mtm: MainThreadMarker,
        columns: &[(String, f64)],
        frame: NSRect,
        editable: bool,
    ) -> Self {
        let source = RowSource::alloc(mtm).set_ivars(Rows {
            rows: RefCell::default(),
            editable,
            locked: RefCell::default(),
            on_select: RefCell::default(),
        });
        // SAFETY: NSObject's init.
        let source: Retained<RowSource> = unsafe { msg_send![super(source), init] };
        let table = NSTableView::initWithFrame(NSTableView::alloc(mtm), frame);
        for (i, (title, width)) in columns.iter().enumerate() {
            let c = NSTableColumn::initWithIdentifier(
                NSTableColumn::alloc(mtm),
                &NSString::from_str(&i.to_string()),
            );
            c.setTitle(&NSString::from_str(title));
            c.setWidth(*width);
            c.setEditable(editable);
            table.addTableColumn(&c);
        }
        table.setUsesAlternatingRowBackgroundColors(true);
        table.setAllowsMultipleSelection(false);
        table.setColumnAutoresizingStyle(
            NSTableViewColumnAutoresizingStyle::LastColumnOnlyAutoresizingStyle,
        );
        // SAFETY: the table does not retain these; `Table` keeps the source.
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(&*source)));
            table.setDelegate(Some(ProtocolObject::from_ref(&*source)));
        }
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
        scroll.setHasVerticalScroller(true);
        scroll.setBorderType(NSBorderType::BezelBorder);
        scroll.setDocumentView(Some(&table));
        table.sizeLastColumnToFit();
        Self { scroll, table, source }
    }

    pub fn on_select(&self, f: impl Fn() + 'static) {
        *self.source.ivars().on_select.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_rows(&self, rows: Vec<Vec<String>>) {
        *self.source.ivars().rows.borrow_mut() = rows;
        self.table.reloadData();
    }

    pub fn rows(&self) -> Vec<Vec<String>> {
        self.source.ivars().rows.borrow().clone()
    }

    pub fn selected(&self) -> Option<usize> {
        usize::try_from(self.table.selectedRow()).ok()
    }

    pub fn select(&self, row: usize) {
        let set = NSIndexSet::indexSetWithIndex(row);
        self.table.selectRowIndexes_byExtendingSelection(&set, false);
        self.table.scrollRowToVisible(row as NSInteger);
    }

    /// Adds an empty row and starts typing in it.
    pub fn add_row(&self) {
        let columns = self.table.numberOfColumns() as usize;
        let mut rows = self.rows();
        rows.push(vec![String::new(); columns]);
        let last = rows.len() - 1;
        self.set_rows(rows);
        self.edit(last);
    }

    /// Starts typing in the first column of a row.
    pub fn edit(&self, row: usize) {
        self.select(row);
        self.table.editColumn_row_withEvent_select(0, row as NSInteger, None, true);
    }

    pub fn lock(&self, columns: &[usize]) {
        *self.source.ivars().locked.borrow_mut() = columns.to_vec();
    }

    /// Changes one cell without disturbing the selection.
    pub fn set_cell(&self, row: usize, column: usize, text: &str) {
        let mut rows = self.source.ivars().rows.borrow_mut();
        if let Some(cell) = rows.get_mut(row).and_then(|r| r.get_mut(column)) {
            *cell = text.to_string();
        }
        drop(rows);
        NSView::setNeedsDisplay(&self.table, true);
    }

    /// Takes over a value still being typed. A table that gets new rows would
    /// otherwise write it into the wrong one.
    pub fn end_editing(&self) {
        if let Some(w) = self.table.window() {
            w.makeFirstResponder(None);
        }
    }

    pub fn remove_selected(&self) {
        let Some(i) = self.selected() else { return };
        self.end_editing();
        let mut rows = self.rows();
        if i < rows.len() {
            rows.remove(i);
        }
        self.set_rows(rows);
    }
}

/// Runs `f` once, from the run loop itself.
pub fn once(seconds: f64, f: impl Fn() + 'static) {
    let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| f());
    // SAFETY: created and fired on the main run loop, which also keeps it.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &block) };
}

/// A repeating timer that stops when dropped.
pub struct Ticker(Retained<NSTimer>);

impl Ticker {
    pub fn new(seconds: f64, f: impl Fn() + 'static) -> Self {
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| f());
        // SAFETY: created and fired on the main run loop, like everything here.
        let t =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, true, &block) };
        t.setTolerance(seconds / 4.0);
        Self(t)
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}
