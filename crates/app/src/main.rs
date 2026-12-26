// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod access;
mod link_test;
mod counter;
mod vendors;
mod owners;
mod startup;
mod crash;
mod admin;
mod bill;
mod bill_files;
mod budget;
mod campaigns;
mod change_customer;
mod cloud;
mod combo_plan;
mod compare;
mod count;
mod crm;
mod ctx;
mod demo;
mod dues;
mod explain;
mod fmt;
mod full_count;
mod composition;
mod gst_files;
mod home;
mod labels;
mod lists;
mod lock;
mod old_records;
mod onboarding;
mod opening;
mod paths;
mod people;
mod print;
mod products;
mod reorder;
mod returns;
mod selftest;
mod snapshot;
mod stock;
mod tailoring;
mod tags;
mod test_bill;
mod timing;
mod upi;
mod update;
#[cfg(any(windows, test))]
mod winprint;
mod year_pack;

use std::path::PathBuf;
use std::rc::Rc;

use retail_store::Store;

slint::include_modules!();

struct Args {
    data: Option<PathBuf>,
    demo: bool,
    // `--fresh`: like the demo (throwaway data, never the shop's), but empty, starting at shop
    // setup, to try the app from scratch.
    fresh: bool,
    snapshot: Option<(String, PathBuf)>,
    selftest: bool,
    size: Option<(u32, u32)>,
    /// `--convert-old-records <folder> <file>`: the old program's year files to a records file.
    convert: Option<(PathBuf, PathBuf)>,
    /// `--link-test`: the phone link test window instead of the app (PRD §24 Phase 5, L1).
    link_test: bool,
}

fn parse_args() -> Args {
    let mut a = Args { data: None, demo: false, fresh: false, snapshot: None, size: None, selftest: false, convert: None, link_test: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data" => a.data = it.next().map(PathBuf::from),
            "--demo" => a.demo = true,
            "--fresh" => {
                a.demo = true;
                a.fresh = true;
            }
            "--selftest" => a.selftest = true,
            "--link-test" => a.link_test = true,
            "--snapshot" => {
                if let (Some(page), Some(out)) = (it.next(), it.next()) {
                    a.snapshot = Some((page, PathBuf::from(out)));
                }
            }
            "--convert-old-records" => {
                if let (Some(dir), Some(out)) = (it.next(), it.next()) {
                    a.convert = Some((PathBuf::from(dir), PathBuf::from(out)));
                }
            }
            "--size" => {
                a.size = it.next().and_then(|s| {
                    let (w, h) = s.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?))
                })
            }
            _ => {}
        }
    }
    a
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    timing::mark("started");
    let args = parse_args();
    if let Some((dir, out)) = &args.convert {
        // Runs on the computer that has the old program's files; the shop's data is not opened.
        return match old_records::convert_cli(dir, out) {
            Ok(text) => {
                println!("{text}");
                Ok(())
            }
            Err(e) => Err(e.into()),
        };
    }
    if args.link_test {
        // Opens no shop data: the test window only.
        return link_test::run(args.snapshot.map(|(_, out)| out));
    }
    paths::set_dry_run(args.selftest || args.snapshot.is_some());
    let db_path = match (&args.data, args.demo) {
        _ if args.selftest => {
            let p = std::env::temp_dir().join("local-retail-selftest").join("selftest.sqlite3");
            let _ = std::fs::remove_dir_all(p.parent().unwrap());
            p
        }
        (Some(p), _) => p.clone(),
        (None, true) if args.fresh => paths::fresh_db_path(),
        (None, true) => paths::demo_db_path(),
        (None, false) => paths::db_path(),
    };
    if args.demo && args.data.is_none() {
        // A fresh demo every time, so nobody mistakes it for the real shop.
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("sqlite3-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("sqlite3-shm"));
    }
    // The shop's real data: one copy of the app at a time, and the data looked at before it is
    // opened (PRD §24 Release hardening). Demo, snapshot, and self-test runs use throwaway data.
    let real = !args.demo && !args.selftest && args.snapshot.is_none();
    paths::set_throwaway(!real);
    let data_dir = db_path.parent().map(|p| p.to_path_buf()).unwrap_or_else(paths::data_dir);
    if real {
        crash::install(&data_dir);
        timing::keep_in(&data_dir);
    }
    let guard = if real {
        match startup::take_lock(&data_dir) {
            Ok(g) => Some(g),
            Err(p) => return startup::show(p, db_path, data_dir),
        }
    } else {
        None
    };
    let pending = if real {
        match startup::check_data(&db_path, &data_dir, guard.as_ref().is_some_and(|g| g.unclean)) {
            Ok(p) => p,
            Err(p) => return startup::show(p, db_path, data_dir),
        }
    } else {
        None
    };
    timing::mark("data looked at");
    let mut store = match Store::open(&db_path) {
        Ok(s) => s,
        // The update stopped part way: the copy made just before goes back.
        Err(e) if real && pending.is_some() => return startup::show(startup::update_failed(&db_path, &data_dir, pending.as_ref().unwrap(), &e), db_path, data_dir),
        Err(e) if real => return startup::show(startup::open_failed(&e), db_path, data_dir),
        Err(e) => return Err(e.into()),
    };
    timing::mark("data opened");
    // An update changed the data: the books, the stock, and every record must be as they were.
    let mut checked_after_update = false;
    if let Some(p) = &pending {
        match startup::worse_after_update(&db_path, p) {
            Ok(checked) => checked_after_update = checked,
            Err(worse) => {
                drop(store);
                return startup::show(startup::harmed_by_update(&db_path, &data_dir, p, &worse), db_path, data_dir);
            }
        }
    }
    if args.demo && !args.fresh && !store.is_setup()? {
        demo::seed(&mut store)?;
    }

    timing::mark("data ready");
    let ui = AppWindow::new()?;
    timing::mark("window made");
    if let Some((w, h)) = args.size {
        ui.window().set_size(slint::PhysicalSize::new(w, h));
    } else if args.snapshot.is_none() && !args.selftest {
        open_maximized(&ui);
    }
    let ctx = ctx::Ctx::new(store, &ui);
    if real {
        *ctx.data_dir.borrow_mut() = Some(data_dir.clone());
        ctx.unclean_start.set(guard.as_ref().is_some_and(|g| g.unclean));
        ctx.checked_after_update.set(checked_after_update);
    }
    ctx::wire(&ctx);
    onboarding::wire(&ctx);
    home::wire(&ctx);
    let bill_state = bill::wire(&ctx);
    *ctx.bill_state.borrow_mut() = Some(bill_state.clone());
    bill::wire_credit(&ctx, &bill_state);
    products::wire(&ctx);
    stock::wire(&ctx);
    bill_files::wire(&ctx);
    bill_files::clear_open_copies();
    stock::wire_returns(&ctx);
    count::wire(&ctx);
    tailoring::wire(&ctx);
    people::wire(&ctx);
    change_customer::wire(&ctx);
    admin::wire(&ctx);
    gst_files::wire(&ctx);
    composition::wire(&ctx);
    year_pack::wire(&ctx);
    returns::wire(&ctx);
    upi::wire(&ctx);
    crm::wire(&ctx);
    dues::wire(&ctx);
    reorder::wire(&ctx);
    opening::wire(&ctx);
    campaigns::wire(&ctx);
    combo_plan::wire(&ctx);
    compare::wire(&ctx);
    home::wire_pins(&ctx);
    lock::wire(&ctx);
    access::wire(&ctx);
    vendors::wire(&ctx);
    owners::wire(&ctx);
    test_bill::wire(&ctx);
    tags::wire(&ctx);
    labels::wire(&ctx);
    old_records::wire(&ctx);
    counter::wire(&ctx, args.demo && args.data.is_none());
    update::wire(&ctx);
    timing::mark("screens wired");

    ctx.start();
    timing::mark("first page filled");
    // The fonts for printing are looked through once the window is up, so a slow computer
    // draws its first screen first (2026-11-28); a little later anyway if that is not heard.
    let mut first = true;
    let heard = ui.window().set_rendering_notifier(move |state, _| {
        if !matches!(state, slint::RenderingState::AfterRendering) {
            return;
        }
        timing::drawn();
        if first {
            first = false;
            timing::mark("first frame drawn");
            slint::Timer::single_shot(std::time::Duration::from_millis(500), print::warm_up);
            slint::Timer::single_shot(std::time::Duration::from_secs(5), timing::save);
        }
    });
    if heard.is_err() {
        slint::Timer::single_shot(std::time::Duration::from_secs(2), print::warm_up);
        slint::Timer::single_shot(std::time::Duration::from_secs(7), timing::save);
    }

    // Back up on close (skipped for demo, snapshot, and self-test runs).
    if !args.demo && args.snapshot.is_none() && !args.selftest {
        let c = ctx.clone();
        ui.window().on_close_requested(move || {
            admin::backup_on_close(&c);
            slint::CloseRequestResponse::HideWindow
        });
    }
    if args.selftest {
        selftest::schedule(&ctx);
    }
    if let Some((page, out)) = args.snapshot {
        snapshot::schedule(&ctx, page, out);
    }
    ui.run()?;
    ctx.counter.borrow_mut().clear();
    // A bill sent to the printer just before closing still prints.
    print::finish(std::time::Duration::from_secs(20));
    timing::save();
    drop(bill_state);
    ctx.bill_state.borrow_mut().take();
    drop(ctx);
    if let Some(g) = guard {
        g.closed();
    }
    // The owner pressed Update: the data is put away, so the new version goes in now.
    update::install_if_ready(real.then_some(data_dir.as_path()));
    Ok(())
}

/// Opens the window filling the screen (PRD §4.5; the owner, 2026-11-29: it opened part off
/// the screen and things seemed missing). Maximized rather than full screen, so the close
/// button and the taskbar stay; restored, it is a size that fits a 1366 × 768 screen, at its
/// top, not part off it.
fn open_maximized(ui: &AppWindow) {
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;
    let window = ui.window();
    window.set_size(slint::LogicalSize::new(1200.0, 640.0));
    window.set_position(slint::LogicalPosition::new(40.0, 8.0));
    window.set_maximized(true);
    // Once on screen, maximize again if the system opened it otherwise.
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
        if let Some(ui) = weak.upgrade() {
            ui.window().with_winit_window(|w| {
                if !w.is_maximized() {
                    w.set_maximized(false);
                    w.set_maximized(true);
                }
            });
        }
    });
}

/// Keeps `Rc<Ctx>` alive for callbacks without reference cycles in the UI.
pub type Shared = Rc<ctx::Ctx>;
