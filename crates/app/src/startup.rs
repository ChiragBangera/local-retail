//! Starting safely (PRD §24 Release hardening R1 and R2, built 2026-11-22): one copy of the app
//! at a time on a computer; the shop's data looked at before it is opened (a newer version's
//! data refused, a checked copy kept before an update changes it, a check after the app did not
//! close properly); and a plain window saying what to do when the app cannot start, instead of
//! the window silently not appearing.

use std::fs::File;
use std::path::{Path, PathBuf};

use retail_store::startup::{DataState, Health, copy_before_update, health, inspect, quick_check, restore_in_place};
use slint::ComponentHandle;

use crate::ProblemWindow;

/// Held while the app runs: the lock that keeps a second copy out, and the note that says the
/// app is running (left behind when it does not close properly).
pub struct Guard {
    _lock: Option<File>,
    running: PathBuf,
    /// The app did not close properly last time.
    pub unclean: bool,
}

impl Guard {
    /// Called when the app closes normally.
    pub fn closed(self) {
        let _ = std::fs::remove_file(&self.running);
    }
}

/// Why the app cannot start, in plain words.
#[derive(Debug)]
pub struct Problem {
    pub heading: String,
    pub text: String,
    pub detail: String,
    /// Offer Restore a backup….
    pub restore: bool,
}

/// Takes the one-copy lock in the folder that holds the shop's data.
pub fn take_lock(dir: &Path) -> Result<Guard, Problem> {
    let _ = std::fs::create_dir_all(dir);
    let lock = File::options().create(true).truncate(false).write(true).open(dir.join("app.lock"));
    let lock = match lock {
        Ok(f) => f,
        // A folder the app cannot write to shows up when the data is opened, with its reason.
        Err(_) => return Ok(Guard { _lock: None, running: dir.join("running.txt"), unclean: false }),
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(Problem {
                heading: "Local Retail is already open".into(),
                text: "Look for its window on the taskbar. Only one copy can be open on this computer, so two windows never change the same bills and stock at once.".into(),
                detail: String::new(),
                restore: false,
            });
        }
        // Locks may not work on some drives; the app still starts.
        Err(std::fs::TryLockError::Error(_)) => {}
    }
    let running = dir.join("running.txt");
    let unclean = running.exists();
    let _ = std::fs::write(&running, format!("Local Retail {} started {}\n", env!("CARGO_PKG_VERSION"), retail_store::clock::now_string()));
    Ok(Guard { _lock: Some(lock), running, unclean })
}

fn cannot_start(detail: String) -> Problem {
    Problem {
        heading: "Local Retail could not start".into(),
        text: "Open it again. If this keeps happening, restore the last backup, or call whoever set up this computer.".into(),
        detail,
        restore: true,
    }
}

/// An update about to change the shop's data: the checked copy made first, and the data's
/// figures before it, to compare after ([`after_update`]).
pub struct Pending {
    pub copy: PathBuf,
    pub before: Option<Health>,
}

/// Looks at the shop's data before it is opened, and makes it safe to open. When this version
/// is about to change the data, a checked copy is kept and its figures are read.
pub fn check_data(db: &Path, data_dir: &Path, unclean: bool) -> Result<Option<Pending>, Problem> {
    let damaged = |detail: String| Problem {
        heading: "The shop's data is damaged".into(),
        text: "Restore the last backup: choose Restore a backup… and pick the newest file in your backup folder (Documents → Local Retail Backups, or the pen drive). The damaged data is kept aside, not deleted. Bills made after that backup need to be entered again.".into(),
        detail,
        restore: true,
    };
    let state = inspect(db).map_err(damaged)?;
    if let DataState::Newer { unknown } = &state {
        return Err(Problem {
            heading: "This data needs a newer Local Retail".into(),
            text: "The shop's data was last opened by a newer version of the app. This copy is older, so it does not open it, to keep every record safe. Install the newer version again; the data is untouched.".into(),
            detail: format!("changes this version does not know: {}", unknown.join(", ")),
            restore: false,
        });
    }
    if unclean && state != DataState::New {
        quick_check(db).map_err(damaged)?;
    }
    if let DataState::NeedsUpdate { .. } = state {
        let copy = copy_before_update(db, &data_dir.join("Copies before updates")).map_err(|e| Problem {
            heading: "The update could not start".into(),
            text: "Before an update changes the shop's data, the app keeps a checked copy of it. That copy could not be made, so nothing was changed. Make some space on the computer's disk and open the app again.".into(),
            detail: e,
            restore: false,
        })?;
        return Ok(Some(Pending { before: health(&copy).ok(), copy }));
    }
    Ok(None)
}

/// The update could not change the data, or changed it for the worse: the copy made just
/// before goes back in its place, so the data is exactly as the earlier version left it.
fn put_back(db: &Path, data_dir: &Path, pending: &Pending, why: &str) -> Problem {
    let undone = restore_in_place(&pending.copy, db, &data_dir.join("Set aside"));
    match undone {
        Ok(kept) => Problem {
            heading: "The update was undone".into(),
            text: format!(
                "This version could not update the shop's data safely ({why}), so the data was put back exactly as it was before the update. Nothing is lost. Install the earlier version of Local Retail again, or call whoever set up this computer."
            ),
            detail: format!("The data as the update left it is kept in {}.", kept.display()),
            restore: false,
        },
        Err(e) => Problem {
            heading: "The update did not finish".into(),
            text: format!(
                "This version could not update the shop's data safely ({why}). Restore the copy made just before the update: choose Restore a backup… and pick the newest file in the folder Copies before updates, next to the shop's data."
            ),
            detail: format!("The copy is {}. It could not be put back by itself: {e}", pending.copy.display()),
            restore: true,
        },
    }
}

/// The data could not be opened while an update was changing it: the copy goes back.
pub fn update_failed(db: &Path, data_dir: &Path, pending: &Pending, e: &retail_store::StoreError) -> Problem {
    let mut p = put_back(db, data_dir, pending, "the change stopped part way");
    p.detail = format!("{} What went wrong: {e}", p.detail);
    p
}

/// After this version changed the shop's data: the books, the stock, and every record must be
/// as they were. `Ok(true)` when they were checked and are; `Ok(false)` when the figures before
/// could not be read; anything worse puts the copy back. Call with the store closed when it
/// fails, as the file is replaced.
pub fn worse_after_update(db: &Path, pending: &Pending) -> Result<bool, String> {
    let Some(before) = &pending.before else { return Ok(false) };
    let after = health(db)?;
    let worse = after.worse_than(before);
    if worse.is_empty() { Ok(true) } else { Err(worse.join("; ")) }
}

/// [`worse_after_update`] failed: the copy goes back.
pub fn harmed_by_update(db: &Path, data_dir: &Path, pending: &Pending, worse: &str) -> Problem {
    put_back(db, data_dir, pending, worse)
}

/// The data could not be opened.
pub fn open_failed(e: &retail_store::StoreError) -> Problem {
    cannot_start(e.to_string())
}

/// Shows the problem window until it is closed.
pub fn show(p: Problem, db: PathBuf, data_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let w = ProblemWindow::new()?;
    w.set_heading(p.heading.into());
    w.set_text(p.text.into());
    w.set_detail(p.detail.into());
    w.set_can_restore(p.restore);
    let weak = w.as_weak();
    w.on_close_window(move || {
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
    let weak = w.as_weak();
    w.on_restore(move || {
        let Some(w) = weak.upgrade() else { return };
        let start = crate::paths::default_backup_dir();
        let Some(file) = rfd::FileDialog::new().set_title("Choose a backup to restore").set_directory(&start).add_filter("Local Retail backup", &["sqlite3"]).pick_file() else { return };
        match restore_in_place(&file, &db, &data_dir.join("Set aside")) {
            Ok(kept) => {
                w.set_can_restore(false);
                w.set_done(format!("Restored from {}. Open Local Retail again and sign in. The old data was kept in {}.", file.display(), kept.display()).into());
            }
            Err(e) => w.set_detail(e.into()),
        }
    });
    // For checking the window's layout during development: LR_PROBLEM_SNAPSHOT=<out.png>.
    if let Some(out) = std::env::var_os("LR_PROBLEM_SNAPSHOT").map(PathBuf::from) {
        w.window().set_size(slint::PhysicalSize::new(600, 380));
        let weak = w.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(500), move || {
            if let Some(w) = weak.upgrade()
                && let Ok(buf) = w.window().take_snapshot()
            {
                let _ = crate::snapshot::write_png(&out, buf.width(), buf.height(), buf.as_bytes());
            }
            let _ = slint::quit_event_loop();
        });
    }
    w.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use retail_store::Store;
    use retail_store::setup::CompanySetup;

    use super::*;

    fn shop(name: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("lr-app-startup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let db = d.join("shop.sqlite3");
        let mut s = Store::open(&db).unwrap();
        s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        s.checkpoint().unwrap();
        (d, db)
    }

    fn sql(db: &Path, q: &str) {
        rusqlite::Connection::open(db).unwrap().execute_batch(q).unwrap();
    }

    /// A version whose update harms the data (here a record lost) does not keep
    /// it: the copy made just before goes back, and the app says so (the user, 2026-11-27).
    #[test]
    fn data_harmed_by_an_update_is_put_back() {
        let (d, db) = shop("harmed");
        // This version has one change to make to the data.
        sql(&db, "DELETE FROM schema_migrations WHERE name = '060_credits_and_edits'");
        let pending = check_data(&db, &d, false).unwrap().expect("an update is pending");
        let before = pending.before.clone().expect("the figures before were read");
        // The update ran...
        sql(&db, "INSERT INTO schema_migrations(name, applied_at) VALUES ('060_credits_and_edits', '2026-11-27 10:00:00')");
        assert!(worse_after_update(&db, &pending).unwrap(), "nothing worse: checked");
        // ...and lost the owner's record.
        sql(&db, "PRAGMA foreign_keys = OFF; DELETE FROM users;");
        let worse = worse_after_update(&db, &pending).unwrap_err();
        assert_eq!(worse, "1 of 1 people are missing");
        let p = harmed_by_update(&db, &d, &pending, &worse);
        assert_eq!(p.heading, "The update was undone");
        assert!(p.text.contains("put back exactly as it was") && p.text.contains(&worse), "{}", p.text);
        // The data is the copy from before the update; the harmed file is kept aside.
        assert_eq!(health(&db).unwrap(), before);
        assert_eq!(inspect(&db).unwrap(), DataState::NeedsUpdate { pending: 1 }, "as the earlier version left it");
        assert!(std::fs::read_dir(d.join("Set aside")).unwrap().count() >= 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An update that stops part way (here its change fails) leaves the data as it was before.
    #[test]
    fn an_update_that_stops_part_way_is_put_back() {
        let (d, db) = shop("stopped");
        sql(&db, "DELETE FROM schema_migrations WHERE name = '060_credits_and_edits'");
        let pending = check_data(&db, &d, false).unwrap().expect("an update is pending");
        let before = pending.before.clone().unwrap();
        // Its tables are already there, so the change fails.
        let e = Store::open(&db).err().expect("the change fails");
        let p = update_failed(&db, &d, &pending, &e);
        assert_eq!(p.heading, "The update was undone");
        assert!(p.detail.contains("already exists"), "{}", p.detail);
        assert_eq!(health(&db).unwrap(), before);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn data_that_needs_no_update_is_not_copied() {
        let (d, db) = shop("ready");
        assert!(check_data(&db, &d, false).unwrap().is_none());
        assert!(!d.join("Copies before updates").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
