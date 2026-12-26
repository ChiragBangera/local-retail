//! Customers and reminders (Customers PRD): the customer page's details, what they buy, and
//! history; editing details and offers consent; merging and removing; and the Reminders
//! worklist with WhatsApp click-to-chat, Sent, Called, and Skip.

use std::cell::RefCell;

use retail_domain::Paise;
use retail_store::StoreError;
use retail_store::clock::{display_date, parse_date, today};
use retail_store::customers::{CustomerDetails, LANGUAGES, day_month_text};
use retail_store::parties::CustomerInput;
use retail_store::reminders::{KINDS, Reminder, ReminderDays, default_message, kind_title};
use slint::{ComponentHandle, SharedString};

use crate::{Crm, ListRow, People, Shared, fmt, paths};

/// The six kinds whose messages the owner edits, in the dialog's order.
const MESSAGE_KINDS: [&str; 6] = ["dues", "ready", "uncollected", "tomorrow", "birthday", "anniversary"];

/// Bought from: the details in the switch's order.
/// Customers who bought an item or a brand (section and category were dropped on 2026-11-21).
const LIST_DETAILS: [retail_store::details::Detail; 2] = [retail_store::details::Detail::Item, retail_store::details::Detail::Brand];
const LIST_MONTHS: [i64; 3] = [3, 6, 12];

#[derive(Default)]
struct CrmState {
    /// The list on the Lists tab, as shown.
    list: Vec<retail_store::customers::ListedCustomer>,
    list_values: Vec<String>,
    /// The customer on the customer page.
    customer: i64,
    /// The record picked to merge into it.
    merge_other: i64,
    reminders: Vec<Reminder>,
    /// WhatsApp was opened for this reminder (by customer).
    opened: Option<i64>,
}

thread_local! {
    static STATE: RefCell<CrmState> = RefCell::new(CrmState::default());
}

fn row(id: i64, title: impl Into<String>, sub: impl Into<String>, a: impl Into<String>, c: impl Into<String>, tag: &str, kind: &str) -> ListRow {
    ListRow {
        id: id as i32,
        title: title.into().into(),
        sub: sub.into().into(),
        a: a.into().into(),
        c: c.into().into(),
        tag: tag.into(),
        kind: kind.into(),
        ..Default::default()
    }
}

fn date_words(iso: &Option<String>) -> String {
    iso.as_deref().and_then(|d| parse_date(d).ok()).map(display_date).unwrap_or_default()
}

/// Fills the parts of the customer page this module adds.
/// The limit under Owes on the customer page: said when it is the customer's own, or when
/// they owe more than the shop's usual one.
fn limit_words(limit: &retail_store::credit::CreditLimit, dues: Paise) -> String {
    match limit.applies() {
        Some(l) if l.is_zero() && (dues.0 > 0 || limit.own.is_some()) => "none allowed without the owner".into(),
        Some(l) if dues > l => format!("over the {} allowed", fmt::money_short(l)),
        Some(l) if limit.own.is_some() => format!("up to {} allowed", fmt::money_short(l)),
        _ => String::new(),
    }
}

pub fn fill_customer(ctx: &Shared, id: i64) {
    STATE.with(|s| s.borrow_mut().customer = id);
    let Ok(p) = ctx.store.borrow().customer_profile(id) else { return };
    let history = ctx.store.borrow().customer_history(id).unwrap_or_default();
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let c = &p.customer;
    let since = date_words(&p.oldest_due);
    let limit = ctx.store.borrow().customer_credit_limit(id).unwrap_or_default();
    crm.set_cd_facts(fmt::model(vec![
        ListRow {
            title: "Owes".into(),
            a: if c.dues.0 > 0 { c.dues.format_inr().into() } else { "Nothing".into() },
            sub: [if c.dues.0 > 0 && !since.is_empty() { format!("since {since}") } else { String::new() }, limit_words(&limit, c.dues)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into(),
            kind: if c.dues.0 > 0 { "warning".into() } else { "".into() },
            ..Default::default()
        },
        ListRow { title: "Stitching advance held".into(), a: if c.advance.0 > 0 { c.advance.format_inr().into() } else { "None".into() }, ..Default::default() },
        ListRow { title: "Spent this year".into(), a: fmt::money_short(p.spent_year), sub: format!("{} in all", p.spent_all.format_inr()).into(), ..Default::default() },
        ListRow {
            title: "Bills".into(),
            a: p.bills.to_string().into(),
            sub: if p.bills > 0 { format!("about {} each", fmt::money_short(p.average_bill)).into() } else { "".into() },
            ..Default::default()
        },
        ListRow { title: "Visits".into(), a: p.visits.to_string().into(), sub: if p.visits > 0 { format!("last on {}", date_words(&p.last_visit)).into() } else { "".into() }, ..Default::default() },
    ]));
    let language = LANGUAGES.iter().find(|(c, _)| *c == p.language).map(|(_, n)| *n).unwrap_or("English");
    let mut details = vec![row(0, "Mobile", "", if c.phone.is_empty() { "None".to_string() } else { c.phone.clone() }, "", "", "")];
    for (label, value) in [
        ("Second mobile", p.phone2.clone()),
        ("Area", p.area.clone()),
        ("Address", c.address.clone()),
        ("Birthday", day_month_text(&p.birthday)),
        ("Anniversary", day_month_text(&p.anniversary)),
        ("Email", p.email.clone()),
        ("GSTIN", c.gstin.clone()),
    ] {
        if !value.is_empty() {
            details.push(row(0, label, "", value, "", "", ""));
        }
    }
    details.push(row(0, "Messages in", "", language, "", "", ""));
    if let Some(first) = &p.first_visit {
        details.push(row(0, "First visit", "", date_words(&Some(first.clone())), "", "", ""));
    }
    ui.global::<People>().set_cd_details(fmt::model(details));
    let list = |v: &[(String, Paise)]| v.iter().map(|(n, a)| format!("{n} {}", fmt::money_short(*a))).collect::<Vec<_>>().join(" · ");
    let mut buys = Vec::new();
    for (label, v) in [("Items", &p.items), ("Brands", &p.brands)] {
        if !v.is_empty() {
            buys.push(row(0, label, "", list(v), "", "", ""));
        }
    }
    if !p.usual_sizes.is_empty() {
        buys.push(row(0, "Usual sizes", "", p.usual_sizes.iter().map(|(g, s)| format!("{g} {s}")).collect::<Vec<_>>().join(" · "), "", "", ""));
    }
    if p.stitching_orders > 0 {
        buys.push(row(0, "Stitching", "", fmt::plural(p.stitching_orders, "order", "orders"), "", "", ""));
    }
    crm.set_cd_buys(fmt::model(buys));
    let when = date_words(&p.offers_on);
    let by = if p.offers_by.is_empty() { String::new() } else { format!(", asked by {}", p.offers_by) };
    crm.set_cd_offers(
        match p.offers.as_str() {
            "yes" => format!("Agreed on {when}{by}. Birthday wishes and offers may be sent."),
            "no" => format!("Said no on {when}{by}. Only dues and stitching reminders."),
            _ => "Not asked yet. Only dues and stitching reminders until they agree.".to_string(),
        }
        .into(),
    );
    crm.set_cd_offers_state(p.offers.clone().into());
    crm.set_cd_no_messages(p.no_messages && !p.removed);
    crm.set_cd_removed(p.removed);
    crm.set_cd_history(fmt::model(history.into_iter().map(|h| row(0, h.what, h.detail, fmt::date_text(&h.date), if h.amount.is_zero() { String::new() } else { h.amount.format_inr() }, "", "")).collect()));
}

fn list_query(ctx: &Shared) -> retail_store::customers::ListQuery {
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let value = STATE.with(|s| s.borrow().list_values.get(crm.get_ls_value().max(0) as usize).cloned()).unwrap_or_default();
    retail_store::customers::ListQuery {
        kind: retail_store::customers::ListKind::from_index(crm.get_ls_kind()),
        detail: LIST_DETAILS[crm.get_ls_detail().clamp(0, 1) as usize].clone(),
        value,
        months: LIST_MONTHS[crm.get_ls_months().clamp(0, 2) as usize],
    }
}

/// The values offered under Bought from: the shop's list of sections, categories, or brands.
fn refresh_list_values(ctx: &Shared) {
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let detail = LIST_DETAILS[crm.get_ls_detail().clamp(0, 1) as usize].clone();
    let values: Vec<String> = ctx.store.borrow().detail_values(detail).unwrap_or_default().into_iter().map(|v| v.name).collect();
    crm.set_ls_values(fmt::strings(values.clone()));
    crm.set_ls_value(0);
    STATE.with(|s| s.borrow_mut().list_values = values);
}

fn list_title(ctx: &Shared) -> String {
    let q = list_query(ctx);
    match q.kind {
        retail_store::customers::ListKind::BoughtFrom => format!("Bought from {} in the last {} months", q.value, q.months),
        k => k.title().to_string(),
    }
}

/// Fills the Lists tab for the list chosen.
pub fn refresh_list(ctx: &Shared) {
    if !ctx.is_owner() {
        return;
    }
    let q = list_query(ctx);
    let user = ctx.actor();
    let result = if q.kind == retail_store::customers::ListKind::BoughtFrom && q.value.is_empty() { Ok(vec![]) } else { ctx.store.borrow().customer_list(&user, &q) };
    let list = result.unwrap_or_default();
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let agreed = list.iter().filter(|c| c.offer_ok()).count();
    crm.set_ls_summary(
        format!("{}: {}, {} of them agreed to offers on WhatsApp. Click a customer to open them.", list_title(ctx), fmt::plural(list.len() as i64, "customer", "customers"), agreed).into(),
    );
    crm.set_ls_rows(fmt::model(
        list.iter()
            .map(|c| {
                let (tag, kind) = match (c.no_messages, c.offers.as_str()) {
                    (true, _) => ("Do not message", "warning"),
                    (_, "yes") => ("Agreed", "success"),
                    (_, "no") => ("Said no", "neutral"),
                    _ => ("Not asked", "neutral"),
                };
                row(c.id, c.name.clone(), c.detail.clone(), c.phone.clone(), if c.amount.is_zero() { String::new() } else { c.amount.format_inr() }, tag, kind)
            })
            .collect(),
    ));
    STATE.with(|s| s.borrow_mut().list = list);
}

/// How many reminders are due today, for the tab and Home.
pub fn reminder_count(ctx: &Shared) -> usize {
    let user = ctx.actor();
    ctx.store.borrow().reminders_today(&user).map(|r| r.len()).unwrap_or(0)
}

/// Fills the Reminders worklist, grouped by kind, keeping the place in it.
pub fn refresh_reminders(ctx: &Shared) {
    if ctx.user().is_none() {
        return;
    }
    let user = ctx.actor();
    let list = ctx.store.borrow().reminders_today(&user).unwrap_or_default();
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    crm.set_reminder_count(list.len() as i32);
    let mut rows = Vec::new();
    let mut counts = Vec::new();
    for kind in KINDS {
        let of: Vec<(usize, &Reminder)> = list.iter().enumerate().filter(|(_, r)| r.kind == kind).collect();
        if of.is_empty() {
            continue;
        }
        counts.push(format!("{} {}", kind_title(kind), of.len()));
        rows.push(ListRow { id: -1, title: format!("{} ({})", kind_title(kind), of.len()).into(), kind: "group".into(), ..Default::default() });
        for (i, r) in of {
            let mut sub = r.reason.clone();
            if !r.also.is_empty() {
                sub.push_str(&format!(" · also {}", r.also.len()));
            }
            rows.push(ListRow {
                id: i as i32,
                title: r.name.clone().into(),
                sub: sub.into(),
                tag: if r.can_message { "".into() } else { "Call only".into() },
                ..Default::default()
            });
        }
    }
    crm.set_reminders(fmt::model(rows));
    crm.set_rm_summary(
        if list.is_empty() {
            "Nothing to remind today.".to_string()
        } else {
            format!("{} today: {}. Each customer gets at most one a day.", fmt::plural(list.len() as i64, "reminder", "reminders"), counts.join(" · "))
        }
        .into(),
    );
    let sel = crm.get_rm_selected();
    STATE.with(|s| s.borrow_mut().reminders = list);
    let len = STATE.with(|s| s.borrow().reminders.len()) as i32;
    select(ctx, if len == 0 { -1 } else { sel.clamp(0, len - 1) });
}

fn select(ctx: &Shared, i: i32) {
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    crm.set_rm_selected(i);
    let r = STATE.with(|s| s.borrow().reminders.get(i.max(0) as usize).cloned());
    let Some(r) = r.filter(|_| i >= 0) else { return };
    crm.set_rm_title(kind_title(&r.kind).to_uppercase().into());
    crm.set_rm_name(r.name.clone().into());
    crm.set_rm_phone(r.phone.clone().into());
    crm.set_rm_reason(r.reason.clone().into());
    crm.set_rm_also(if r.also.is_empty() { "".into() } else { format!("Waits for another day: {}", r.also.join("; ")).into() });
    crm.set_rm_message(r.message.clone().into());
    crm.set_rm_can_message(r.can_message);
    crm.set_rm_opened(STATE.with(|s| s.borrow().opened == Some(r.customer_id)));
    crm.set_rm_note("".into());
}

fn current(ctx: &Shared) -> Option<Reminder> {
    let i = ctx.ui().global::<Crm>().get_rm_selected();
    if i < 0 {
        return None;
    }
    STATE.with(|s| s.borrow().reminders.get(i as usize).cloned())
}

/// Percent-encodes text for a WhatsApp link.
pub fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The WhatsApp click-to-chat link for an Indian mobile number and a message.
pub fn whatsapp_link(phone: &str, text: &str) -> String {
    format!("https://wa.me/91{}?text={}", retail_store::parties::normalize_phone(phone), url_encode(text))
}

/// Sent or Called on the Reminders tab.
fn record(ctx: &Shared, action: &str) {
    let Some(r) = current(ctx) else { return };
    let note = ctx.ui().global::<Crm>().get_rm_note().to_string();
    let user = ctx.actor();
    let result = ctx.store.borrow_mut().record_reminder(&user, r.customer_id, &r.kind, r.ref_id, action, &note, r.amount);
    match result {
        Ok(()) => {
            ctx.toast(if action == "sent" { format!("Recorded: sent to {}", r.name) } else { format!("Recorded: called {}", r.name) }, "success");
            STATE.with(|s| s.borrow_mut().opened = None);
            refresh_reminders(ctx);
            crate::home::refresh_badges(ctx);
        }
        Err(e) => ctx.error(&e),
    }
}

fn open_messages(ctx: &Shared) {
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let d = ctx.store.borrow().reminder_days();
    crm.set_d_after(d.dues_after.to_string().into());
    crm.set_d_every(d.dues_every.to_string().into());
    crm.set_d_max(d.dues_max.to_string().into());
    crm.set_d_uncollected(d.uncollected_after.to_string().into());
    crm.set_msg_error("".into());
    pick_message(ctx);
    crm.set_msg_open(true);
}

fn pick_message(ctx: &Shared) {
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();
    let kind = MESSAGE_KINDS[crm.get_msg_kind().clamp(0, 5) as usize];
    let (lang, lang_name) = LANGUAGES[crm.get_msg_lang().clamp(0, 2) as usize];
    let store = ctx.store.borrow();
    crm.set_msg_text(store.reminder_message(kind, lang).into());
    let fields = match kind {
        "dues" => "{name} {shop} {amount} {bill} {upi_id}",
        "ready" => "{name} {shop} {order} {amount}",
        "uncollected" => "{name} {shop} {order} {date} {amount}",
        "tomorrow" => "{name} {shop} {order} {what} {date}",
        _ => "{name} {shop}",
    };
    let mut note = format!("The app fills in {fields}. A sentence whose fill-in is empty is left out, so a dues message has no UPI sentence when the shop has no UPI ID.");
    if kind == "dues" {
        note.push_str(" {bill} is filled in only when all the money is on one bill.");
    }
    if lang != "en" && !store.reminder_message_written(kind, lang) {
        note.push_str(&format!(" {lang_name} starts from the English message until you write it here; have a native speaker check it."));
    }
    crm.set_msg_note(note.into());
}

/// Builds the "everything held about this customer" PDF (Customers PRD §9).
fn customer_data_doc(ctx: &Shared, id: i64) -> Option<retail_docs::ReportDoc> {
    use retail_docs::{ReportColumn, ReportDoc, ReportRow};
    let store = ctx.store.borrow();
    let p = store.customer_profile(id).ok()?;
    let history = store.customer_history(id).unwrap_or_default();
    let measures = store.customer_measurements(id).unwrap_or_default();
    let company = store.company().ok();
    let line = |a: &str, b: String| ReportRow { cells: vec![a.to_string(), b, String::new()], style: String::new(), sub: String::new() };
    let head = |a: &str| ReportRow { cells: vec![a.to_string(), String::new(), String::new()], style: "group".into(), sub: String::new() };
    let c = &p.customer;
    let mut rows = vec![head("Details")];
    for (a, b) in [
        ("Name", c.name.clone()),
        ("Mobile", c.phone.clone()),
        ("Second mobile", p.phone2.clone()),
        ("Email", p.email.clone()),
        ("Area", p.area.clone()),
        ("Address", c.address.clone()),
        ("Birthday", day_month_text(&p.birthday)),
        ("Anniversary", day_month_text(&p.anniversary)),
        ("GSTIN", c.gstin.clone()),
        ("Notes", c.notes.clone()),
        ("Messages in", LANGUAGES.iter().find(|(x, _)| *x == p.language).map(|(_, n)| n.to_string()).unwrap_or_default()),
        ("Offers on WhatsApp", match p.offers.as_str() { "yes" => format!("Agreed on {}", date_words(&p.offers_on)), "no" => format!("Said no on {}", date_words(&p.offers_on)), _ => "Not asked".into() }),
        ("Do not message", if p.no_messages { "Yes".into() } else { "No".into() }),
        ("Owes", c.dues.format_inr()),
    ] {
        if !b.is_empty() {
            rows.push(line(a, b));
        }
    }
    if !measures.is_empty() {
        rows.push(head("Measurements"));
        for (job, taken, fields) in measures {
            rows.push(line(&job, format!("{} (taken {})", fields.iter().map(|(n, v)| format!("{n} {v}")).collect::<Vec<_>>().join(", "), fmt::date_text(&taken))));
        }
    }
    rows.push(head("Bills, payments, stitching, and reminders"));
    for h in history {
        rows.push(ReportRow { cells: vec![h.what, fmt::date_text(&h.date), if h.amount.is_zero() { String::new() } else { h.amount.format_inr() }], style: String::new(), sub: h.detail });
    }
    Some(ReportDoc {
        shop_name: company.as_ref().map(|x| x.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|x| x.gstin.clone()).unwrap_or_default(),
        title: format!("Everything held about {}", c.name),
        period: format!("As of {}", display_date(today())),
        generated: format!("Made by Local Retail on {} at {}", display_date(today()), retail_store::clock::now_string().get(11..16).unwrap_or("")),
        summary: "Printed at the customer's request. Bills stay in the records for GST and accounts.".into(),
        figures: vec![],
        columns: vec![
            ReportColumn { label: "What".into(), right: false, wide: true },
            ReportColumn { label: "".into(), right: false, wide: false },
            ReportColumn { label: "Amount".into(), right: true, wide: false },
        ],
        rows,
        note: String::new(),
    })
}

/// One customer on a printed list.
pub struct ListLine {
    pub name: String,
    pub phone: String,
    pub detail: String,
    pub amount: Paise,
}

/// `customers-<title>-<today>.<ending>`, for a list saved as a file.
fn list_file(title: &str, ending: &str) -> String {
    let slug = title.split(|ch: char| !ch.is_alphanumeric()).filter(|x| !x.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-");
    format!("customers-{slug}-{}.{ending}", retail_store::clock::fmt_date(today()))
}

/// A list of customers on paper or as a PDF, noted in the activity log.
pub fn print_list(ctx: &Shared, title: &str, summary: &str, amount: &str, lines: Vec<ListLine>) {
    use retail_docs::{ReportColumn, ReportDoc, ReportRow};
    let user = ctx.actor();
    let noted = ctx.store.borrow_mut().record_list_export(&user, title, lines.len(), "PDF");
    if let Err(e) = noted {
        return ctx.error(&e);
    }
    let company = ctx.store.borrow().company().ok();
    let doc = ReportDoc {
        shop_name: company.as_ref().map(|x| x.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|x| x.gstin.clone()).unwrap_or_default(),
        title: format!("Customers: {title}"),
        period: format!("As of {}", display_date(today())),
        generated: format!("Made by Local Retail on {} at {}", display_date(today()), retail_store::clock::now_string().get(11..16).unwrap_or("")),
        summary: format!("{summary}. Customer details: keep this page safe."),
        figures: vec![],
        columns: vec![
            ReportColumn { label: "Customer".into(), right: false, wide: true },
            ReportColumn { label: "Mobile".into(), right: false, wide: false },
            ReportColumn { label: amount.into(), right: true, wide: false },
        ],
        rows: lines.into_iter().map(|x| ReportRow { cells: vec![x.name, x.phone, if x.amount.is_zero() { String::new() } else { x.amount.format_inr() }], style: String::new(), sub: x.detail }).collect(),
        note: String::new(),
    };
    crate::print::save_report_pdf(ctx, &doc, &list_file(title, "pdf"));
}

/// A list of customers as a spreadsheet in the reports folder, noted in the activity log.
pub fn save_list(ctx: &Shared, title: &str, count: usize, csv: String) {
    let user = ctx.actor();
    let noted = ctx.store.borrow_mut().record_list_export(&user, title, count, "spreadsheet");
    if let Err(e) = noted {
        return ctx.error(&e);
    }
    let dir = paths::reports_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(list_file(title, "csv"));
    match std::fs::write(&file, csv) {
        Ok(()) => {
            let _ = paths::open_external(&dir.display().to_string());
            ctx.toast(format!("Saved {}", file.display()), "success");
        }
        Err(e) => ctx.toast(format!("Could not save: {e}"), "danger"),
    }
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("customers", |c| {
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_reminder_count(reminder_count(c) as i32);
        if crm.get_tab() == 1 {
            refresh_reminders(c);
        }
        if crm.get_tab() == 2 {
            refresh_list_values(c);
            refresh_list(c);
        }
    });
    let ui = ctx.ui();
    let crm = ui.global::<Crm>();

    let c = ctx.clone();
    crm.on_refresh(move || {
        match c.ui().global::<Crm>().get_tab() {
            1 => refresh_reminders(&c),
            2 => {
                refresh_list_values(&c);
                refresh_list(&c);
            }
            _ => {}
        }
    });

    // Lists
    let c = ctx.clone();
    crm.on_ls_changed(move || {
        if c.ui().global::<Crm>().get_ls_kind() == 5 && STATE.with(|s| s.borrow().list_values.is_empty()) {
            refresh_list_values(&c);
        }
        refresh_list(&c);
    });
    let c = ctx.clone();
    crm.on_ls_detail_changed(move || {
        refresh_list_values(&c);
        refresh_list(&c);
    });
    let c = ctx.clone();
    crm.on_ls_open(move |id| c.ui().global::<People>().invoke_open_customer(id));
    let c = ctx.clone();
    crm.on_ls_print(move || {
        let list = STATE.with(|s| s.borrow().list.clone());
        let rows = list.iter().map(|x| ListLine { name: x.name.clone(), phone: x.phone.clone(), detail: x.detail.clone(), amount: x.amount }).collect();
        print_list(&c, &list_title(&c), &fmt::plural(list.len() as i64, "customer", "customers"), "Amount", rows);
    });
    let c = ctx.clone();
    crm.on_ls_csv(move || {
        let list = STATE.with(|s| s.borrow().list.clone());
        let mut csv = crate::admin::csv_line(&["Customer", "Mobile", "Why", "Amount", "Offers"]);
        for x in &list {
            let offers = match (x.no_messages, x.offers.as_str()) {
                (true, _) => "Do not message",
                (_, "yes") => "Agreed",
                (_, "no") => "Said no",
                _ => "Not asked",
            };
            csv.push_str(&crate::admin::csv_line(&[&x.name, &x.phone, &x.detail, &x.amount.to_plain(), offers]));
        }
        save_list(&c, &list_title(&c), list.len(), csv);
    });
    let c = ctx.clone();
    crm.on_ls_offer(move || {
        let list = STATE.with(|s| s.borrow().list.clone());
        let agreed = list.iter().filter(|x| x.offer_ok()).count();
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_offer_note(
            format!(
                "{agreed} of the {} on this list agreed to offers on WhatsApp and have a mobile; only they get it. It goes to Reminders under Offers, where you send each one from the shop's WhatsApp.",
                fmt::plural(list.len() as i64, "customer", "customers")
            )
            .into(),
        );
        crm.set_offer_name(list_title(&c).into());
        crm.set_offer_message("Namaste {name}, new arrivals are in at {shop}. Do visit us. Thank you.".into());
        crm.set_offer_error("".into());
        crm.set_offer_open(true);
    });
    let c = ctx.clone();
    crm.on_confirm_offer(move || {
        let list = STATE.with(|s| s.borrow().list.clone());
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        let user = c.actor();
        let r = c.store.borrow_mut().make_offer_list(&user, &crm.get_offer_name(), &crm.get_offer_message(), &list);
        match r {
            Ok((_, added, left)) => {
                crm.set_offer_open(false);
                c.toast(format!("{} added to Reminders under Offers{}", fmt::plural(added as i64, "customer", "customers"), if left > 0 { format!("; {left} left out") } else { String::new() }), "success");
                crm.set_reminder_count(reminder_count(&c) as i32);
            }
            Err(e) => crm.set_offer_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    crm.on_set_offers(move |yes| {
        let id = STATE.with(|s| s.borrow().customer);
        let user = c.actor();
        let r = c.store.borrow_mut().set_offers(&user, id, yes);
        match r {
            Ok(()) => c.toast(if yes { "Noted: they agreed to offers on WhatsApp" } else { "Noted: no offers" }, "success"),
            Err(e) => c.error(&e),
        }
        fill_customer(&c, id);
    });

    let c = ctx.clone();
    crm.on_edit_details(move || {
        let id = STATE.with(|s| s.borrow().customer);
        let Ok(p) = c.store.borrow().customer_profile(id) else { return };
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_ed_name(p.customer.name.clone().into());
        crm.set_ed_phone(p.customer.phone.clone().into());
        crm.set_ed_phone2(p.phone2.clone().into());
        crm.set_ed_email(p.email.clone().into());
        crm.set_ed_area(p.area.clone().into());
        crm.set_ed_address(p.customer.address.clone().into());
        crm.set_ed_birthday(day_month_text(&p.birthday).into());
        crm.set_ed_anniversary(day_month_text(&p.anniversary).into());
        crm.set_ed_gstin(p.customer.gstin.clone().into());
        crm.set_ed_language(LANGUAGES.iter().position(|(x, _)| *x == p.language).unwrap_or(0) as i32);
        crm.set_ed_no_messages(p.no_messages);
        let limit = c.store.borrow().customer_credit_limit(id).unwrap_or_default();
        crm.set_ed_limit(limit.own.map(fmt::limit_text).unwrap_or_default().into());
        crm.set_ed_limit_help(limit.usual.map(|u| format!("Empty: the shop's usual {}", u.format_inr())).unwrap_or_else(|| "Empty: no limit".into()).into());
        // Price lists (PRD §12): None, then each list; a stopped one says so.
        let lists = c.store.borrow().price_lists().unwrap_or_default();
        let on = c.store.borrow().customer_price_list(id).ok().flatten().map(|l| l.0);
        crm.set_ed_lists(fmt::strings(std::iter::once("None".to_string()).chain(lists.iter().map(|l| format!("{} ({}% off){}", l.name, retail_domain::gst::pct(l.off_bps), if l.active { "" } else { ", stopped" })))));
        crm.set_ed_list(on.and_then(|id| lists.iter().position(|l| l.id == id)).map(|i| i as i32 + 1).unwrap_or(0));
        crm.set_ed_error("".into());
        crm.set_ed_open(true);
    });

    let c = ctx.clone();
    crm.on_save_details(move || {
        let id = STATE.with(|s| s.borrow().customer);
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        let Ok(old) = c.store.borrow().customer(id) else { return };
        let user = c.actor();
        let input = CustomerInput {
            name: crm.get_ed_name().into(),
            phone: crm.get_ed_phone().into(),
            state_code: if crm.get_ed_gstin().trim().is_empty() { old.state_code.clone() } else { String::new() },
            gstin: crm.get_ed_gstin().into(),
            address: crm.get_ed_address().into(),
            notes: old.notes.clone(),
        };
        let details = CustomerDetails {
            email: crm.get_ed_email().into(),
            phone2: crm.get_ed_phone2().into(),
            area: crm.get_ed_area().into(),
            birthday: crm.get_ed_birthday().into(),
            anniversary: crm.get_ed_anniversary().into(),
            language: LANGUAGES[crm.get_ed_language().clamp(0, 2) as usize].0.into(),
            no_messages: crm.get_ed_no_messages(),
        };
        // Check the details first so a wrong birthday does not leave half the change saved.
        if let Err(e) = retail_store::customers::parse_day_month(&details.birthday).and(retail_store::customers::parse_day_month(&details.anniversary)) {
            return crm.set_ed_error(format!("Type birthdays and anniversaries as day and month, like 12 Mar. {e}").into());
        }
        // The owner's limit for this customer (PRD §14), checked first too; others never see it.
        let limit = if user.is_owner() {
            match fmt::parse_limit(&crm.get_ed_limit()) {
                Ok(l) => Some(l),
                Err(e) => return crm.set_ed_error(e.into()),
            }
        } else {
            None
        };
        let saved = c.store.borrow_mut().save_customer(&user, Some(id), &input);
        let mut r = saved.and_then(|_| c.store.borrow_mut().save_customer_details(&user, id, &details));
        if let (Ok(()), Some(limit)) = (&r, limit) {
            let own = c.store.borrow().customer_credit_limit(id).map(|l| l.own).unwrap_or_default();
            if own != limit {
                r = c.store.borrow_mut().set_credit_limit(&user, id, limit);
            }
        }
        // The price list the owner picked, when the shop has lists.
        if r.is_ok() && user.is_owner() {
            let lists = c.store.borrow().price_lists().unwrap_or_default();
            if !lists.is_empty() {
                let pick = usize::try_from(crm.get_ed_list() - 1).ok().and_then(|i| lists.get(i)).map(|l| l.id);
                let now = c.store.borrow().customer_price_list(id).ok().flatten().map(|l| l.0);
                if pick != now {
                    r = c.store.borrow_mut().set_customer_price_list(&user, id, pick);
                }
            }
        }
        match r {
            Ok(()) => {
                crm.set_ed_open(false);
                c.toast("Customer details saved", "success");
                c.ui().global::<People>().invoke_open_customer(id as i32);
            }
            Err(e) => crm.set_ed_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    crm.on_open_more(move || {
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_merge_search("".into());
        crm.set_merge_results(fmt::model(vec![]));
        crm.set_more_error("".into());
        crm.set_more_open(true);
    });
    let c = ctx.clone();
    crm.on_merge_search_changed(move |t| {
        let id = STATE.with(|s| s.borrow().customer);
        let found = if t.trim().chars().count() < 2 { vec![] } else { c.store.borrow().customers(&t).unwrap_or_default() };
        let rows = found
            .into_iter()
            .filter(|x| x.id != id)
            .take(6)
            .map(|x| row(x.id, x.name, x.phone, "", if x.dues.0 > 0 { format!("owes {}", x.dues.format_inr()) } else { String::new() }, "", ""))
            .collect();
        c.ui().global::<Crm>().set_merge_results(fmt::model(rows));
    });
    let c = ctx.clone();
    crm.on_pick_merge(move |other| {
        let id = STATE.with(|s| s.borrow().customer);
        let store = c.store.borrow();
        let (Ok(keep), Ok(o)) = (store.customer_profile(id), store.customer_profile(other as i64)) else { return };
        drop(store);
        STATE.with(|s| s.borrow_mut().merge_other = other as i64);
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        let owes = if o.customer.dues.0 > 0 { format!(", owes {}", o.customer.dues.format_inr()) } else { String::new() };
        crm.set_merge_text(
            format!(
                "{} ({}{owes}, {}, {}) moves into {} ({}). Their bills, dues, payments, stitching orders, and measurements become {}'s, their mobile becomes the second number, and their record goes. The dues add up the same.",
                o.customer.name,
                if o.customer.phone.is_empty() { "no mobile".to_string() } else { o.customer.phone.clone() },
                fmt::plural(o.bills, "bill", "bills"),
                fmt::plural(o.stitching_orders, "stitching order", "stitching orders"),
                keep.customer.name,
                keep.customer.phone,
                keep.customer.name
            )
            .into(),
        );
        crm.set_more_error("".into());
        crm.set_merge_confirm(true);
    });
    let c = ctx.clone();
    crm.on_confirm_merge(move || {
        let (id, other) = STATE.with(|s| (s.borrow().customer, s.borrow().merge_other));
        let user = c.actor();
        let r = c.store.borrow_mut().merge_customers(&user, id, other);
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        match r {
            Ok(()) => {
                crm.set_merge_confirm(false);
                crm.set_more_open(false);
                c.toast("Merged into one customer", "success");
                ui.global::<People>().invoke_open_customer(id as i32);
            }
            Err(e) => crm.set_more_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    crm.on_ask_remove(move || {
        let id = STATE.with(|s| s.borrow().customer);
        let Ok(p) = c.store.borrow().customer_profile(id) else { return };
        let name = p.customer.name.clone();
        let text = if p.bills > 0 || p.stitching_orders > 0 {
            format!("{name} has bills or stitching orders, so those are kept for GST and accounts. Their name becomes \"Customer removed\", and their mobile numbers, address, birthday, measurements, reminders, and notes are cleared.")
        } else {
            format!("{name} has no bills or stitching orders, so their record is deleted.")
        };
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_remove_text(text.into());
        crm.set_more_error("".into());
        crm.set_remove_confirm(true);
    });
    let c = ctx.clone();
    crm.on_confirm_remove(move || {
        let id = STATE.with(|s| s.borrow().customer);
        let user = c.actor();
        let r = c.store.borrow_mut().remove_customer(&user, id);
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        match r {
            Ok(kept) => {
                crm.set_remove_confirm(false);
                crm.set_more_open(false);
                c.toast(if kept { "Details cleared; their bills are kept" } else { "Customer deleted" }, "success");
                crate::ctx::go(&c, "customers");
            }
            Err(e) => crm.set_more_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    crm.on_save_data(move || {
        let id = STATE.with(|s| s.borrow().customer);
        let user = c.actor();
        if let Err(e) = c.store.borrow_mut().record_customer_export(&user, id, "everything held, PDF") {
            return c.error(&e);
        }
        let Some(doc) = customer_data_doc(&c, id) else { return };
        let slug: String = doc.title.trim_start_matches("Everything held about ").chars().map(|ch| if ch.is_alphanumeric() { ch.to_ascii_lowercase() } else { '-' }).collect();
        crate::print::save_report_pdf(&c, &doc, &format!("customer-data-{}-{}.pdf", slug.trim_matches('-'), retail_store::clock::fmt_date(today())));
    });

    // Reminders
    let c = ctx.clone();
    crm.on_rm_open(move |i| select(&c, i));
    let c = ctx.clone();
    crm.on_rm_next(move || {
        let len = STATE.with(|s| s.borrow().reminders.len()) as i32;
        let i = c.ui().global::<Crm>().get_rm_selected();
        if len > 0 {
            select(&c, (i + 1) % len);
        }
    });
    let c = ctx.clone();
    crm.on_rm_whatsapp(move || {
        let Some(r) = current(&c) else { return };
        let text: SharedString = c.ui().global::<Crm>().get_rm_message();
        match paths::open_external(&whatsapp_link(&r.phone, &text)) {
            Ok(()) => {
                STATE.with(|s| s.borrow_mut().opened = Some(r.customer_id));
                c.ui().global::<Crm>().set_rm_opened(true);
                c.toast("Opening WhatsApp with the message ready. Check it and press send there.", "success");
            }
            Err(e) => c.toast(format!("Could not open WhatsApp: {e}"), "danger"),
        }
    });
    let c = ctx.clone();
    crm.on_rm_sent(move || record(&c, "sent"));
    let c = ctx.clone();
    crm.on_rm_called(move || record(&c, "called"));
    let c = ctx.clone();
    crm.on_confirm_skip(move || {
        let Some(r) = current(&c) else { return };
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        let days = [1, 3, 7][crm.get_skip_when().clamp(0, 2) as usize];
        let user = c.actor();
        let res = c.store.borrow_mut().skip_reminder(&user, r.customer_id, &r.kind, r.ref_id, today() + time::Duration::days(days), &crm.get_skip_reason());
        match res {
            Ok(()) => {
                crm.set_skip_open(false);
                c.toast(format!("Skipped until {}", display_date(today() + time::Duration::days(days))), "success");
                refresh_reminders(&c);
            }
            Err(e) => c.error(&e),
        }
    });
    let c = ctx.clone();
    crm.on_rm_customer(move || {
        if let Some(r) = current(&c) {
            c.ui().global::<People>().invoke_open_customer(r.customer_id as i32);
        }
    });

    // Messages and days
    let c = ctx.clone();
    crm.on_open_messages(move || open_messages(&c));
    let c = ctx.clone();
    crm.on_msg_pick(move || pick_message(&c));
    let c = ctx.clone();
    crm.on_msg_default(move || {
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        crm.set_msg_text(default_message(MESSAGE_KINDS[crm.get_msg_kind().clamp(0, 5) as usize]).into());
    });
    let c = ctx.clone();
    crm.on_save_messages(move || {
        let ui = c.ui();
        let crm = ui.global::<Crm>();
        let kind = MESSAGE_KINDS[crm.get_msg_kind().clamp(0, 5) as usize];
        let lang = LANGUAGES[crm.get_msg_lang().clamp(0, 2) as usize].0;
        let num = |s: SharedString| s.trim().parse::<i64>().map_err(|_| "Type the days as whole numbers".to_string());
        let days = match (num(crm.get_d_after()), num(crm.get_d_every()), num(crm.get_d_max()), num(crm.get_d_uncollected())) {
            (Ok(a), Ok(e), Ok(m), Ok(u)) => ReminderDays { dues_after: a, dues_every: e, dues_max: m, uncollected_after: u },
            _ => return crm.set_msg_error("Type the days as whole numbers".into()),
        };
        let user = c.actor();
        let text = crm.get_msg_text().to_string();
        // Saving the usual English message keeps it following the default.
        let text = if text.trim() == default_message(kind) && lang == "en" { String::new() } else { text };
        let saved = c.store.borrow_mut().set_reminder_message(&user, kind, lang, &text);
        let r = saved.and_then(|_| c.store.borrow_mut().set_reminder_days(&user, days));
        match r {
            Ok(()) => {
                crm.set_msg_error("".into());
                c.toast("Reminder message and days saved", "success");
                pick_message(&c);
                refresh_reminders(&c);
                crate::home::refresh_badges(&c);
                crate::dues::refresh_if_open(&c);
            }
            Err(StoreError::NeedsApproval(_)) => crm.set_msg_error("Only the owner can change reminder messages".into()),
            Err(e) => crm.set_msg_error(e.to_string().into()),
        }
    });
}
