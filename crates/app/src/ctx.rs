//! Shared application context: the store, the signed-in user, navigation, toasts, and the
//! owner-PIN prompt.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use retail_store::setup::User;
use retail_store::{Store, StoreError};
use slint::{ComponentHandle, Timer, Weak};

use crate::{App, AppWindow, Shared, fmt, home, paths};

type PinCallback = Box<dyn FnOnce(&Shared, User, String)>;

pub struct Ctx {
    pub store: RefCell<Store>,
    pub user: RefCell<Option<User>>,
    ui: Weak<AppWindow>,
    pin_callback: RefCell<Option<PinCallback>>,
    toast_timer: Timer,
    /// Per page: what fills it, and where that is written (for `LR_TIMING`).
    pub refreshers: RefCell<Vec<(&'static str, &'static str, Box<dyn Fn(&Shared)>)>>,
    pub background: Timer,
    /// Barcode scanned at the counter that is being added as a new product.
    pub pending_barcode: RefCell<Option<String>>,
    /// After creating that product, go back to the bill and add it.
    pub return_to_bill: Cell<bool>,
    pub counter: RefCell<Vec<crate::counter::Session>>,
    pub bill_state: RefCell<Option<crate::bill::State>>,
    /// Wrong PIN attempts in a row, and when entry is allowed again.
    /// When the window was last used (a key, click, or pointer movement), for auto-lock.
    last_use: Cell<std::time::Instant>,
    pub lock_timer: Timer,
    /// Who was signed in when the app last locked, and on which page (given back to them).
    pub locked_from: RefCell<Option<(i64, String)>>,
    /// The owner approved adding one product at an employee's counter (§5.3): saved as theirs.
    pub product_by_owner: RefCell<Option<User>>,
    /// The folder of the shop's real data (none for demo, snapshot, and self-test runs), for
    /// the crash notes; and whether the app did not close properly last time.
    pub data_dir: RefCell<Option<std::path::PathBuf>>,
    pub unclean_start: Cell<bool>,
    /// This start updated the shop's data, and its books, stock, and records were checked to
    /// be as they were before.
    pub checked_after_update: Cell<bool>,
}

thread_local! {
    /// The app's context, on the window's thread, for work that finishes elsewhere ([`later`]).
    static CTX: RefCell<std::rc::Weak<Ctx>> = RefCell::new(std::rc::Weak::new());
}

/// Runs `f` on the window's thread with the app's context, from any thread: how work done in
/// the background (printing, asking the computer for its printers) reports back, so the window
/// never waits for it (2026-11-28). Nothing runs once the window has closed.
pub fn later(f: impl FnOnce(&Shared) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(c) = CTX.with(|c| c.borrow().upgrade()) {
            f(&c);
        }
    });
}

impl Ctx {
    pub fn new(store: Store, ui: &AppWindow) -> Shared {
        let ctx = Rc::new(Ctx {
            store: RefCell::new(store),
            user: RefCell::new(None),
            data_dir: RefCell::new(None),
            unclean_start: Cell::new(false),
            checked_after_update: Cell::new(false),
            ui: ui.as_weak(),
            pin_callback: RefCell::new(None),
            toast_timer: Timer::default(),
            refreshers: RefCell::new(Vec::new()),
            background: Timer::default(),
            pending_barcode: RefCell::new(None),
            return_to_bill: Cell::new(false),
            counter: RefCell::new(Vec::new()),
            bill_state: RefCell::new(None),
            last_use: Cell::new(std::time::Instant::now()),
            lock_timer: Timer::default(),
            locked_from: RefCell::new(None),
            product_by_owner: RefCell::new(None),
        });
        CTX.with(|c| *c.borrow_mut() = Rc::downgrade(&ctx));
        ctx
    }

    pub fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window is alive")
    }

    pub fn user(&self) -> Option<User> {
        self.user.borrow().clone()
    }

    /// Current user, or the owner during onboarding/demo setup.
    pub fn actor(&self) -> User {
        self.user().unwrap_or_else(|| self.store.borrow().owner().expect("owner exists"))
    }

    pub fn is_owner(&self) -> bool {
        self.user().is_some_and(|u| u.is_owner())
    }

    /// The window was used just now.
    pub fn note_use(&self) {
        self.last_use.set(std::time::Instant::now());
    }

    /// How long the window has gone without use.
    pub fn idle(&self) -> Duration {
        crate::lock::since(self.last_use.get())
    }

    /// Forgets an owner approval that was asked for (the app locked before the PIN).
    pub fn drop_pin_callback(&self) {
        self.pin_callback.borrow_mut().take();
    }

    pub fn toast(&self, text: impl Into<String>, kind: &str) {
        let ui = self.ui();
        ui.global::<App>().set_toast_text(text.into().into());
        ui.global::<App>().set_toast_kind(kind.into());
        let weak = self.ui.clone();
        self.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(if kind == "danger" { 6000 } else { 3500 }), move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<App>().set_toast_text("".into());
            }
        });
    }

    pub fn error(&self, e: &StoreError) {
        self.toast(e.to_string(), "danger");
    }

    /// Registers a screen refresher run whenever that page is opened.
    pub fn on_page(&self, page: &'static str, f: impl Fn(&Shared) + 'static) {
        self.refreshers.borrow_mut().push((page, std::any::type_name_of_val(&f), Box::new(f)));
    }

    pub fn start(self: &Rc<Self>) {
        let ui = self.ui();
        ui.global::<App>().set_platform(paths::platform().into());
        ui.global::<App>().set_version(env!("CARGO_PKG_VERSION").into());
        let setup = self.store.borrow().is_setup().unwrap_or(false);
        if setup {
            self.refresh_company();
            go(self, "signin");
        } else {
            go(self, "onboarding");
        }
    }

    pub fn refresh_company(&self) {
        let ui = self.ui();
        if let Ok(c) = self.store.borrow().company() {
            ui.global::<App>().set_company_name(c.name.into());
        }
        let today = retail_store::clock::today();
        ui.global::<App>().set_today_label(format!("{}, {}", today.weekday(), retail_store::clock::display_date(today)).into());
    }

    /// While PIN entry for this person is paused after wrong PINs typed for their name (Users
    /// and Access PRD §8a), what to say. Other names are not held up.
    pub fn pin_paused(&self, person: i64, name: &str) -> Option<String> {
        let left = self.store.borrow().pin_pause(person).ok().flatten()?;
        Some(format!("Too many wrong PINs for {name}. {}", try_again(left)))
    }

    /// Asks for the owner's PIN (and optionally a reason), then runs `then`.
    pub fn ask_owner_pin(self: &Rc<Self>, title: &str, reason_label: &str, then: impl FnOnce(&Shared, User, String) + 'static) {
        let ui = self.ui();
        let app = ui.global::<App>();
        app.set_pin_title(title.into());
        app.set_pin_reason_label(reason_label.into());
        app.set_pin_reason("".into());
        app.set_pin_reason_error("".into());
        app.set_pin_entry("".into());
        app.set_pin_error("".into());
        *self.pin_callback.borrow_mut() = Some(Box::new(then));
        app.set_pin_open(true);
    }
}

/// Navigates to a page and runs its refreshers.
pub fn go(ctx: &Shared, page: &str) {
    // An owner's approval to add one product is for that page only.
    if page != "product-new" {
        ctx.product_by_owner.borrow_mut().take();
    }
    let ui = ctx.ui();
    // Leaving a vendor bill being entered keeps it (saved as a draft when it can be), unless
    // it is only to add a new item to it.
    let from = ui.global::<App>().get_page();
    if (from == "stock-new" || from == "product-new") && page != "stock-new" && page != "product-new" {
        crate::stock::leaving(ctx);
    }
    // A bill opened on Dues stays there: Bills has the same window, and opens without it.
    if from != page && (from == "dues" || page == "dues") {
        let people = ui.global::<crate::People>();
        people.set_bd_open(false);
        people.set_bd_na_open(false);
    }
    ui.global::<App>().set_page(page.into());
    crate::timing::opening(page);
    let started = std::time::Instant::now();
    let refreshers = ctx.refreshers.borrow();
    for (p, name, f) in refreshers.iter() {
        if *p == page || *p == "*" {
            let one = std::time::Instant::now();
            f(ctx);
            if crate::timing::on() && one.elapsed().as_millis() >= 5 {
                eprintln!("        {} ms  {name} (for {p})", one.elapsed().as_millis());
            }
        }
    }
    let took = started.elapsed().as_millis();
    if crate::timing::on() || took >= crate::timing::SLOW_MS {
        crate::timing::mark(&format!("opened {page} in {took} ms"));
    }
}

/// Enter's move (Nav.next) itself: on with `entering`, then the window's own Tab, which goes
/// to the next item that takes the keyboard while `entering` is on.
pub fn enter_move(ui: &AppWindow) {
    ui.global::<crate::Nav>().set_entering(true);
    let tab: slint::SharedString = slint::platform::Key::Tab.into();
    ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: tab.clone() });
    ui.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: tab });
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    // The calendar beside a date box opens on the day typed there, or today.
    ui.global::<crate::Dates>().on_parse(|text| {
        let d = retail_store::clock::parse_date(&text).unwrap_or_else(|_| retail_store::clock::today());
        crate::Ymd { year: d.year(), month: d.month() as i32, day: d.day() as i32 }
    });
    // Every box writes each word with a capital first letter as it is typed, as the store
    // writes names (Casing).
    ui.global::<crate::Casing>().on_proper(|text| retail_domain::casing::proper_as_typed(&text).into());
    // Enter's move on to the next box where a screen names none (Nav.next): a Tab press while
    // `entering` is on, so only boxes, lists of choices, tick boxes, and a main button take the
    // keyboard. It comes after the key that asked for it is done, and `entering` stays on a
    // moment so the box it reached selects what it holds.
    let weak = ui.as_weak();
    ui.global::<crate::Nav>().on_next(move || {
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let Some(ui) = weak.upgrade() else { return };
            enter_move(&ui);
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(30), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<crate::Nav>().set_entering(false);
                }
            });
        });
    });
    // Long fixed lists (the states) are found by typing part of a name (SearchSelect).
    ui.global::<crate::Pick>().on_filter(|choices, typed| {
        let choices: Vec<String> = slint::Model::iter(&choices).map(|c| c.to_string()).collect();
        crate::fmt::model(crate::fmt::pick_matches(&choices, &typed).into_iter().map(|v| crate::Suggestion { value: v.into(), note: "".into() }).collect())
    });
    ui.global::<crate::Pick>().on_position(|choices, value| {
        let choices: Vec<String> = slint::Model::iter(&choices).map(|c| c.to_string()).collect();
        crate::fmt::pick_position(&choices, &value).map(|i| i as i32).unwrap_or(-1)
    });
    let app = ui.global::<App>();

    let c = ctx.clone();
    app.on_navigate(move |page| {
        if c.user().is_some_and(|u| u.is_accountant()) && !matches!(page.as_str(), "home" | "bills" | "customers" | "customer-detail" | "vendors" | "reports" | "signin") {
            c.toast("The accountant can open bills, customers, vendors, and reports", "danger");
            return;
        }
        // An employee opens counter work only (Users and Access PRD §5).
        let employee = c.user().is_some_and(|u| !u.is_owner() && !u.is_accountant());
        // The barcode generator is theirs too when they may print tags (PRD §7.3b).
        let labels = page == "barcodes" && crate::access::may(&c, retail_store::people::Allow::PrintTags);
        if employee && !labels && !matches!(page.as_str(), "home" | "bill" | "bills" | "returns" | "tailoring" | "tailoring-new" | "tailoring-detail" | "signin") {
            c.toast("This is for the owner. Ask them to open it", "danger");
            return;
        }
        if employee && page.starts_with("tailoring") && !crate::access::may(&c, retail_store::people::Allow::Stitching) {
            c.toast("Stitching orders are not switched on for you. Ask the owner", "danger");
            return;
        }
        let needs_owner = matches!(page.as_str(), "own-use" | "stock-count" | "settings" | "reorder" | "dues");
        if needs_owner && !c.is_owner() {
            c.toast("Only the owner can open this", "danger");
            return;
        }
        go(&c, &page);
    });

    // The lock button: the bill being made is held under the person's name (Users and Access
    // PRD §8).
    let c = ctx.clone();
    app.on_sign_out(move || crate::lock::lock(&c, None));

    let c = ctx.clone();
    app.on_pin_submitted(move |pin| {
        let ui = c.ui();
        let app = ui.global::<App>();
        let reason = app.get_pin_reason().to_string();
        // A missing reason keeps the PIN typed so far and says so under the reason box.
        if app.get_pin_reason_label() != "" && reason.trim().is_empty() {
            app.set_pin_reason_error("Write why first, then press OK".into());
            app.set_pin_error("Write why above first".into());
            return;
        }
        let paused = c.store.borrow().owner_pin_pause().ok().flatten();
        if let Some(left) = paused {
            app.set_pin_error(format!("Too many wrong owner's PINs. {}", try_again(left)).into());
            return;
        }
        let result = c.store.borrow().verify_owner_pin(&pin, c.user().as_ref());
        match result {
            Ok(owner) => {
                app.set_pin_open(false);
                if let Some(cb) = c.pin_callback.borrow_mut().take() {
                    cb(&c, owner, reason);
                }
            }
            Err(_) => {
                let _ = c.store.borrow().note_wrong_owner_pin(c.user().as_ref());
                app.set_pin_entry("".into());
                app.set_pin_error("That is not the owner's PIN".into());
            }
        }
    });

    let c = ctx.clone();
    app.on_pin_cancelled(move || {
        c.ui().global::<App>().set_pin_open(false);
        c.pin_callback.borrow_mut().take();
    });

    // Every page change refreshes the shell's attention badges.
    ctx.on_page("*", |c| home::refresh_badges(c));
    let _ = fmt::plural;
}

/// "Try again in …" for a PIN pause of `left` seconds.
fn try_again(left: u64) -> String {
    if left <= 90 { format!("Try again in {left} seconds.") } else { format!("Try again in {} minutes.", left.div_ceil(60)) }
}
