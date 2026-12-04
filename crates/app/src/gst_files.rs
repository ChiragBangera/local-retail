//! Reports → GST → "GST return files" (PRD §19.2): saves one month's GSTR-1 sections and
//! the vendor bills with input GST as CSV files in a folder named for the month, for the
//! accountant. Nothing is filed or sent anywhere.

use std::path::{Path, PathBuf};

use retail_store::clock::today;
use retail_store::gst_export::{GstReturn, folder_name, month_range};
use slint::ComponentHandle;
use time::Month;

use crate::{Admin, Shared, fmt, paths};

/// This month and the eleven before it, newest first.
fn months() -> Vec<(i32, Month)> {
    let t = today();
    let (mut y, mut m) = (t.year(), t.month());
    let mut out = Vec::with_capacity(12);
    for _ in 0..12 {
        out.push((y, m));
        m = m.previous();
        if m == Month::December {
            y -= 1;
        }
    }
    out
}

fn chosen(a: &Admin) -> (i32, Month) {
    let list = months();
    list.get(a.get_gx_month().max(0) as usize).copied().unwrap_or(list[0])
}

/// Where reports are saved: next to the bills folder, in "Local Retail Reports".
pub fn reports_dir() -> PathBuf {
    crate::print::documents_dir().parent().map(|p| p.join("Local Retail Reports")).unwrap_or_else(|| PathBuf::from("Local Retail Reports"))
}

/// Builds the files for the month chosen in the dialog.
fn build(ctx: &Shared, a: &Admin) -> Result<GstReturn, String> {
    let (y, m) = chosen(a);
    let (from, to) = month_range(y, m);
    ctx.store.borrow().gst_return(from, to).map_err(|e| e.to_string())
}

/// Writes every file into `<base>/GST 2026-10 October/`, replacing an earlier copy of the
/// same month. Returns the folder.
pub fn write(base: &Path, g: &GstReturn) -> std::io::Result<PathBuf> {
    let dir = base.join(folder_name(g.from));
    std::fs::create_dir_all(&dir)?;
    for (name, text) in g.files(today()) {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(dir)
}

fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    match build(ctx, &a) {
        Ok(g) => {
            a.set_gx_registered(g.gst_registered);
            a.set_gx_lines(fmt::strings(g.summary_lines()));
            a.set_gx_warnings(g.warnings.join("\n").into());
            a.set_gx_folder(format!("Files go in {}", reports_dir().join(folder_name(g.from)).display()).into());
        }
        Err(e) => {
            a.set_gx_registered(false);
            a.set_gx_lines(fmt::strings(Vec::new()));
            a.set_gx_warnings(format!("Could not read this month's bills: {e}").into());
            a.set_gx_folder("".into());
        }
    }
}

fn save(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let g = match build(ctx, &a) {
        Ok(g) => g,
        Err(e) => return ctx.toast(format!("Could not read this month's bills: {e}"), "danger"),
    };
    match write(&reports_dir(), &g) {
        Ok(dir) => {
            a.set_gx_open(false);
            let _ = paths::open_external(&dir.display().to_string());
            let kind = if g.warnings.is_empty() { "success" } else { "warning" };
            let check = if g.warnings.is_empty() { "" } else { " Read the notes in \"Read me\" before sending." };
            ctx.toast(format!("Saved the GST files for {} in {}.{check}", g.month_label(), dir.display()), kind);
        }
        Err(e) => ctx.toast(format!("Could not save the GST files: {e}. Check that the Documents folder can be written to."), "danger"),
    }
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let c = ctx.clone();
    a.on_gx_show(move || {
        // A composition shop files CMP-08 each quarter and GSTR-4 yearly, not monthly returns.
        if c.store.borrow().company().map(|x| x.scheme == retail_domain::gst::GstScheme::Composition).unwrap_or(false) {
            return crate::composition::open(&c);
        }
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_gx_months(fmt::strings(months().into_iter().map(|(y, m)| format!("{m} {y}"))));
        // Returns are filed for the month just ended, so that is the usual choice.
        a.set_gx_month(1);
        refresh(&c);
        a.set_gx_open(true);
    });
    let c = ctx.clone();
    a.on_gx_month_changed(move || refresh(&c));
    let c = ctx.clone();
    a.on_gx_save(move || save(&c));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twelve_months_newest_first() {
        let list = months();
        assert_eq!(list.len(), 12);
        assert_eq!(list[0], (today().year(), today().month()));
        for w in list.windows(2) {
            assert_eq!(w[1].1, w[0].1.previous());
            assert_eq!(w[1].0, if w[0].1 == Month::January { w[0].0 - 1 } else { w[0].0 });
        }
    }
}
