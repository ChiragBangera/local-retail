//! `--snapshot <page> <out.png>`: renders a screen to PNG for visual review, then quits.
//! Used during development to check layouts without a person at the screen.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;

use crate::Shared;
use crate::ctx::go;

pub fn schedule(ctx: &Shared, page: String, out: PathBuf) {
    let c = ctx.clone();
    slint::Timer::single_shot(Duration::from_millis(400), move || {
        if c.user().is_none() && page != "onboarding" && page != "signin" {
            if let Ok(owner) = c.store.borrow().owner() {
                *c.user.borrow_mut() = Some(owner);
            }
            crate::home::apply_user(&c);
        }
        // `page` may carry a setup step after a colon, e.g. `bill:demo`.
        let (name, extra) = page.split_once(':').unwrap_or((page.as_str(), ""));
        if std::env::var("LR_BIG").is_ok() {
            c.ui().global::<crate::Theme>().set_scale(1.2);
        }
        // LR_HC=1: in high contrast, as with the computer's or the owner's setting.
        if std::env::var("LR_HC").is_ok() {
            c.ui().global::<crate::Theme>().set_high_contrast(true);
        }
        // Pictures show screens settled, without fading or sliding: with the Mac's screen asleep
        // or locked no frames are drawn, so the picture would be a fade's first frame.
        // LR_MOTION=1 keeps them, for checking the movement itself.
        if std::env::var("LR_MOTION").is_err() {
            c.ui().global::<crate::Theme>().set_less_motion(true);
        }
        go(&c, name);
        crate::demo::prepare_snapshot(&c, name, extra);
        // LR_LIST=5: the list box of that slot on the product screens has its list open.
        if let Some(slot) = std::env::var("LR_LIST").ok().and_then(|s| s.parse::<i32>().ok()) {
            let c3 = c.clone();
            slint::Timer::single_shot(Duration::from_millis(300), move || c3.ui().global::<crate::Products>().set_demo_slot(slot));
        }
        // LR_CALENDAR="Bill date": that date box's calendar is open in the picture.
        if let Ok(label) = std::env::var("LR_CALENDAR") {
            let c3 = c.clone();
            slint::Timer::single_shot(Duration::from_millis(300), move || c3.ui().global::<crate::Dates>().set_demo_open(label.into()));
        }
        // LR_PICK="State where the shop is=chh": that searchable list box open, with that typed.
        if let Ok(pick) = std::env::var("LR_PICK") {
            let c3 = c.clone();
            slint::Timer::single_shot(Duration::from_millis(300), move || {
                let (label, typed) = pick.split_once('=').unwrap_or((pick.as_str(), ""));
                let ui = c3.ui();
                let p = ui.global::<crate::Pick>();
                p.set_demo_text(typed.into());
                p.set_demo_open(label.into());
            });
        }
        // LR_DO="click:400,150;type:98450;key:return;hover:60,40;wait;shot:/tmp/a.png": real clicks and keys on
        // the window, a step every 300 ms, for checking a flow without a person at the screen.
        let steps: Vec<String> = std::env::var("LR_DO").map(|d| d.split(';').map(str::to_string).collect()).unwrap_or_default();
        let after = 600 + 300 * steps.len() as u64;
        for (i, step) in steps.into_iter().enumerate() {
            let c3 = c.clone();
            slint::Timer::single_shot(Duration::from_millis(600 + 300 * i as u64), move || act(&c3, &step));
        }
        let c2 = c.clone();
        let out2 = out.clone();
        slint::Timer::single_shot(Duration::from_millis(after), move || {
            let ui = c2.ui();
            match ui.window().take_snapshot() {
                Ok(buf) => {
                    if let Err(e) = write_png(&out2, buf.width(), buf.height(), buf.as_bytes()) {
                        eprintln!("snapshot write failed: {e}");
                    } else {
                        eprintln!("snapshot saved: {}", out2.display());
                    }
                }
                Err(e) => eprintln!("snapshot failed: {e}"),
            }
            let _ = slint::quit_event_loop();
        });
    });
}

/// One LR_DO step: `click:x,y`, `type:text`, `key:return` (or `escape`, `f9`, `f8`, `down`),
/// or `shot:path`.
fn act(c: &Shared, step: &str) {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::LogicalPosition;
    let ui = c.ui();
    let w = ui.window();
    let (what, arg) = step.split_once(':').unwrap_or((step, ""));
    match what {
        "click" => {
            let (x, y) = arg.split_once(',').unwrap_or(("0", "0"));
            let position = LogicalPosition::new(x.trim().parse().unwrap_or(0.0), y.trim().parse().unwrap_or(0.0));
            w.dispatch_event(WindowEvent::PointerMoved { position });
            w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        }
        // The mouse resting at a point, without a click (tooltips show after half a second).
        "hover" => {
            let (x, y) = arg.split_once(',').unwrap_or(("0", "0"));
            let position = LogicalPosition::new(x.trim().parse().unwrap_or(0.0), y.trim().parse().unwrap_or(0.0));
            w.dispatch_event(WindowEvent::PointerMoved { position });
        }
        // A step that does nothing, to wait 300 ms.
        "wait" => {}
        "type" => {
            for ch in arg.chars() {
                let text: slint::SharedString = ch.to_string().into();
                w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                w.dispatch_event(WindowEvent::KeyReleased { text });
            }
        }
        "key" => {
            let key = match arg {
                "escape" => Key::Escape,
                "f9" => Key::F9,
                "f8" => Key::F8,
                "down" => Key::DownArrow,
                "tab" => Key::Tab,
                _ => Key::Return,
            };
            let text: slint::SharedString = key.into();
            w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            w.dispatch_event(WindowEvent::KeyReleased { text });
        }
        "shot" => {
            if let Ok(buf) = w.take_snapshot() {
                let _ = write_png(&PathBuf::from(arg), buf.width(), buf.height(), buf.as_bytes());
            }
        }
        _ => eprintln!("LR_DO: unknown step {step}"),
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// Minimal PNG writer (RGBA8, uncompressed deflate blocks). No extra dependencies.
pub fn write_png(path: &PathBuf, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity((w as usize * 4 + 1) * h as usize);
    for row in rgba.chunks(w as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        let len = c.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(c);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut f = std::fs::File::create(path)?;
    f.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])?;
    let mut chunk = |kind: &[u8; 4], data: &[u8]| -> std::io::Result<()> {
        f.write_all(&(data.len() as u32).to_be_bytes())?;
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        f.write_all(&c)?;
        f.write_all(&crc32(&c).to_be_bytes())
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr)?;
    chunk(b"IDAT", &z)?;
    chunk(b"IEND", &[])
}
