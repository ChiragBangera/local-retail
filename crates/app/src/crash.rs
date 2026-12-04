//! When the app closes unexpectedly (PRD §24 Release hardening R3, built 2026-11-22): a short
//! note is kept in the data folder's `Crash notes` (the time, the version, the computer's
//! system, and what failed, never bills, customers, or amounts), and the next start tells the
//! owner on Home, with what to check. A start after the app did not close properly (a power cut,
//! the computer switched off) is said too, once the data has been checked.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static NOTES: OnceLock<PathBuf> = OnceLock::new();

/// The folder the notes go in, inside the shop's data folder.
pub fn notes_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("Crash notes")
}

/// Keeps a note whenever the app fails, before the system's own handling.
pub fn install(data_dir: &Path) {
    let dir = notes_dir(data_dir);
    if NOTES.set(dir).is_err() {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = NOTES.get() {
            let at = retail_store::clock::now_string();
            let what = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown".into());
            // Only the first line, cut short: the note is for finding the fault, not the data.
            let what: String = what.lines().next().unwrap_or("").chars().take(300).collect();
            let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            let text = format!(
                "Local Retail closed unexpectedly.\nWhen: {at}\nVersion: {}\nSystem: {} {}\nWhat failed: {what}\nWhere: {place}\n\nThis note holds no bills, customers, or amounts. Saved bills and stock are kept in the shop's data.\n",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
            );
            let stamp: String = at.chars().filter(|c| c.is_ascii_digit()).collect();
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(format!("crash-{stamp}.txt")), text);
        }
        before(info);
    }));
}

/// Notes not yet shown to the owner, newest first: (file, when).
pub fn unseen(data_dir: &Path) -> Vec<(PathBuf, String)> {
    let dir = notes_dir(data_dir);
    let mut notes: Vec<(PathBuf, String)> = std::fs::read_dir(&dir)
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt") && !n.ends_with(".seen.txt")))
                .map(|p| {
                    let when = std::fs::read_to_string(&p).ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("When: ").map(str::to_string))).unwrap_or_default();
                    (p, when)
                })
                .collect()
        })
        .unwrap_or_default();
    notes.sort_by(|a, b| b.1.cmp(&a.1));
    notes
}

/// The owner has seen the notes: they stay in the folder, marked seen.
pub fn mark_seen(data_dir: &Path) {
    for (p, _) in unseen(data_dir) {
        let seen = p.with_extension("seen.txt");
        let _ = std::fs::rename(&p, seen);
    }
}
