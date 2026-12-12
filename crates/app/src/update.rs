//! Updates (PRD §24 Updates). The app asks the public updates site which version is newest
//! (only that: no shop data goes out), when it opens and every few hours unless the owner
//! switched it off, or when the owner presses Check now. A newer version shows a card for
//! everyone; only the owner may press Update. The update is downloaded and its signature
//! checked against the key built into the app, a backup is made, the app closes the way it
//! always does, and only then the new version is installed and opened.
//!
//! The signed installers and `latest.json` are attached to each version's release on the
//! public code repository, `ChiragBangera/local-retail` (from 1.0.18), where
//! `scripts/publish-update.sh` puts them. 1.0.17 and earlier asked the older
//! `local-retail-updates` repository, which carries versions up to 1.0.18.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::{Config, Update, WindowsConfig, WindowsUpdateInstallMode};
use slint::ComponentHandle;

use crate::{App, AppWindow, Shared};

/// The newest version's details, published with every release.
const FEED: &str = "https://github.com/ChiragBangera/local-retail/releases/latest/download/latest.json";
/// The public half of the key releases are signed with; the private half stays on the
/// developer's computer. Empty until `scripts/make-update-key.sh` has made it.
const PUBKEY: &str = include_str!("../../../packaging/update-key.pub");
const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The newer version found by the last check.
static FOUND: Mutex<Option<Update>> = Mutex::new(None);
/// Downloaded and checked, installed once the app has closed.
static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);

thread_local! {
    static TIMER: slint::Timer = slint::Timer::default();
    /// The app, for the download's result to come back to (weak, so closing still frees it).
    static CTX: RefCell<Weak<crate::ctx::Ctx>> = RefCell::new(Weak::new());
    /// The owner who pressed Update, in case the app locks while it downloads.
    static OWNER: RefCell<Option<retail_store::setup::User>> = const { RefCell::new(None) };
}

/// Where a failed install leaves its reason, beside the shop's data, for the next start.
const PROBLEM_FILE: &str = "update problem.txt";

fn set_up() -> bool {
    !PUBKEY.trim().is_empty()
}

fn current() -> Version {
    env!("CARGO_PKG_VERSION").parse().expect("the app's version is a version")
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    // Only the shop's real data looks for updates: never the demo, snapshots, or the self-test.
    let real = ctx.data_dir.borrow().is_some();
    app.set_updates_ready(set_up() && real);
    app.set_update_auto(ctx.store.borrow().update_checks_on());
    app.set_update_status(
        if !real {
            "Updates are off in the demo."
        } else if !set_up() {
            "Updates are not set up in this copy of the app."
        } else {
            ""
        }
        .into(),
    );

    let c = ctx.clone();
    app.on_update_check(move || check(&c, true));

    let c = ctx.clone();
    app.on_update_auto_changed(move |on| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return c.toast("Only the owner can change this", "danger") };
        let r = c.store.borrow_mut().set_update_checks(&owner, on);
        match r {
            Ok(()) => {
                c.toast(if on { "The app looks for new versions by itself" } else { "The app looks for new versions only when you press Check now" }, "success");
                schedule(&c);
            }
            Err(e) => c.error(&e),
        }
    });

    let c = ctx.clone();
    app.on_update_ask(move || ask(&c));

    let c = ctx.clone();
    app.on_update_confirmed(move || start(&c));

    let c = ctx.clone();
    app.on_update_later(move || c.ui().global::<App>().set_update_hidden(true));

    if real && set_up() {
        schedule(ctx);
    }
    if real {
        show_result(ctx);
    }
}

/// The first start after the owner pressed Update says whether it went in, and what is new.
fn show_result(ctx: &Shared) {
    let running = env!("CARGO_PKG_VERSION");
    let result = ctx.store.borrow_mut().take_update_result(running);
    let Ok(Some(r)) = result else { return };
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let problem = ctx.data_dir.borrow().as_ref().map(|d| d.join(PROBLEM_FILE));
    let reason = problem.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    if let Some(p) = &problem {
        let _ = std::fs::remove_file(p);
    }
    if r.installed {
        app.set_update_result("done".into());
        app.set_update_result_title(format!("Updated to version {running}").into());
        let checked = if ctx.checked_after_update.get() {
            "The shop's data was updated and checked: the books balance, the stock matches, and no record is missing."
        } else {
            "Bills, stock, customers, and settings are as they were."
        };
        app.set_update_result_text(checked.into());
        app.set_update_result_notes(r.notes.into());
        app.set_update_status(format!("Updated from {} to {running}.", r.from).into());
    } else {
        app.set_update_result("not-done".into());
        app.set_update_result_title("The update did not finish".into());
        let why = short_reason(reason.trim());
        app.set_update_result_text(
            format!(
                "This is still version {running}, and the shop's data is as it was. The owner can try again: Settings → Updates.{}",
                if why.is_empty() { String::new() } else { format!(" (What went wrong: {why})") }
            )
            .into(),
        );
        app.set_update_result_notes("".into());
    }
}

/// Starts (or stops) looking by itself: the first look shortly after opening, then every few
/// hours.
fn schedule(ctx: &Shared) {
    TIMER.with(|t| t.stop());
    let real = ctx.data_dir.borrow().is_some();
    if !(real && set_up() && ctx.store.borrow().update_checks_on()) {
        return;
    }
    let c = ctx.clone();
    TIMER.with(|t| {
        t.start(slint::TimerMode::SingleShot, FIRST_CHECK, move || {
            check(&c, false);
            let c2 = c.clone();
            TIMER.with(|t| t.start(slint::TimerMode::Repeated, CHECK_EVERY, move || check(&c2, false)));
        })
    });
}

/// Asks the updates site in the background. A check by hand says what it found; one by
/// itself stays quiet unless there is a new version (a shop is often offline).
fn check(ctx: &Shared, by_hand: bool) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    if !app.get_updates_ready() || app.get_update_state() == "downloading" {
        return;
    }
    if by_hand {
        app.set_update_status("Looking for a new version…".into());
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let found = look();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            show_found(&ui, found, by_hand);
        });
    });
}

fn config(feed: &str, pubkey: &str) -> Result<Config, String> {
    Ok(Config {
        endpoints: vec![feed.parse().map_err(|e: cargo_packager_updater::url::ParseError| e.to_string())?],
        pubkey: pubkey.trim().into(),
        // A small window with a progress bar; the installer opens the app again when done.
        windows: Some(WindowsConfig { installer_args: None, install_mode: Some(WindowsUpdateInstallMode::Passive) }),
    })
}

/// The HTTP client for the updates site. GitHub's download host has several addresses, and a
/// shop's internet can block one of them (seen 2026-11-25: one of four never answered, and the
/// updater waited on it until it gave up, so the shop PC "could not reach the updates site").
/// The connect timeout is shared among the addresses, so a silent one is left after a few
/// seconds and the next is tried, as a browser does.
fn client(total: Duration) -> Result<cargo_packager_updater::reqwest::blocking::Client, String> {
    cargo_packager_updater::reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(total)
        .user_agent(concat!("LocalRetail/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| with_causes(&e))
}

/// A GET that tries twice, since a blocked address is picked only some of the time.
fn get(url: &str, total: Duration) -> Result<cargo_packager_updater::reqwest::blocking::Response, String> {
    let c = client(total)?;
    let mut last = String::new();
    for _ in 0..2 {
        match c.get(url).send().and_then(|r| r.error_for_status()) {
            Ok(r) => return Ok(r),
            Err(e) => last = with_causes(&e),
        }
    }
    Err(last)
}

/// Where the app is installed, as the updater needs it to swap in a new copy (on macOS the
/// .app, elsewhere the folder of the program).
fn extract_path() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().map(std::path::Path::to_path_buf).ok_or("where the app is installed")?;
    if cfg!(target_os = "macos") && dir.display().to_string().contains("Contents/MacOS") {
        return dir.parent().and_then(|p| p.parent()).map(std::path::Path::to_path_buf).ok_or_else(|| "where the app is installed".to_string());
    }
    Ok(dir)
}

/// Asks a feed for a version newer than `current`; Ok(None) when there is none.
fn look_at(feed: &str, pubkey: &str, current: Version) -> Result<Option<Update>, String> {
    let target = cargo_packager_updater::target().ok_or("updates for this system")?;
    look_at_for(feed, pubkey, current, &target)
}

/// The same for the system `target` ("windows-x86_64").
fn look_at_for(feed: &str, pubkey: &str, current: Version, target: &str) -> Result<Option<Update>, String> {
    use cargo_packager_updater::RemoteRelease;
    let body = get(feed, Duration::from_secs(30))?.bytes().map_err(|e| with_causes(&e))?;
    let release: RemoteRelease = serde_json::from_slice(&body).map_err(|e| format!("the updates site's list could not be read: {e}"))?;
    if release.version <= current {
        return Ok(None);
    }
    let url = release.download_url(target).map_err(|e| e.to_string())?.clone();
    let signature = release.signature(target).map_err(|e| e.to_string())?.clone();
    let format = release.format(target).map_err(|e| e.to_string())?;
    Ok(Some(Update {
        config: config(feed, pubkey)?,
        body: release.notes.clone(),
        current_version: current.to_string(),
        version: release.version.to_string(),
        date: release.pub_date,
        target: target.to_string(),
        extract_path: extract_path()?,
        download_url: url,
        signature,
        timeout: None,
        headers: Default::default(),
        format,
    }))
}

/// Ok(None) when this is the newest version.
fn look() -> Result<Option<(String, String)>, String> {
    let found = look_at(FEED, PUBKEY, current())?;
    Ok(found.map(|u| {
        let shown = (u.version.trim_start_matches('v').to_string(), u.body.clone().unwrap_or_default());
        *FOUND.lock().unwrap() = Some(u);
        shown
    }))
}

/// Whether `bytes` carry the signature made with the update key (`cargo packager signer`:
/// base64 of a minisign signature and public key).
fn signed(bytes: &[u8], signature: &str, pubkey: &str) -> bool {
    use base64::Engine;
    let text = |b64: &str| base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok().and_then(|v| String::from_utf8(v).ok());
    let (Some(sig), Some(key)) = (text(signature), text(pubkey)) else { return false };
    match (minisign_verify::Signature::decode(&sig), minisign_verify::PublicKey::decode(&key)) {
        (Ok(sig), Ok(key)) => key.verify(bytes, &sig, true).is_ok(),
        _ => false,
    }
}

/// Downloads the update and checks its signature against the key built into the app; the
/// error is the sentence the owner sees.
fn download(update: &Update, on_chunk: impl Fn(usize, Option<u64>)) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let fail = |e: String| {
        log_error(&e);
        "The update could not be downloaded. Check the internet and try again. Nothing has changed.".to_string()
    };
    let mut resp = get(update.download_url.as_str(), Duration::from_secs(30 * 60)).map_err(fail)?;
    let total = resp.content_length();
    let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = resp.read(&mut chunk).map_err(|e| fail(e.to_string()))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        on_chunk(n, total);
    }
    if !signed(&bytes, &update.signature, &update.config.pubkey) {
        log_error("update check: the signature did not match");
        return Err("The download is not signed by Local Retail, so it was not installed. Nothing has changed.".into());
    }
    Ok(bytes)
}

fn show_found(ui: &AppWindow, found: Result<Option<(String, String)>, String>, by_hand: bool) {
    let app = ui.global::<App>();
    let when = time_now();
    match found {
        Ok(Some((version, notes))) => {
            if app.get_update_version() != version.as_str() {
                app.set_update_hidden(false);
            }
            app.set_update_version(version.clone().into());
            app.set_update_notes(notes.trim().into());
            app.set_update_state("".into());
            app.set_update_status(format!("Version {version} is ready to install. Looked at {when}.").into());
        }
        Ok(None) => {
            app.set_update_status(format!("This is the newest version. Looked at {when}.").into());
            if by_hand {
                app.set_toast_kind("success".into());
                app.set_toast_text("This is the newest version".into());
            }
        }
        Err(e) => {
            log_error(&e);
            app.set_update_status(format!("Could not reach the updates site at {when}. Check the internet, then press Check now. (What went wrong: {})", short_reason(&e)).into());
            if by_hand {
                app.set_toast_kind("danger".into());
                app.set_toast_text("Could not reach the updates site. Check the internet and try again.".into());
            }
        }
    }
}

fn time_now() -> String {
    retail_store::clock::now_string().get(11..16).unwrap_or_default().to_string()
}

/// An error with what caused it ("error sending request: … : certificate not trusted"), the
/// address left out: the cause is the part that tells a certificate from a network problem.
fn with_causes(e: &dyn std::error::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if parts.last() != Some(&text) {
            parts.push(text);
        }
        source = s.source();
    }
    let mut out = parts.join(": ");
    while let Some(a) = out.find(" for url (") {
        let Some(b) = out[a..].find(')') else { break };
        out.replace_range(a..=a + b, "");
    }
    out
}

/// The first line of what went wrong, short enough to read out or photograph.
fn short_reason(e: &str) -> String {
    let line = e.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(160).collect();
    if line.chars().count() > 160 {
        out.push('…');
    }
    out
}

fn log_error(e: &str) {
    eprintln!("update check: {e}");
}

/// Update now: owner only, never with a bill being made.
fn ask(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    if !ctx.user().is_some_and(|u| u.is_owner()) {
        return ctx.toast("Only the owner can install an update", "danger");
    }
    let bill_open = ctx.bill_state.borrow().as_ref().is_some_and(|b| !b.borrow().cart.lines.is_empty());
    if bill_open {
        return ctx.toast("A bill is being made. Finish it or hold it on New bill, then update.", "danger");
    }
    if FOUND.lock().unwrap().is_none() {
        return ctx.toast("Press Check now first", "danger");
    }
    app.set_update_confirm(true);
}

/// Downloads and checks the update in the background, then closes the app to install it.
fn start(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    app.set_update_confirm(false);
    let Some(update) = FOUND.lock().unwrap().clone() else { return };
    OWNER.with(|o| *o.borrow_mut() = ctx.user());
    app.set_update_state("downloading".into());
    app.set_update_progress("".into());
    app.set_update_hidden(false);
    CTX.with(|c| *c.borrow_mut() = Rc::downgrade(ctx));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let last = AtomicU64::new(u64::MAX);
        let got = AtomicU64::new(0);
        let w = weak.clone();
        let result = download(&update, |chunk, total| {
            let so_far = got.fetch_add(chunk as u64, Ordering::Relaxed) + chunk as u64;
            let Some(total) = total.filter(|t| *t > 0) else { return };
            let pct = so_far * 100 / total;
            if pct != last.swap(pct, Ordering::Relaxed) {
                let w = w.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.global::<App>().set_update_progress(format!("{pct}%").into());
                    }
                });
            }
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(c) = CTX.with(|c| c.borrow().upgrade()) else { return };
            downloaded(&c, update, result);
        });
    });
}

/// Back on the window's thread: a checked backup (no update goes in without one), a note in
/// the activity log for the next start, the data written into its file, then the app closes
/// the way it always does and `install_if_ready` takes over.
fn downloaded(c: &Shared, update: Update, result: Result<Vec<u8>, String>) {
    let ui = c.ui();
    let app = ui.global::<App>();
    match result {
        Ok(bytes) => {
            app.set_update_progress("Making a backup…".into());
            if !crate::admin::backup_now(c, "automatic") {
                app.set_update_state("failed".into());
                app.set_update_progress(
                    "The backup before the update could not be made, so the update was not installed. Nothing has changed. Check the backup folder on the Backup page, then press Try again.".into(),
                );
                return;
            }
            let to = update.version.trim_start_matches('v').to_string();
            let owner = OWNER.with(|o| o.borrow().clone()).or_else(|| c.user().filter(|u| u.is_owner()));
            if let Some(owner) = owner {
                let _ = c.store.borrow_mut().record_update(&owner, env!("CARGO_PKG_VERSION"), &to, update.body.as_deref().unwrap_or_default());
            }
            // Everything in the data file itself, so it is whole while the installer runs.
            let _ = c.store.borrow().checkpoint();
            *READY.lock().unwrap() = Some((update, bytes));
            let _ = slint::quit_event_loop();
        }
        Err(e) => {
            app.set_update_state("failed".into());
            app.set_update_progress(e.into());
        }
    }
}

/// After the window has closed and the data is put away: installs the downloaded update and
/// opens the new version. On Windows the updater starts the setup and ends this process; the
/// setup waits until the program file is free before replacing it (`preinstall-section` in
/// this crate's Cargo.toml), since this process can take a while to close. If the install
/// fails, the reason is left beside the shop's data (`data_dir`) for the next start to show,
/// and this version opens again.
pub fn install_if_ready(data_dir: Option<&std::path::Path>) {
    let Some((update, bytes)) = READY.lock().unwrap().take() else { return };
    let result = update.install(bytes);
    if let Err(e) = &result {
        log_error(&e.to_string());
        if let Some(d) = data_dir {
            let _ = std::fs::write(d.join(PROBLEM_FILE), format!("{e}\n"));
        }
    }
    // macOS and Linux replace the app in place; open it, new or (after a failure) as it was.
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    /// A key pair the way `cargo packager signer generate` writes them.
    fn keys() -> (String, minisign::SecretKey) {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        (STANDARD.encode(kp.pk.to_box().unwrap().to_string()), kp.sk)
    }

    /// A signature the way `cargo packager signer sign` writes it.
    fn sign(sk: &minisign::SecretKey, bytes: &[u8]) -> String {
        let sig = minisign::sign(None, sk, std::io::Cursor::new(bytes), Some("timestamp:0\tfile:test"), None).unwrap();
        STANDARD.encode(sig.to_string())
    }

    /// Serves `/latest.json` and `/setup.exe` on a local port; returns the feed address.
    fn serve(version: &str, signature: String, payload: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let target = cargo_packager_updater::target().unwrap();
        let feed = serde_json_feed(version, &target, &format!("{base}/setup.exe"), &signature);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let body: &[u8] = if line.contains("/latest.json") { feed.as_bytes() } else { &payload };
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        format!("{base}/latest.json")
    }

    fn serde_json_feed(version: &str, target: &str, url: &str, signature: &str) -> String {
        format!(
            r#"{{"version":"{version}","notes":"Faster bills","pub_date":"2026-11-23T10:00:00Z","platforms":{{"{target}":{{"url":"{url}","signature":"{signature}","format":"nsis"}}}}}}"#
        )
    }

    #[test]
    fn a_signed_update_is_found_and_downloaded() {
        let (pk, sk) = keys();
        let payload = b"new version".to_vec();
        let feed = serve("1.0.1", sign(&sk, &payload), payload.clone());
        let u = look_at(&feed, &pk, "1.0.0".parse().unwrap()).unwrap().expect("a newer version");
        assert_eq!((u.version.as_str(), u.body.as_deref()), ("1.0.1", Some("Faster bills")));
        assert_eq!(download(&u, |_, _| {}).unwrap(), payload);
        assert!(look_at(&feed, &pk, "1.0.1".parse().unwrap()).unwrap().is_none(), "already the newest");
    }

    #[test]
    fn a_changed_or_wrongly_signed_download_is_refused() {
        let (pk, sk) = keys();
        // The file was changed after it was signed.
        let feed = serve("1.0.1", sign(&sk, b"new version"), b"something else".to_vec());
        let u = look_at(&feed, &pk, "1.0.0".parse().unwrap()).unwrap().unwrap();
        assert!(download(&u, |_, _| {}).unwrap_err().contains("not signed by Local Retail"));
        // Signed, but with someone else's key.
        let (_, other) = keys();
        let feed = serve("1.0.1", sign(&other, b"new version"), b"new version".to_vec());
        let u = look_at(&feed, &pk, "1.0.0".parse().unwrap()).unwrap().unwrap();
        assert!(download(&u, |_, _| {}).unwrap_err().contains("not signed by Local Retail"));
    }

    #[test]
    fn no_feed_is_an_error_not_an_update() {
        let (pk, _) = keys();
        let e = look_at("http://127.0.0.1:9/latest.json", &pk, "1.0.0".parse().unwrap()).unwrap_err();
        // The cause is kept and the address left out, so the owner can read out what failed.
        assert!(!e.contains("127.0.0.1") && e.split(": ").count() > 1, "{e}");
        println!("reason shown: {}", short_reason(&e));
    }
}

/// Run by hand (`cargo test -p retail_app live_feed -- --ignored --nocapture`): asks the real
/// updates site, as a Windows copy of 1.0.0 would, and checks the download's signature against
/// the key built into the app.
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn live_feed_offers_a_signed_windows_update() {
        let u = look_at_for(FEED, PUBKEY, "1.0.0".parse().unwrap(), "windows-x86_64").unwrap().expect("a version newer than 1.0.0");
        println!("offered {} from {}", u.version, u.download_url);
        let bytes = download(&u, |_, _| {}).unwrap();
        println!("downloaded {} bytes, signature checked", bytes.len());
    }
}
