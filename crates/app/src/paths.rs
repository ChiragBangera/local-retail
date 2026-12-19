//! Platform data locations (PRD §20: live database in the OS application-data folder,
//! backups in a human-visible Documents folder).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set for --selftest and --snapshot: never print or open anything outside the app.
static DRY_RUN: AtomicBool = AtomicBool::new(false);

pub fn set_dry_run(on: bool) {
    DRY_RUN.store(on, Ordering::Relaxed);
}

pub fn dry_run() -> bool {
    DRY_RUN.load(Ordering::Relaxed)
}

/// Set for the demo, an empty trial shop, the self-test and pictures, whose data is thrown
/// away. What they save stays out of the shop's own files too (2026-12-20: a picture run's
/// bill was written over the real one with the same number).
static THROWAWAY: AtomicBool = AtomicBool::new(false);

pub fn set_throwaway(on: bool) {
    THROWAWAY.store(on, Ordering::Relaxed);
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LOCAL_RETAIL_DATA") {
        return PathBuf::from(p);
    }
    if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("Local Retail")
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support").join("Local Retail")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local").join("share"))
            .join("local-retail")
    }
}

pub fn db_path() -> PathBuf {
    data_dir().join("shop.sqlite3")
}

pub fn demo_db_path() -> PathBuf {
    std::env::temp_dir().join("local-retail-demo").join("demo-shop.sqlite3")
}

/// `--fresh`: an empty throwaway shop, apart from the demo's so both can be open.
pub fn fresh_db_path() -> PathBuf {
    std::env::temp_dir().join("local-retail-fresh").join("fresh-shop.sqlite3")
}

/// The Documents folder, where people find what the app saves.
fn documents() -> PathBuf {
    if THROWAWAY.load(Ordering::Relaxed) { std::env::temp_dir().join("local-retail-demo").join("Documents") } else { home().join("Documents") }
}

/// `Documents/Local Retail Backups`, the suggested backup folder (PRD rev 0.14).
pub fn default_backup_dir() -> PathBuf {
    documents().join("Local Retail Backups")
}

/// `Documents/Local Retail Bills`, for bills saved as a PDF.
pub fn bills_dir() -> PathBuf {
    documents().join("Local Retail Bills")
}

/// `Documents/Local Retail Reports`, for reports, GST files, statements and import templates.
pub fn reports_dir() -> PathBuf {
    documents().join("Local Retail Reports")
}

pub fn platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

/// Opens a file or URL with the system's default app.
/// Starts a helper program (PowerShell, cmd) without a window of its own. Windows otherwise
/// opens a console for it that flashes up and closes (the shop PC, 2026-11-25: opening
/// Settings or printing a bill flashed PowerShell). Nothing changes on macOS and Linux.
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn open_external(target: &str) -> std::io::Result<()> {
    if dry_run() {
        eprintln!("(dry run) would open {target}");
        return Ok(());
    }
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", target]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(target);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target);
        c
    };
    quiet(&mut cmd).spawn().map(|_| ())
}
