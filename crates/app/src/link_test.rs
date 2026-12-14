//! The phone link test window (`local-retail --link-test`; L1 in the phone research, PRD §24
//! Phase 5). It shows the invitation as a QR code, lists what the phone's messages did, and
//! asks the phone a made-up question so the owner's answer can be timed. The link runs on its
//! own thread and reports back through Slint's event loop, so the window never waits for the
//! network. It reads no shop data and changes nothing.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use retail_link::{Event, Net, Shop};
use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};

use crate::{LinkLine, LinkTest, LinkTestWindow};

/// The question the test asks, as the phone shows it; it approves nothing.
const QUESTION: (&str, &str) = ("₹100 off", "Bill 1001 · link test");

/// `snapshot`: a picture of the window once the invitation is ready (or after 15 seconds),
/// then the window closes (`--link-test --snapshot link <file.png>`).
pub fn run(snapshot: Option<std::path::PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let ui = LinkTestWindow::new()?;
    ui.global::<LinkTest>().set_lines(ModelRc::new(VecModel::<LinkLine>::default()));
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let shop: Arc<Mutex<Option<Arc<Shop>>>> = Arc::default();

    let (weak, slot) = (ui.as_weak(), shop.clone());
    runtime.spawn(async move {
        match Shop::start(&computer_name(), Net::Internet, true).await {
            Err(e) => show(&weak, move |lt| {
                lt.set_status("The link did not start".into());
                lt.set_status_kind("danger".into());
                lt.set_route(e.to_string().into());
            }),
            Ok((s, mut events)) => {
                *slot.lock().unwrap() = Some(s.clone());
                let invite = s.invite().await;
                let text = invite.to_text();
                // Also on the terminal, to type into an Android emulator (`adb shell input text`).
                eprintln!("Phone link code: {text}");
                let relay = invite.addr.relay_urls().next().and_then(|u| u.host_str().map(|h| h.trim_end_matches('.').to_string()));
                let direct = invite.addr.ip_addrs().count();
                show(&weak, move |lt| {
                    lt.set_qr(crate::cloud::qr_image(&text));
                    lt.set_invite(text.into());
                    lt.set_status("Waiting for the phone".into());
                    match relay {
                        Some(r) => lt.set_route(format!("This PC can be reached through the relay {r} and at {} on its own network.", crate::fmt::plural(direct as i64, "address", "addresses")).into()),
                        None => {
                            lt.set_status_kind("warning".into());
                            lt.set_route("No relay answered (no internet, or something on this PC blocks it): only a phone on the same Wi-Fi can connect.".into());
                        }
                    }
                });
                while let Some(e) = events.recv().await {
                    show(&weak, move |lt| on_event(lt, e));
                }
            }
        }
    });

    let (weak, slot, handle) = (ui.as_weak(), shop.clone(), runtime.handle().clone());
    ui.global::<LinkTest>().on_ask(move || {
        let Some(s) = slot.lock().unwrap().clone() else { return };
        if let Some(ui) = weak.upgrade() {
            let lt = ui.global::<LinkTest>();
            lt.set_asking(true);
            line(&lt, format!("Asked the phone: {}, {}", QUESTION.0, QUESTION.1), "info");
        }
        let weak = weak.clone();
        handle.spawn(async move {
            let answer = s.ask(QUESTION.0, QUESTION.1).await;
            show(&weak, move |lt| {
                lt.set_asking(false);
                match answer {
                    Ok(a) => line(lt, format!("{} on {} {} after asking ({})", if a.approved { "Approved" } else { "Refused" }, a.phone, secs(a.took), a.route.words()), if a.approved { "success" } else { "warning" }),
                    Err(e) => line(lt, e.to_string(), "danger"),
                }
            });
        });
    });

    let snapshot_timer = slint::Timer::default();
    if let Some(out) = snapshot {
        let weak = ui.as_weak();
        let waited = std::rc::Rc::new(std::cell::Cell::new(0));
        snapshot_timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
            let Some(ui) = weak.upgrade() else { return };
            waited.set(waited.get() + 1);
            if ui.global::<LinkTest>().get_invite().is_empty() && waited.get() < 30 {
                return;
            }
            if let Ok(buf) = ui.window().take_snapshot() {
                let _ = crate::snapshot::write_png(&out, buf.width(), buf.height(), buf.as_bytes());
            }
            let _ = slint::quit_event_loop();
        });
    }
    ui.run()?;
    // Close the link before the runtime goes, so the phone hears that it closed.
    if let Some(s) = shop.lock().unwrap().clone() {
        runtime.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), s.close()).await;
        });
    }
    Ok(())
}

fn on_event(lt: &LinkTest<'_>, e: Event) {
    match e {
        Event::Check { .. } => return,
        Event::Connected { phone, route } => {
            lt.set_connected(true);
            lt.set_status(format!("{phone} is connected").into());
            lt.set_status_kind("success".into());
            lt.set_route(route.words().into());
            line(lt, format!("{phone} connected ({})", route.words()), "success");
        }
        Event::Refused { why } => line(lt, format!("A phone was not let in: {why}"), "warning"),
        Event::Pinged { phone, n, route, rtt } => {
            let net = rtt.map(|d| format!("the network takes {} there and back", ms(d))).unwrap_or_else(|| "timing not known yet".into());
            lt.set_route(format!("Message {n} from {phone}: {net} · {}", route.words()).into());
            // Every message updates the line under the status; the list keeps the first and
            // every tenth, so it stays readable.
            if n == 1 || n % 10 == 0 {
                line(lt, format!("Message {n} from {phone}: {net} ({})", route.words()), "info");
            }
        }
        Event::Gone { phone } => {
            lt.set_connected(false);
            lt.set_status("Waiting for the phone".into());
            lt.set_status_kind("info".into());
            lt.set_route(format!("{phone} left. Scan the code again to connect.").into());
            line(lt, format!("{phone} left"), "warning");
        }
    }
}

fn show(weak: &Weak<LinkTestWindow>, f: impl FnOnce(&LinkTest<'_>) + Send + 'static) {
    let _ = weak.upgrade_in_event_loop(move |ui| f(&ui.global::<LinkTest>()));
}

/// Adds a line at the top of What happened, with the time.
fn line(lt: &LinkTest<'_>, text: String, kind: &str) {
    let lines = lt.get_lines();
    if let Some(v) = lines.as_any().downcast_ref::<VecModel<LinkLine>>() {
        let now = retail_store::clock::now_string();
        v.insert(0, LinkLine { time: now.get(11..19).unwrap_or("").into(), text: text.into(), kind: kind.into() });
    }
}

/// The name the phone shows for this PC: the computer's own name.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().filter(|n| !n.trim().is_empty()).map(|n| format!("Shop PC ({})", n.trim())).unwrap_or_else(|| "Shop PC".into())
}

fn ms(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}

fn secs(d: Duration) -> String {
    if d < Duration::from_secs(1) { ms(d) } else { format!("{:.1} seconds", d.as_secs_f64()) }
}
