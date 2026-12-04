//! Reports → GST under the Composition Scheme (GST Composition module, G5): each quarter's
//! CMP-08 (sales on bills of supply less returns, 1%, due the 18th after), recording its
//! payment, and the yearly GSTR-4 files (quarters and purchases from registered vendors) for
//! the CA. Nothing is filed or sent anywhere.

use retail_domain::accounting::PaymentMode;
use retail_store::clock::{display_date, today};
use retail_store::gst_scheme::{CompositionQuarter, quarter_of};
use slint::ComponentHandle;
use time::Date;

use crate::{Admin, Shared, fmt, paths};

/// This quarter and the seven before it, newest first (their first days).
fn quarters() -> Vec<Date> {
    let mut out = Vec::with_capacity(8);
    let (mut from, _) = quarter_of(today());
    for _ in 0..8 {
        out.push(from);
        from = quarter_of(from.previous_day().unwrap_or(from)).0;
    }
    out
}

fn chosen(a: &Admin) -> Date {
    let q = quarters();
    q.get(a.get_cmp_quarter().max(0) as usize).copied().unwrap_or(q[0])
}

fn lines(q: &CompositionQuarter) -> Vec<String> {
    let mut v = vec![
        format!("Sales on bills of supply\t{}", q.sales.format_inr()),
        format!("Less customer returns\t{}", q.returns.format_inr()),
        format!("Turnover for CMP-08\t{}", q.turnover.format_inr()),
        format!("CGST at 0.5%\t{}", q.cgst.format_inr()),
        format!("SGST at 0.5%\t{}", q.sgst.format_inr()),
        format!("To pay\t{}", q.tax().format_inr()),
        format!("Due by\t{}", display_date(q.due)),
    ];
    if let Some((on, mode, reference)) = &q.paid {
        v.push(format!("Paid\t{} by {}{}", display_date(*on), mode, if reference.is_empty() { String::new() } else { format!(" · {reference}") }));
    }
    v
}

fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let day = chosen(&a);
    match ctx.store.borrow().composition_quarter(day) {
        Ok(q) => {
            let (labels, values): (Vec<String>, Vec<String>) = lines(&q).into_iter().map(|l| l.split_once('\t').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((l, String::new()))).unzip();
            a.set_cmp_labels(fmt::strings(labels));
            a.set_cmp_values(fmt::strings(values));
            let ended = q.to < today();
            a.set_cmp_can_pay(ended && q.paid.is_none() && q.tax().0 > 0 && ctx.is_owner());
            a.set_cmp_status(
                if q.paid.is_some() {
                    "Paid. File CMP-08 on the GST portal with these figures if not done yet.".to_string()
                } else if !ended {
                    format!("The quarter is still running; CMP-08 for it is due by {}.", display_date(q.due))
                } else if q.tax().0 == 0 {
                    "No sales under Composition in this quarter: file a nil CMP-08.".to_string()
                } else {
                    format!("File CMP-08 on the GST portal and pay {} by {}, then record it here.", q.tax().format_inr(), display_date(q.due))
                }
                .into(),
            );
        }
        Err(e) => {
            a.set_cmp_labels(fmt::strings(Vec::<String>::new()));
            a.set_cmp_values(fmt::strings(Vec::<String>::new()));
            a.set_cmp_status(format!("Could not read this quarter's bills: {e}").into());
            a.set_cmp_can_pay(false);
        }
    }
}

/// Opens the Composition tax window on the quarter just ended (the one to file).
pub fn open(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_cmp_quarters(fmt::strings(quarters().into_iter().map(|d| {
        let (from, to) = quarter_of(d);
        let m = |x: Date| x.month().to_string()[..3].to_string();
        format!("{}–{} {}", m(from), m(to), to.year())
    })));
    a.set_cmp_quarter(1);
    a.set_cmp_ref("".into());
    refresh(ctx);
    a.set_cmp_open(true);
}

fn pay(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let mode = if a.get_cmp_mode() == 1 { PaymentMode::Bank } else { PaymentMode::Cash };
    let owner = ctx.actor();
    let r = ctx.store.borrow_mut().pay_composition_tax(&owner, chosen(&a), mode, today(), &a.get_cmp_ref());
    match r {
        Ok(q) => {
            refresh(ctx);
            ctx.toast(format!("CMP-08 for {} recorded: {} paid, booked as the shop's expense.", q.label(), q.tax().format_inr()), "success");
        }
        Err(e) => ctx.toast(e.to_string(), "danger"),
    }
}

/// The financial year (April to March) the chosen quarter is in.
fn year_of(day: Date) -> (Date, Date) {
    let y = if (day.month() as u8) >= 4 { day.year() } else { day.year() - 1 };
    let from = Date::from_calendar_date(y, time::Month::April, 1).unwrap_or(day);
    let to = Date::from_calendar_date(y + 1, time::Month::March, 31).unwrap_or(day);
    (from, to)
}

fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// Saves the year's GSTR-4 files: each quarter's turnover and tax, and the purchases from
/// registered vendors, in "Local Retail Reports/GSTR-4 2026-27".
fn save_gstr4(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let (from, to) = year_of(chosen(&a));
    let label = format!("{}-{}", from.year(), (to.year() % 100));
    let store = ctx.store.borrow();
    let mut q_csv = String::from("Quarter,From,To,Sales,Returns,Turnover,CGST,SGST,Tax,Paid on,Reference\n");
    let mut d = from;
    while d <= to {
        let Ok(q) = store.composition_quarter(d) else { break };
        let (on, reference) = q.paid.as_ref().map(|(on, _, r)| (display_date(*on), r.clone())).unwrap_or_default();
        q_csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{}\n",
            csv(&q.label()),
            q.from,
            q.to,
            q.sales.to_plain(),
            q.returns.to_plain(),
            q.turnover.to_plain(),
            q.cgst.to_plain(),
            q.sgst.to_plain(),
            q.tax().to_plain(),
            on,
            csv(&reference)
        ));
        d = q.to.next_day().unwrap_or(to);
        if q.to >= to {
            break;
        }
    }
    let mut p_csv = String::from("Vendor,GSTIN,Bill number,Bill date,Value before GST,CGST,SGST,IGST,Bill total\n");
    for i in store.inward_supplies(from, to).unwrap_or_default() {
        p_csv.push_str(&format!("{},{},{},{},{},{},{},{},{}\n", csv(&i.vendor), i.gstin, csv(&i.bill_no), i.bill_date, i.value.to_plain(), i.cgst.to_plain(), i.sgst.to_plain(), i.igst.to_plain(), i.total.to_plain()));
    }
    drop(store);
    let dir = crate::gst_files::reports_dir().join(format!("GSTR-4 {label}"));
    let r = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join(format!("GSTR-4 {label} quarters.csv")), q_csv))
        .and_then(|_| std::fs::write(dir.join(format!("GSTR-4 {label} purchases from registered vendors.csv")), p_csv));
    match r {
        Ok(()) => {
            let _ = paths::open_external(&dir.display().to_string());
            ctx.toast(format!("Saved the GSTR-4 files for {label} in {}.", dir.display()), "success");
        }
        Err(e) => ctx.toast(format!("Could not save the GSTR-4 files: {e}"), "danger"),
    }
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let c = ctx.clone();
    a.on_cmp_changed(move || refresh(&c));
    let c = ctx.clone();
    a.on_cmp_pay(move || pay(&c));
    let c = ctx.clone();
    a.on_cmp_gstr4(move || save_gstr4(&c));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_quarters_newest_first() {
        let q = quarters();
        assert_eq!(q.len(), 8);
        assert_eq!(q[0], quarter_of(today()).0);
        for w in q.windows(2) {
            assert_eq!(quarter_of(w[0].previous_day().unwrap()).0, w[1]);
        }
        assert_eq!(year_of(time::macros::date!(2027 - 02 - 10)).0, time::macros::date!(2026 - 04 - 01));
    }
}
