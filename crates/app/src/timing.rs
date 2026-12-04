//! How long starting and opening pages take, for finding what makes the app slow
//! (2026-11-28). `LR_TIMING=1 local-retail …` prints each step's time since the start. With
//! the shop's real data the start's steps, and any page that took long to open, are kept in
//! `timings.txt` beside the data (times only, nothing about the shop), so a slow start on the
//! shop's computer can be looked into.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ON: OnceLock<bool> = OnceLock::new();
static STEPS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// A page that takes this long to open is noted.
pub const SLOW_MS: u128 = 300;

pub fn on() -> bool {
    *ON.get_or_init(|| std::env::var_os("LR_TIMING").is_some())
}

/// Notes a step and the time since the first call.
pub fn mark(step: &str) {
    let start = *START.get_or_init(Instant::now);
    let line = format!("{:>6} ms  {step}", start.elapsed().as_millis());
    if on() {
        eprintln!("{line}");
    }
    if let Ok(mut s) = STEPS.lock() {
        // A long session does not grow it without end.
        if s.len() < 200 {
            s.push(line);
        }
    }
}

/// A page being opened: when it was asked for, until it is on screen.
static OPENING: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// A page was asked for (its rows filled in by now).
pub fn opening(page: &str) {
    if let Ok(mut o) = OPENING.lock() {
        *o = Some((page.to_string(), Instant::now()));
    }
}

/// A frame was drawn: a page asked for is now on screen, rows and all. Noted when slow.
pub fn drawn() {
    let Some((page, at)) = OPENING.lock().ok().and_then(|mut o| o.take()) else { return };
    let ms = at.elapsed().as_millis();
    if on() || ms >= SLOW_MS {
        mark(&format!("{page} on screen in {ms} ms"));
    }
}

/// The steps are kept in `dir` when [`save`] is called (real data only).
pub fn keep_in(dir: &Path) {
    let _ = FILE.set(dir.join("timings.txt"));
}

/// Writes the steps so far, replacing the last start's.
pub fn save() {
    let Some(file) = FILE.get() else { return };
    let steps = STEPS.lock().map(|s| s.join("\n")).unwrap_or_default();
    let head = format!("Local Retail {} started {}. Times since the app started:\n", env!("CARGO_PKG_VERSION"), retail_store::clock::now_string());
    let _ = std::fs::write(file, format!("{head}{steps}\n"));
}
