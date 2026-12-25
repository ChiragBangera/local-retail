//! How long starting and opening pages take, for finding what makes the app slow
//! (2026-11-28). `LR_TIMING=1 local-retail …` prints each step's time since the start. With
//! the shop's real data the start's steps, and any page that took long to open, are kept in
//! `timings.txt` beside the data (times only, nothing about the shop), so a slow start on the
//! shop's computer can be looked into. How long each print took is kept the same way in
//! `print-times.txt`, through restarts, for the last [`PRINTS_KEPT`] of them.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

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

/// How many prints `print-times.txt` goes back.
const PRINTS_KEPT: usize = 50;

/// One print, for `print-times.txt`: what kind of paper and how long, never whose or which
/// (no numbers, names, or printers).
pub struct Print {
    pub kind: &'static str,
    /// How it went to the printer: "printer dots", "pictures".
    pub how: &'static str,
    /// From being asked for by the printing thread until ready to send.
    pub layout: Duration,
    /// Until the system had taken it; the printer may still be printing.
    pub sending: Duration,
    pub pages: usize,
    pub bytes: usize,
}

/// Keeps how long a print took (real data only).
pub fn printed(p: &Print) {
    if on() {
        eprintln!("{}", print_line(p));
    }
    if let Some(file) = FILE.get() {
        add_print(&file.with_file_name("print-times.txt"), p);
    }
}

fn print_line(p: &Print) -> String {
    format!("{:<15} {:<19} {:>7} {:>7} {:>6} {:>9}", p.kind, p.how, p.layout.as_millis(), p.sending.as_millis(), p.pages, p.bytes)
}

/// Adds a print to `file`, leaving out the oldest past [`PRINTS_KEPT`].
fn add_print(file: &Path, p: &Print) {
    let before = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines: Vec<String> = before.lines().skip(1).map(String::from).collect();
    lines.push(print_line(p));
    let kept = lines.split_off(lines.len().saturating_sub(PRINTS_KEPT));
    let head = format!("{:<15} {:<19} {:>7} {:>7} {:>6} {:>9}", "Kind", "Sent as", "Draw ms", "Send ms", "Pages", "Bytes");
    let _ = std::fs::write(file, format!("{head}\n{}\n", kept.join("\n")));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last fifty prints are kept, newest last, under one line of headings.
    #[test]
    fn the_last_prints_are_kept() {
        let dir = std::env::temp_dir().join(format!("lr-print-times-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("print-times.txt");
        let _ = std::fs::remove_file(&file);
        for i in 1..=53 {
            add_print(&file, &Print { kind: "receipt", how: "printer dots", layout: Duration::from_millis(40), sending: Duration::from_millis(12), pages: 1, bytes: 20_000 + i });
        }
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 51, "{text}");
        assert!(lines[0].starts_with("Kind") && text.matches("Kind").count() == 1);
        assert_eq!(lines[1].split_whitespace().collect::<Vec<_>>(), ["receipt", "printer", "dots", "40", "12", "1", "20004"]);
        assert!(lines[50].ends_with("20053"));
    }
}
