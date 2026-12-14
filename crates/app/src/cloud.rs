//! Cloud backup on the Backup page (PRD §20.2, §24 Phase 5 B1): turning it on with a key the
//! owner prints and types back, a locked copy of every checked backup made away from the
//! window's thread, checking the printed key now and then, and opening a locked copy to
//! restore. The store keeps the settings and records; [`retail_store::cloud`] does the files.
//!
//! The key's secret half lives only in this window while it is shown, and in the printer's
//! copies for a minute; it is never saved.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use retail_store::backup::BackupRecord;
use retail_store::cloud::{self, CloudBackup, CloudCopy, NewKey};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::Shared;
use crate::ctx::later;
use crate::{Cloud, CloudPlace, fmt};

thread_local! {
    /// The key just made, until it is typed back or the window closes.
    static PENDING: RefCell<Option<NewKey>> = const { RefCell::new(None) };
    /// The cloud folders found on this computer, as the window lists them.
    static PLACES: RefCell<Vec<(String, PathBuf)>> = const { RefCell::new(Vec::new()) };
    /// The locked copy being made away from the window's thread.
    static RUNNING: RefCell<Option<std::thread::JoinHandle<()>>> = const { RefCell::new(None) };
    /// The key typed in a check that worked, for Print the key again, until the window closes.
    static CHECKED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// What the copy being made came to: the backup, the copy, and whether it was made by hand.
static DONE: Mutex<Option<(BackupRecord, CloudCopy, bool)>> = Mutex::new(None);

/// Where the locked copies go inside a cloud folder.
const SUBFOLDER: &str = "Local Retail backups";

fn running() -> bool {
    RUNNING.with(|r| r.borrow().as_ref().is_some_and(|h| !h.is_finished()))
}

/// How the copy after a backup is made.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Away from the window's thread; the window never waits.
    Background,
    /// Now, when the window is closing anyway.
    Now,
}

/// After a checked backup: a locked copy in the cloud folder, if cloud backup is on. A copy
/// still being made means this one is skipped: the next backup is copied.
pub fn copy_after(ctx: &Shared, rec: &BackupRecord, manual: bool, when: When) {
    let Some(cb) = ctx.store.borrow().cloud_backup().ok().flatten() else { return };
    if running() {
        return;
    }
    // The folder the app made inside OneDrive or Google Drive comes back if it was deleted;
    // OneDrive itself gone is a failed copy that says so.
    if !cb.dir.exists() && cb.dir.parent().is_some_and(Path::exists) {
        let _ = std::fs::create_dir_all(&cb.dir);
    }
    let (src, dir, lock, rec) = (PathBuf::from(&rec.path), cb.dir, cb.lock, rec.clone());
    // The demo, its snapshots, and the self-test work on small files beside a made-up shop,
    // and check the result straight away: no waiting for a thread there.
    let when = if ctx.data_dir.borrow().is_none() { When::Now } else { when };
    match when {
        When::Now => {
            let copy = cloud::make_copy(&src, &dir, &lock);
            finish(ctx, rec, copy, manual);
        }
        When::Background => {
            let handle = std::thread::spawn(move || {
                let copy = cloud::make_copy(&src, &dir, &lock);
                if let Ok(mut d) = DONE.lock() {
                    *d = Some((rec, copy, manual));
                }
                later(take_done);
            });
            RUNNING.with(|r| *r.borrow_mut() = Some(handle));
            refresh(ctx);
        }
    }
}

fn take_done(ctx: &Shared) {
    let done = DONE.lock().ok().and_then(|mut d| d.take());
    if let Some((rec, copy, manual)) = done {
        RUNNING.with(|r| r.borrow_mut().take());
        finish(ctx, rec, copy, manual);
    }
}

fn finish(ctx: &Shared, rec: BackupRecord, copy: CloudCopy, manual: bool) {
    let recorded = ctx.store.borrow_mut().record_cloud_copy(&rec, &copy);
    if let Err(e) = recorded {
        ctx.error(&e);
    } else if copy.error.is_empty() {
        let keep = ctx.store.borrow().cloud_backup().ok().flatten().map_or(cloud::DEFAULT_KEEP, |c| c.keep);
        let _ = ctx.store.borrow().prune_cloud_backups(keep);
        if manual {
            ctx.toast("Locked copy made and checked in the cloud folder", "success");
        }
    } else if manual {
        ctx.toast(format!("Backup made, but the locked copy in the cloud folder failed: {}", copy.error), "warning");
    }
    crate::admin::refresh_backup(ctx);
    crate::home::refresh_badges(ctx);
}

/// When the window closes: waits for a copy still being made, so the folder never keeps half
/// of one, and records it.
pub fn wait_on_close(ctx: &Shared) {
    if let Some(h) = RUNNING.with(|r| r.borrow_mut().take()) {
        let _ = h.join();
    }
    take_done(ctx);
}

/// Cloud backup, what the Backup page says about its copies, and whether all is well: a
/// locked copy no older than a week before the main folder's last backup.
pub fn state(ctx: &Shared) -> Option<(CloudBackup, String, bool)> {
    let store = ctx.store.borrow();
    let cb = store.cloud_backup().ok().flatten()?;
    if running() {
        return Some((cb, "Making a locked copy of the backup now…".into(), true));
    }
    let last = store.last_cloud_backup().ok().flatten();
    let main = store.last_verified_backup().ok().flatten();
    // The newest try, when it failed after the last copy that worked.
    let failed = store.backups(40).ok().and_then(|l| l.into_iter().find(|b| b.cloud)).filter(|b| !b.verified).map(|b| b.error);
    drop(store);
    let day = |at: &str| retail_store::clock::parse_date(at.get(..10).unwrap_or("")).ok();
    let when = |at: &str| {
        let d = at.get(..10).unwrap_or("");
        if d == retail_store::clock::fmt_date(retail_store::clock::today()) { format!("today at {}", at.get(11..16).unwrap_or("")) } else { fmt::date_text(d) }
    };
    let failed_note = failed.as_ref().map(|e| format!(" The last try failed: {e}.")).unwrap_or_default();
    let (note, ok) = match (last, main) {
        (None, Some(_)) => (format!("No locked copy there yet.{failed_note} Check the folder is there, and press Back up now."), false),
        (None, None) => ("Every backup is locked and copied here.".into(), true),
        (Some(l), m) => {
            let behind = match (day(&l.at), m.as_ref().and_then(|m| day(&m.at))) {
                (Some(a), Some(b)) => (b - a).whole_days() > 7,
                _ => false,
            };
            if behind && failed.is_some() {
                (format!("The last locked copy there is from {}.{failed_note}", when(&l.at)), false)
            } else if behind {
                (format!("The last locked copy there is from {}. Check that OneDrive or Google Drive is still signed in on this computer, then press Back up now.", when(&l.at)), false)
            } else {
                (format!("Last locked copy {}, checked.{failed_note}", when(&l.at)), true)
            }
        }
    };
    Some((cb, note, ok))
}

/// Whether the owner should check the printed key: three months since the last check.
pub fn key_due(cb: &CloudBackup) -> bool {
    cb.days_since_check() >= cloud::CHECK_KEY_DAYS
}

pub fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    match state(ctx) {
        None => cl.set_on(false),
        Some((cb, note, ok)) => {
            cl.set_on(true);
            cl.set_dir(cb.dir.display().to_string().into());
            cl.set_note(note.into());
            cl.set_ok(ok);
            cl.set_keep(cb.keep.to_string().into());
            let date = |d: &str| if d.is_empty() { "not yet".to_string() } else { fmt::date_text(d) };
            let due = if key_due(&cb) { " · time to check it with the slip you keep at home" } else { "" };
            cl.set_key_note(format!("Key made {} · checked {}{due}", if cb.key_made.is_empty() { "earlier".to_string() } else { date(&cb.key_made) }, date(&cb.key_checked)).into());
            cl.set_key_due(key_due(&cb));
        }
    }
}

/// Text as a QR code for the screen, black on white with a quiet edge: the cloud key, and the
/// phone link test's invitation.
pub(crate) fn qr_image(text: &str) -> Image {
    let Ok(m) = retail_docs::qr::QrMatrix::encode(text) else { return Image::default() };
    let (quiet, scale) = (2, 4);
    let n = (m.size + 2 * quiet) * scale;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(n as u32, n as u32);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (mx, my) = ((i % n) / scale, (i / n) / scale);
        let dark = mx >= quiet && my >= quiet && m.is_dark(mx - quiet, my - quiet);
        let v = if dark { 0 } else { 255 };
        *px = Rgba8Pixel { r: v, g: v, b: v, a: 255 };
    }
    Image::from_rgba8(buf)
}

/// The cloud folders on this computer: OneDrive (it comes with Windows 11), Google Drive for
/// desktop, and Dropbox, each with the folder the copies would go in. Demo and test runs get
/// made-up ones beside the demo shop, so no real folder is shown.
fn find_places(demo: bool) -> Vec<(String, PathBuf)> {
    if demo {
        let base = std::env::temp_dir().join("local-retail-demo");
        return vec![("OneDrive".into(), base.join("OneDrive").join(SUBFOLDER)), ("Google Drive".into(), base.join("Google Drive").join("My Drive").join(SUBFOLDER))];
    }
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |label: &str, base: PathBuf| {
        if base.is_dir() && !found.iter().any(|(_, p)| p == &base) {
            found.push((label.to_string(), base));
        }
    };
    #[cfg(windows)]
    {
        for (var, label) in [("OneDriveConsumer", "OneDrive"), ("OneDrive", "OneDrive"), ("OneDriveCommercial", "OneDrive for work")] {
            if let Some(p) = std::env::var_os(var) {
                add(label, PathBuf::from(p));
            }
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(home);
            add("Google Drive", home.join("My Drive"));
            add("Dropbox", home.join("Dropbox"));
        }
        // Google Drive for desktop shows itself as a drive, G: unless that letter was taken.
        add("Google Drive", PathBuf::from("G:\\My Drive"));
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            if let Ok(dir) = std::fs::read_dir(home.join("Library").join("CloudStorage")) {
                let mut names: Vec<_> = dir.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
                names.sort();
                for (name, path) in names {
                    if name.starts_with("OneDrive") {
                        add("OneDrive", path);
                    } else if name.starts_with("GoogleDrive") {
                        add("Google Drive", path.join("My Drive"));
                    } else if name.starts_with("Dropbox") {
                        add("Dropbox", path);
                    }
                }
            }
            add("Dropbox", home.join("Dropbox"));
        }
    }
    found.into_iter().map(|(l, p)| (l, p.join(SUBFOLDER))).collect()
}

fn show_places(ctx: &Shared, places: Vec<(String, PathBuf)>) {
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    cl.set_places(fmt::model(places.iter().map(|(l, p)| CloudPlace { label: l.into(), path: p.display().to_string().into() }).collect()));
    cl.set_places_looked(true);
    if cl.get_setup_dir().is_empty() {
        if let Some((_, p)) = places.first() {
            cl.set_setup_dir(p.display().to_string().into());
        }
    }
    PLACES.with(|p| *p.borrow_mut() = places);
}

/// Opens the window that turns cloud backup on (`new_key` false) or gives it a new key.
pub fn open_setup(ctx: &Shared, new_key: bool) {
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    let key = cloud::new_key();
    cl.set_key_qr(qr_image(&key.secret));
    cl.set_key_text(cloud::key_lines(&key.secret).join("\n").into());
    PENDING.with(|p| *p.borrow_mut() = Some(key));
    cl.set_typed("".into());
    cl.set_setup_error("".into());
    cl.set_setup_busy(false);
    cl.set_setup_new_key(new_key);
    if !new_key {
        cl.set_setup_dir("".into());
        cl.set_setup_custom(false);
        cl.set_places(fmt::model(Vec::new()));
        cl.set_places_looked(false);
        let demo = ctx.data_dir.borrow().is_none();
        if demo {
            show_places(ctx, find_places(true));
        } else {
            // Looking at drives can be slow (a sleeping disk, a network drive): away from the
            // window's thread.
            std::thread::spawn(move || {
                let found = find_places(false);
                later(move |c| show_places(c, found));
            });
        }
    }
    cl.set_setup_open(true);
}

fn close_setup(ctx: &Shared) {
    PENDING.with(|p| p.borrow_mut().take());
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    cl.set_key_qr(Image::default());
    cl.set_key_text("".into());
    cl.set_typed("".into());
    cl.set_setup_open(false);
}

fn shop_and_width(ctx: &Shared) -> (String, String) {
    let store = ctx.store.borrow();
    let shop = store.company().map(|c| c.name).unwrap_or_default();
    let width = store.setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
    (shop, width)
}

/// Prints the key on the bill printer: the QR to scan, the key written out, and what it is for.
fn print_key(ctx: &Shared, secret: &str) {
    let (shop, width) = shop_and_width(ctx);
    let qr = retail_docs::qr::QrMatrix::encode(secret).map(|m| m.svg()).unwrap_or_default();
    let note = retail_docs::NoteData {
        shop_name: shop,
        title: "Backup recovery key".into(),
        qr,
        code: cloud::key_lines(secret),
        lines: vec![format!("Made on {}", retail_store::clock::display_date(retail_store::clock::today())), "Opens the locked backup copies in the cloud folder.".into()],
        footer: "Keep this at home, away from the shop. Without it nobody can open the cloud copies, not even you. To restore: Backup, Restore from the cloud folder, and scan this QR.".into(),
        width,
        ..Default::default()
    };
    crate::owners::print_secret_note(ctx, note, "backup-key", "the recovery key", "Write the key down instead");
}

fn confirm_setup(ctx: &Shared) {
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return ctx.toast("Only the owner can change this", "danger") };
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    let Some(lock) = PENDING.with(|p| p.borrow().as_ref().map(|k| k.lock.clone())) else { return };
    let new_key = cl.get_setup_new_key();
    let dir = if new_key {
        ctx.store.borrow().cloud_backup().ok().flatten().map(|c| c.dir)
    } else {
        Some(cl.get_setup_dir().to_string()).filter(|d| !d.trim().is_empty()).map(PathBuf::from)
    };
    let Some(dir) = dir else { return cl.set_setup_error("Choose where the locked copies go".into()) };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return cl.set_setup_error(format!("Could not make the folder {}: {e}", dir.display()).into());
    }
    let typed = cl.get_typed().to_string();
    let r = ctx.store.borrow_mut().turn_on_cloud_backup(&owner, &dir, &typed, &lock);
    match r {
        Ok(()) => {
            close_setup(ctx);
            ctx.toast(if new_key { "New recovery key in use. Keep the new slip; the old one still opens older copies" } else { "Cloud backup is on. Making the first locked copy…" }, "success");
            crate::admin::backup_now(ctx, "manual");
            refresh(ctx);
        }
        Err(e) => cl.set_setup_error(e.to_string().into()),
    }
}

fn open_key(ctx: &Shared, mode: &str, file: &Path) {
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    CHECKED.with(|c| c.borrow_mut().clear());
    cl.set_key_mode(mode.into());
    cl.set_key_file(file.display().to_string().into());
    cl.set_key_typed("".into());
    cl.set_key_error("".into());
    cl.set_key_done("".into());
    cl.set_key_busy(false);
    cl.set_key_open(true);
}

fn close_key(ctx: &Shared) {
    CHECKED.with(|c| c.borrow_mut().clear());
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    cl.set_key_typed("".into());
    cl.set_key_open(false);
}

/// Opens a locked copy chosen to restore: asks for the key first.
pub fn open_for_restore(ctx: &Shared, file: &Path) {
    open_key(ctx, "restore", file);
}

/// Where a locked copy is opened before the usual restore checks it.
fn opened_path() -> PathBuf {
    std::env::temp_dir().join("local-retail-opened-backup.sqlite3")
}

/// Removes the opened copy once it has been restored: the shop's data is not left in the
/// computer's temporary folder.
pub fn forget_opened() {
    let _ = std::fs::remove_file(opened_path());
}

fn confirm_key(ctx: &Shared) {
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return ctx.toast("Only the owner can do this", "danger") };
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();
    let typed = cl.get_key_typed().to_string();
    let file = PathBuf::from(cl.get_key_file().to_string());
    let mode = cl.get_key_mode().to_string();
    if let Err(e) = cloud::read_key(&typed) {
        return cl.set_key_error(e.into());
    }
    if mode == "check" {
        let lock = ctx.store.borrow().cloud_backup().ok().flatten().map(|c| c.lock).unwrap_or_default();
        if cloud::lock_of(&typed).ok().as_deref() != Some(lock.as_str()) {
            return cl.set_key_error("That is not the key the copies are locked with now: it may be an older key, which still opens older copies. Find the newest slip".into());
        }
    }
    cl.set_key_error("".into());
    cl.set_key_busy(true);
    let shown = file.display().to_string();
    let key_text = typed.clone();
    let work = move || {
        let key = cloud::read_key(&key_text);
        key.and_then(|k| if mode == "check" { cloud::check_key(&file, &k) } else { cloud::open_copy(&file, &k, &opened_path()) }).map(|()| mode)
    };
    let done = move |c: &Shared, result: Result<String, String>| key_result(c, result, &owner, typed, shown);
    if ctx.data_dir.borrow().is_none() {
        // The demo and the self-test: small files, checked straight away.
        done(ctx, work());
    } else {
        std::thread::spawn(move || {
            let result = work();
            later(move |c| done(c, result));
        });
    }
}

/// What opening or checking a copy came to: `Ok` with "check" or "restore".
fn key_result(c: &Shared, result: Result<String, String>, owner: &retail_store::setup::User, typed: String, shown: String) {
    let ui = c.ui();
    let cl = ui.global::<Cloud>();
    cl.set_key_busy(false);
    if !cl.get_key_open() {
        return;
    }
    match result.as_deref() {
        Err(e) => cl.set_key_error(e.into()),
        Ok("check") => {
            if let Err(e) = c.store.borrow_mut().note_cloud_key_checked(owner) {
                return c.error(&e);
            }
            CHECKED.with(|k| *k.borrow_mut() = typed);
            cl.set_key_typed("".into());
            cl.set_key_done(format!("It opened the newest locked copy whole ({}). The app asks again in three months.", file_name(&shown)).into());
            refresh(c);
            crate::home::refresh_badges(c);
        }
        Ok(_) => {
            close_key(c);
            crate::admin::offer_restore(c, opened_path(), shown);
        }
    }
}

/// The demo's key check that worked, for its snapshot.
pub fn demo_checked(ctx: &Shared) {
    let last = ctx.store.borrow().last_cloud_backup().ok().flatten();
    if let Some(b) = last {
        open_key(ctx, "check", Path::new(&b.path));
        let ui = ctx.ui();
        ui.global::<Cloud>().set_key_done(format!("It opened the newest locked copy whole ({}). The app asks again in three months.", file_name(&b.path)).into());
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let cl = ui.global::<Cloud>();

    let c = ctx.clone();
    cl.on_turn_on(move || {
        if !c.is_owner() {
            return c.toast("Only the owner can change this", "danger");
        }
        open_setup(&c, false);
    });
    let c = ctx.clone();
    cl.on_new_key(move || {
        if !c.is_owner() {
            return c.toast("Only the owner can change this", "danger");
        }
        open_setup(&c, true);
    });
    let c = ctx.clone();
    cl.on_pick_place(move |i| {
        let place = PLACES.with(|p| p.borrow().get(i as usize).map(|(_, d)| d.clone()));
        if let Some(d) = place {
            let ui = c.ui();
            let cl = ui.global::<Cloud>();
            cl.set_setup_dir(d.display().to_string().into());
            cl.set_setup_custom(false);
        }
    });
    let c = ctx.clone();
    cl.on_choose_other(move || {
        let ui = c.ui();
        let cl = ui.global::<Cloud>();
        let start = Some(cl.get_setup_dir().to_string()).filter(|d| !d.is_empty()).map(PathBuf::from).and_then(|d| d.parent().map(Path::to_path_buf));
        let mut dlg = rfd::FileDialog::new().set_title("Choose the folder OneDrive or Google Drive keeps in the cloud");
        if let Some(s) = start {
            dlg = dlg.set_directory(s);
        }
        if let Some(dir) = dlg.pick_folder() {
            cl.set_setup_dir(dir.display().to_string().into());
            cl.set_setup_custom(true);
        }
    });
    let c = ctx.clone();
    cl.on_print_key(move || {
        let secret = PENDING.with(|p| p.borrow().as_ref().map(|k| k.secret.clone()));
        if let Some(s) = secret {
            print_key(&c, &s);
        }
    });
    let c = ctx.clone();
    cl.on_confirm_setup(move || confirm_setup(&c));
    let c = ctx.clone();
    cl.on_close_setup(move || close_setup(&c));

    let c = ctx.clone();
    cl.on_change_dir(move || {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return c.toast("Only the owner can change this", "danger") };
        let Some(cb) = c.store.borrow().cloud_backup().ok().flatten() else { return };
        let start = cb.dir.parent().map(Path::to_path_buf).unwrap_or(cb.dir.clone());
        let Some(dir) = rfd::FileDialog::new().set_title("Choose the folder OneDrive or Google Drive keeps in the cloud").set_directory(&start).pick_folder() else { return };
        let r = c.store.borrow_mut().set_cloud_backup_dir(&owner, &dir);
        match r {
            Ok(()) => {
                c.toast("Cloud folder changed. Making a locked copy there…", "success");
                crate::admin::backup_now(&c, "manual");
            }
            Err(e) => c.error(&e),
        }
        refresh(&c);
    });
    let c = ctx.clone();
    cl.on_save_keep(move || {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        let ui = c.ui();
        let text = ui.global::<Cloud>().get_keep().to_string();
        let r = match text.trim().parse::<usize>() {
            Ok(n) => c.store.borrow_mut().set_cloud_keep(&owner, n),
            Err(_) => Err(retail_store::StoreError::Invalid("Type how many copies to keep, such as 14".into())),
        };
        match r {
            Ok(()) => c.toast(format!("The cloud folder keeps the newest {} copies", text.trim()), "success"),
            Err(e) => c.error(&e),
        }
        refresh(&c);
    });
    let c = ctx.clone();
    cl.on_confirm_off(move || {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return c.toast("Only the owner can change this", "danger") };
        let r = c.store.borrow_mut().turn_off_cloud_backup(&owner);
        c.ui().global::<Cloud>().set_off_open(false);
        match r {
            Ok(()) => c.toast("Cloud backup is off. The copies already there stay, and your key still opens them", "success"),
            Err(e) => c.error(&e),
        }
        refresh(&c);
        crate::home::refresh_badges(&c);
    });
    let c = ctx.clone();
    cl.on_check_key(move || {
        if !c.is_owner() {
            return c.toast("Only the owner can do this", "danger");
        }
        let last = c.store.borrow().last_cloud_backup().ok().flatten();
        match last {
            Some(b) if Path::new(&b.path).exists() => open_key(&c, "check", Path::new(&b.path)),
            _ => c.toast("No locked copy to check yet. Press Back up now first", "warning"),
        }
    });
    let c = ctx.clone();
    cl.on_restore(move || {
        if !c.is_owner() {
            return c.toast("Only the owner can restore a backup", "danger");
        }
        let Some(cb) = c.store.borrow().cloud_backup().ok().flatten() else { return };
        if let Some(file) = rfd::FileDialog::new().set_title("Choose a locked copy to restore").set_directory(&cb.dir).add_filter("Locked backup copy", &["age"]).pick_file() {
            open_for_restore(&c, &file);
        }
    });
    let c = ctx.clone();
    cl.on_confirm_key(move || confirm_key(&c));
    let c = ctx.clone();
    cl.on_print_again(move || {
        let secret = CHECKED.with(|k| k.borrow().clone());
        if let Ok(id) = cloud::read_key(&secret) {
            let _ = id;
            let clean: String = secret.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
            print_key(&c, &clean);
        }
    });
    let c = ctx.clone();
    cl.on_close_key(move || close_key(&c));
}
