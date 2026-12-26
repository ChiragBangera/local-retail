//! "What do these numbers mean?" on Reports (PRD §19.4 Explain this report): plain words for
//! each report's columns, and the rows worth a look. The rows are found by fixed rules that
//! compare numbers the report already shows (sold below cost, discounts over 20% of the
//! listed price, stock below zero, no cost, dues over 90 days), never by guessing, so the
//! tests and the self-test can check every one.
//!
//! The definitions are kept here, beside [`crate::admin::build_report`], in the same switch
//! order; a test checks that every column on every report has one.

use retail_domain::gst::pct;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::reports::{AgeingRow, BookLine, DaySales, DiscountRow, ItemSales, MonthSales};

use crate::admin::{R_PURCHASES, ReportSpec, ReportView, S_BOUGHT, S_CUSTOMERS, S_ITEMS, S_RETURNS, report_title};
use retail_store::cuts::ItemCut;
use crate::fmt;

/// The rules, most urgent first: the order "worth a look" lists them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// Stock below zero: more sold than came in.
    BelowZero,
    /// Cash or bank going below zero after an entry.
    MoneyBelowZero,
    /// Sold for less than the goods cost (before GST, after discount).
    BelowCost,
    /// In stock or sold with no cost recorded.
    NoCost,
    /// Dues with a part more than 90 days old.
    OldDues,
    /// Discount over 20% of the listed price.
    BigDiscount,
    /// Stock on hand with no sale in 90 days (Stock → Slow stock).
    Slow,
}

impl Rule {
    /// What the rule looks for, as the end of "Checked for …".
    fn checks(self) -> &'static str {
        match self {
            Rule::BelowZero => "stock below zero",
            Rule::MoneyBelowZero => "a balance below zero",
            Rule::BelowCost => "sales below cost",
            Rule::NoCost => "items with no cost",
            Rule::OldDues => "dues over 90 days old",
            Rule::BigDiscount => "discounts over 20% of the listed price",
            Rule::Slow => "stock with no sale in 90 days",
        }
    }

    /// The end of "And 3 more …" for rows left out of the list.
    fn more(self) -> &'static str {
        match self {
            Rule::BelowZero => "below zero",
            Rule::MoneyBelowZero => "times below zero",
            Rule::BelowCost => "sold below cost",
            Rule::NoCost => "with no cost",
            Rule::OldDues => "with dues over 90 days old",
            Rule::BigDiscount => "with discounts over 20%",
            Rule::Slow => "slow",
        }
    }
}

/// One thing worth a look: the rule that found it, a sentence naming the row and what is
/// wrong, and what to do, which the dialog says once for each run of rows that share it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub rule: Rule,
    pub text: String,
    pub advice: &'static str,
}

/// A line of "Worth a look": a row, or the advice for the rows above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookLine {
    pub text: String,
    pub advice: bool,
}

/// What to do about sales below cost.
const CHECK_PRICES: &str = "Check the prices and discounts on these bills.";

/// The most rows the dialog lists; the rest are counted.
pub const MAX_LOOKS: usize = 5;
/// A discount over this share of the listed price is worth a look, in basis points (20%).
pub const BIG_DISCOUNT_BPS: i64 = 2_000;

/// A row's name with its details, such as "Cotton kurti, M, Teal".
pub fn named(name: &str, parts: &[&str]) -> String {
    std::iter::once(name).chain(parts.iter().copied()).filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(", ")
}

/// Sales by item, by size and colour, or by a product detail: sold below cost, or sold with
/// no cost recorded. Stitching and other services have no cost of goods, so they are left
/// out.
pub fn item_sale(r: &ItemSales) -> Option<Look> {
    let name = named(&fmt::item_name(&r.name, &r.brand), &[&r.detail]);
    if r.profit().is_negative() {
        return Some(Look {
            rule: Rule::BelowCost,
            text: format!("{name}: sold for {} before GST, but cost the shop {} ({} below cost).", r.sales.format_inr(), r.cost.format_inr(), r.profit().abs().format_inr()),
            advice: CHECK_PRICES,
        });
    }
    if !r.is_services() && r.cost.is_zero() && r.sales.0 > 0 {
        return Some(Look {
            rule: Rule::NoCost,
            text: format!("{name}: sold with no cost recorded, so all {} counts as profit.", r.sales.format_inr()),
            advice: "It was sold before any stock with a cost came in. Check the vendor bill or opening stock.",
        });
    }
    None
}

/// Sales by day: a day whose sales before GST were less than what the goods cost (this app's
/// bills; the old program's kept no cost).
pub fn day_sale(d: &DaySales) -> Option<Look> {
    d.profit().is_negative().then(|| Look {
        rule: Rule::BelowCost,
        text: format!("{}: sales before GST were {}, but the goods cost the shop {}.", fmt::date_text(&d.date), (d.taxable - d.old_taxable).format_inr(), d.cost.format_inr()),
        advice: CHECK_PRICES,
    })
}

/// Sales by month: a month whose sales before GST were less than what the goods cost (this
/// app's bills).
pub fn month_sale(m: &MonthSales) -> Option<Look> {
    m.profit().is_negative().then(|| Look {
        rule: Rule::BelowCost,
        text: format!("{}: sales before GST were {}, but the goods cost the shop {}.", crate::admin::month_name(m.year, m.month), (m.taxable - m.old_taxable).format_inr(), m.cost.format_inr()),
        advice: CHECK_PRICES,
    })
}

/// Discount Watch: a discount over 20% of the listed price, and goods sold below cost.
pub fn discount_row(r: &DiscountRow) -> Vec<Look> {
    let mut out = Vec::new();
    let rate = r.rate_bps();
    let name = named(&fmt::item_name(&r.label, &r.brand), &[&r.detail]);
    if rate > BIG_DISCOUNT_BPS {
        out.push(Look {
            rule: Rule::BigDiscount,
            text: format!("{name}: {}% off the listed price ({} off {} on {}).", pct(rate), r.discount.format_inr(), r.gross.format_inr(), fmt::plural(r.bills, "bill", "bills")),
            advice: "Check these discounts were meant.",
        });
    }
    if !r.cost.is_zero() && r.profit().is_negative() {
        out.push(Look {
            rule: Rule::BelowCost,
            text: format!("{name}: after discount the goods sold for {} before GST, {} less than they cost the shop.", r.taxable.format_inr(), r.profit().abs().format_inr()),
            advice: CHECK_PRICES,
        });
    }
    out
}

/// Stock on hand, value on a date, and slow stock: below zero, or in stock with no cost.
pub fn stock_row(name: &str, qty: Qty, value: Paise, metres: bool) -> Option<Look> {
    let unit = if metres { " m" } else { "" };
    if qty.0 < 0 {
        return Some(Look { rule: Rule::BelowZero, text: format!("{name}: {qty}{unit} in stock, below zero."), advice: "More was sold than came in. Count on the shelf, and check that no vendor bill is missing." });
    }
    if qty.is_positive() && value.is_zero() {
        return Some(Look { rule: Rule::NoCost, text: format!("{name}: {qty}{unit} in stock with no cost, so the stock value leaves it out."), advice: "Check the cost on the vendor bill or opening stock." });
    }
    None
}

/// Customer or vendor dues by age: a part more than 90 days old.
pub fn dues(r: &AgeingRow, vendors: bool) -> Option<Look> {
    let old = r.buckets[3];
    if old.is_zero() {
        return None;
    }
    let since = format!("oldest bill {}, {} days ago", fmt::date_text(&r.oldest), r.oldest_days);
    Some(if vendors {
        Look { rule: Rule::OldDues, text: format!("{}: {} of what the shop owes them is over 90 days old ({since}).", r.name, old.format_inr()), advice: "Check with the vendor and plan the payment." }
    } else {
        Look { rule: Rule::OldDues, text: format!("{}: {} unpaid for over 90 days ({since}).", r.name, old.format_inr()), advice: "Remind them, or call." }
    })
}

/// Cash book or bank book: each time the balance goes below zero after an entry.
pub fn balances(opening: Paise, lines: &[BookLine], bank: bool) -> Vec<Look> {
    let mut out = Vec::new();
    let mut before = opening;
    for l in lines {
        if l.balance.is_negative() && !before.is_negative() {
            let what = if l.narration.trim().is_empty() { "an entry".to_string() } else { format!("\"{}\"", l.narration.trim()) };
            let advice = if bank { "Check that no entry is missing or on the wrong day, unless the bank allows an overdraft." } else { "Cash cannot go below zero, so an entry is missing or on the wrong day." };
            out.push(Look { rule: Rule::MoneyBelowZero, text: format!("{}: the balance went to −{} after {what}.", fmt::date_text(&l.date), l.balance.abs().format_inr()), advice });
        }
        before = l.balance;
    }
    out
}

/// What a report is for, what each column means, other words worth defining, and the rules
/// it is checked with.
pub struct Help {
    pub about: &'static str,
    /// Each column heading, with its meaning.
    pub columns: Vec<(&'static str, &'static str)>,
    /// Other things on the report: the line under each name, shaded lines, and words used in
    /// the summary.
    pub notes: Vec<(&'static str, &'static str)>,
    pub checks: Vec<Rule>,
}

/// What the first column of Sales by item or Bought against sold means for its cut (PRD
/// §19.5).
fn cut_term(cut: &ItemCut, bought: bool) -> (&'static str, &'static str) {
    match cut {
        ItemCut::Item if bought => ("Item", "The product, all its sizes and colours together, with its brand in brackets."),
        ItemCut::Item => ("Item", "The product, all its sizes and colours together, with its brand in brackets. Stitching and other services are one line."),
        ItemCut::Variant if bought => ("Item, size and colour", "Each size and colour of a product, with its brand in brackets."),
        ItemCut::Variant => ("Item", "The product with its brand in brackets, and its size and colour under it. Stitching and other services are one line."),
        ItemCut::Brand => ("Brand", "Items of one brand together, however the brand was typed: capitals and extra spaces do not count. No brand is the items without one."),
        ItemCut::Section => ("Section", "Items of one section together, such as Womenswear. No section is the items without one."),
        ItemCut::Category => ("Category", "Items of one category together, such as Kurtis. No category is the items without one."),
        ItemCut::Type => ("How it is sold", "Items sold with sizes and colours, one piece per colour (like sarees), or by the metre (like fabric), as each item is set in Products → Lists."),
        ItemCut::SubItem => ("Sub-item", "Items of one sub-item together, named with its item, such as Formal Shirt. Each item has its own sub-items, so Formal Shirt and Formal Trouser are two lines. No sub-item is the items without one."),
        ItemCut::Size => ("Size", "Every item's sizes of one name together, such as every M. No size is items without sizes, such as sarees."),
        ItemCut::Colour => ("Colour", "Every item's colours of one name together. No colour is the items without one."),
        ItemCut::PriceRange => ("Price range", "Each size and colour by its selling price now: under ₹500, ₹500–999, ₹1,000–2,499, ₹2,500–4,999, or ₹5,000 and above."),
        ItemCut::Name => ("Item name", "Every product of one item on the Item list together, such as every Vest, whatever its brand. No item name is products saved before the lists."),
        ItemCut::Model => ("Model or design", "Items of one model or design together, named with its brand, such as Jockey 8820 or Kasavu. Each brand has its own models, so two brands' 8820 are two lines. No model or design is the items without one."),
        ItemCut::Other(name) => (
            intern(name.clone()),
            intern(format!("Items with the same {0} together, picked from the {0} list the owner keeps. No {0} is the items without one.", name.to_lowercase())),
        ),
    }
}

/// A detail the owner named, kept for the life of the app so help can show it beside the
/// fixed words. Each name is kept once, so the few the shop has cost nothing.
fn intern(s: String) -> &'static str {
    thread_local! {
        static KEPT: std::cell::RefCell<std::collections::HashSet<&'static str>> = Default::default();
    }
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        if let Some(found) = k.get(s.as_str()) {
            return *found;
        }
        let kept: &'static str = Box::leak(s.into_boxed_str());
        k.insert(kept);
        kept
    })
}

/// Notes for a report grouped by a product detail, with what a group line adds up.
fn cut_notes(totals: &'static str) -> [(&'static str, &'static str); 2] {
    [("By the metre", "Fabric sold by the metre is a line of its own, as metres and pieces cannot be added."), ("Group totals", totals)]
}

/// Sales by item over more than one financial year (PRD §19.5 lifetime insights).
const YEARS_NOTE: (&str, &str) = ("Each financial year", "When the days cover more than one financial year, each year's sales before GST are under the name, oldest first, and the spreadsheet has a column for each year.");

/// What a group line on Sales by item and Bought against sold adds up.
const SALES_TOTALS: &str = "A line adds up its items. Sell-through and margin are worked out from those totals, so the lines add up to the report without grouping.";

/// What the first column of a stock report means for its cut (PRD §19.5).
fn stock_term(cut: &ItemCut) -> (&'static str, &'static str) {
    match cut {
        ItemCut::Variant => ("Item", "Each size and colour, with its brand in brackets."),
        c => cut_term(c, true),
    }
}

/// The line under each row of a stock report: `each` for sizes and colours, `item` for whole
/// items (empty when there is none), and the group's for groups.
fn under(cut: &ItemCut, each: &'static str, item: &'static str, group: &'static str) -> Vec<(&'static str, &'static str)> {
    match cut {
        ItemCut::Variant => vec![("Under each item", each)],
        ItemCut::Item if item.is_empty() => vec![],
        ItemCut::Item => vec![("Under each item", item)],
        _ => vec![("Under each line", group)],
    }
}

/// The definitions for a report, in [`crate::admin::build_report`]'s switch order.
pub fn help(spec: &ReportSpec) -> Help {
    let mut h = help_for(spec);
    if !spec.owner && (spec.report == 1 || (spec.report == 0 && spec.sales == S_ITEMS)) {
        h.columns.retain(|(label, _)| !matches!(*label, "Gross profit" | "Profit after discount" | "Margin"));
        h.checks.retain(|rule| !matches!(rule, Rule::BelowCost | Rule::NoCost));
    }
    // Reports cut by product details can show only some of them (PRD §19.5).
    if spec.has_cut() {
        h.notes.push(("Show only", "Keep any mix of details, such as one brand in one size: click a group, or use Show only… to add a detail. Group by then splits what is kept any way you like. Each detail's x takes it off."));
    }
    h
}

/// Purchases → By vendor, and Purchases by vendor in the year-end pack.
fn by_vendor_help() -> Help {
    Help {
        about: "What the shop bought from each vendor, biggest first. Bills count on the vendor's bill date.",
        columns: vec![
            ("Vendor", "Who the shop bought from."),
            ("Value before GST", "The goods' value without the GST, less goods sent back."),
            ("GST paid", "GST on those bills, less GST on goods sent back. A Regular shop claims it back as input credit; under Composition it is part of what the goods cost."),
            ("Bills total", "What the vendor bills came to with GST, less what went back."),
        ],
        notes: vec![("Under each vendor", "How many bills, the vendor's GSTIN, goods sent back, and what the shop paid them in the period.")],
        checks: vec![],
    }
}

/// What a headline figure over a report means (2026-12-03), by its label; the discount
/// budget's label carries its year.
pub fn figure_meaning(label: &str) -> Option<&'static str> {
    Some(match label {
        "Sales" => "What the bills came to with GST, after what came back on returns and exchanges. Its note sets it beside the days before: the day before, the same days of last month or last year, or as many days just before chosen dates.",
        "Average bill" => "Sales divided by the number of bills.",
        "Gross profit" => "Sales before GST less what the goods cost the shop, before rent, salaries, and other running costs. The old program's bills kept no cost, so they are left out of it.",
        "Discount" => "Money taken off the price on the tag, after returns. Discount Watch shows where it went.",
        "Came back" => "What customers brought back in these days, already taken off the sales.",
        "Sales before GST" => "What the items sold for after discount, without the GST, less returns.",
        "Discount given" => "Money taken off the listed price on bills in these days, by the cashier, a scheduled sale, or a price list. Returns are not discounts, so nothing is taken off for them. Its note sets it beside the days before.",
        "Bills with a discount" => "How many bills had any money off, out of every bill with these items.",
        "Typed at the counter" => "The part of the discount the cashier typed on items or on the whole bill. The rest came from scheduled sales and customers' price lists.",
        "Profit after discount" => "What the goods sold for before GST, after discount, less what they cost the shop.",
        "Bought, before GST" => "The goods on vendor bills dated in these days, without GST, less goods sent back. Its note sets it beside the days before.",
        "With GST" => "The same with GST. A Regular shop claims this GST back; under Composition or without GST it is part of what the goods cost.",
        "Sent back to vendors" => "Goods returned to vendors in these days, with GST, already taken off what was bought.",
        "Paid to vendors" => "Money paid to vendors in these days, for any of their bills.",
        "You owe vendors" => "What the shop owes all its vendors today, whatever days the report shows.",
        l if l.starts_with("Discount budget") => "What the owner allows for discounts this financial year, set in Settings → Selling and returns → Discounts: what is left, and how much is used. Used is the discount on this year's bills, less the part on goods since returned. Within pace means that at the pace so far the year ends within the budget. Sales are never stopped.",
        _ => return None,
    })
}

fn help_for(spec: &ReportSpec) -> Help {
    use Rule::*;
    let h = |about: &'static str, columns: &[(&'static str, &'static str)], notes: &[(&'static str, &'static str)], checks: &[Rule]| Help { about, columns: columns.to_vec(), notes: notes.to_vec(), checks: checks.to_vec() };
    let what_by = [("Date", "The day it happened."), ("By", "Who did it in the app.")];
    match spec.report {
        0 => match spec.sales {
            S_ITEMS => {
                let cut = spec.item_cut();
                let mut notes = vec![if cut.is_group() {
                    ("Under each line", "How many items it holds, how many came back, and how much was taken off the price on the tag. Click a line to see its items.")
                } else {
                    ("Under each item", "How many came back, and how much was taken off the price on the tag.")
                }];
                if cut.is_group() {
                    notes.extend(cut_notes(if spec.owner { SALES_TOTALS } else { "A line adds up its items." }));
                    notes.push(("Stitching and services", "Stitching and other services are a line of their own in every grouping, as they are not goods."));
                }
                notes.push(YEARS_NOTE);
                notes.push(("Old program", "Bills from the shop's old program are not here: their item names were typed by hand, with no brand or size. Sales by day and Sales by year count them."));
                h(
                    "Which items earn the shop the most, best sellers first. Customer returns are taken off and cancelled bills are left out.",
                    &[
                        cut_term(&cut, false),
                        ("Sold", "Pieces (or metres) sold, less what customers brought back."),
                        ("Sales before GST", "What they sold for after discount, without the GST, less returns."),
                        ("Discount", "Taken off the price on the tag, on the item or the whole bill. A piece that came back takes its discount with it."),
                        ("Gross profit", "Sales before GST less what those goods cost the shop. Rent, salaries, and other running costs are not taken off."),
                        ("Margin", "Gross profit as a share of sales before GST."),
                    ],
                    &notes,
                    &[BelowCost, NoCost],
                )
            }
            S_RETURNS => match spec.ret {
                1 => h(
                    "Why things come back: the customer's reason, the item's condition when checked, and who is responsible, each counted on its own, most pieces first.",
                    &[
                        ("Reason", "The reason, condition, or who is responsible, under its heading. Not recorded is for returns made before these were asked."),
                        ("Pieces", "Pieces (or metres) that came back."),
                        ("Returns", "Credit notes: one return can have several pieces."),
                        ("Value", "What those credit notes came to, GST included."),
                    ],
                    &[("Under each line", "Its share of the value of everything that came back."), ("Pieces sold", "In the summary: pieces sold on bills in the period, so the returns can be set against them.")],
                    &[],
                ),
                2 => h(
                    "Which items come back most, to spot sizes that run small or large and quality problems, most pieces first.",
                    &[
                        ("Item", "The item, with its brand in brackets."),
                        ("Sold", "Pieces sold on bills in the period."),
                        ("Came back", "Pieces that came back in the period, whenever they were sold."),
                        ("Return rate", "Came back out of sold. Not sold in this period means it came back from an earlier bill."),
                    ],
                    &[("Under each item", "How many came back for each reason, most first."), ("Too few sold to judge", "Fewer than 5 sold: one return makes the rate look high.")],
                    &[],
                ),
                3 => h(
                    "Claims the shop made to vendors for defective pieces, opened in the period, and any still waiting.",
                    &[
                        ("Claim", "The item and the vendor."),
                        ("Opened", "The day the claim was made."),
                        ("Vendor's answer", "Still waiting (and for how long), taken back on a debit note, a new piece sent, or refused."),
                        ("Value at cost", "What the pieces cost the shop."),
                    ],
                    &[("Under each line", "The claim number, how many pieces, the vendor bill they came on, and what is wrong.")],
                    &[],
                ),
                crate::admin::RET_HELD => h(
                    "Returned pieces that are not on sale as of today, held longest first, so none is forgotten.",
                    &[
                        ("Item", "The item, size, and colour."),
                        ("Pieces", "How many pieces are held."),
                        ("Held for", "Days since they came back."),
                        ("Value at cost", "What they cost the shop. Held stock is kept apart from the stock on sale."),
                    ],
                    &[("Under each line", "Where it is (to check, cleaning or pressing, repair or alteration, damaged, or waiting for the vendor), then the credit note, the reason, the condition, and any note.")],
                    &[],
                ),
                5 => h(
                    "How the period's returns were settled: money given back by each way, taken off dues, or credit for a new bill.",
                    &[("Settled by", "How the customer was given back what they paid."), ("Returns", "How many returns were settled this way."), ("Amount", "What they came to, GST included.")],
                    &[("Under each line", "What it means for the shop's money.")],
                    &[],
                ),
                6 => h(
                    "What was done outside the usual return rules, newest first, with who approved it: claims after the return window, returns without a bill, and held pieces written off or put back as seconds.",
                    &[
                        ("What was done", "The kind of exception."),
                        ("Date", "The day it was done."),
                        ("Approved by", "The owner who approved or decided it."),
                        ("Amount", "The credit for claims and returns without a bill; the loss at cost for write-offs and seconds."),
                    ],
                    &[("Under each line", "The document, the item or bill, and why it was done.")],
                    &[],
                ),
                _ => h(
                    "Everything that came back or was undone, newest first: customer returns and exchanges, cancelled bills, and goods sent back to vendors.",
                    &[("What happened", "A customer return, an exchange, a cancelled bill, or goods sent back to a vendor."), what_by[0], what_by[1], ("Amount", "The credit note, the cancelled bill, or the goods sent back, GST included.")],
                    &[("Under each line", "The document number, the bill it was against, who it was for, the reason, and how it was settled.")],
                    &[],
                ),
            },
            S_BOUGHT => {
                let cut = spec.item_cut();
                let mut notes = vec![if cut.is_group() {
                    ("Under each line", "How many items it holds, the parts of each number, and how many are in the shop now. Click a line to see its items.")
                } else {
                    ("Under each item", "The parts of each number, and how many are in the shop now.")
                }];
                if cut.is_group() {
                    notes.extend(cut_notes(if spec.owner { SALES_TOTALS } else { "A line adds up its items." }));
                }
                h(
                    "What sold out of what the shop bought in the period, lowest sell-through first, to see what is not moving.",
                    &[
                        cut_term(&cut, true),
                        ("Bought", "Pieces (or metres) on vendor bills dated in the period, less what went back to vendors."),
                        ("Sold", "Pieces sold on bills in the period, less what customers brought back."),
                        ("Sell-through", "Sold out of bought. 100% means everything bought has sold. Not bought means it sold from older stock."),
                    ],
                    &notes,
                    &[BelowZero],
                )
            }
            S_CUSTOMERS if !spec.owner => h("Customer reports are the owner's.", &[], &[], &[]),
            S_CUSTOMERS => match spec.cust {
                1 => h(
                    "The customers who spent most in the period, biggest first, to know the shop's regulars. Walk-in bills have no name and are not here.",
                    &[
                        ("Customer", "The customer's name, with their mobile number under it."),
                        ("Bills", "How many bills they had in the period. Cancelled bills are not counted."),
                        ("Visits", "Days they came in the period: with a bill or to book stitching."),
                        ("Spent", "What their bills came to, GST included, less what they returned."),
                    ],
                    &[("Each financial year", "When the days cover more than one financial year, what they spent in each year is under the name, oldest first.")],
                    &[],
                ),
                2 => h(
                    "Reminders the shop sent on WhatsApp or by phone in the period, by kind, and whether dues came in after them.",
                    &[
                        ("Reminder", "The kind of reminder: dues, stitching ready, not collected, trial or delivery tomorrow, birthdays, anniversaries, or offers."),
                        ("Sent", "Reminders sent from the shop's WhatsApp and marked Sent."),
                        ("Called", "Customers called instead and marked Called."),
                        ("Dues paid in 7 days", "For dues only: what those customers paid off within 7 days after a reminder, each payment counted once."),
                    ],
                    &[("Under each line", "How many customers, and how many reminders were skipped for another day.")],
                    &[],
                ),
                _ => h(
                    "How many customers were new and how many came back, month by month, and how much of the sales came from customers who came back.",
                    &[
                        ("Month", "The calendar month of the bills."),
                        ("New", "Named customers whose first visit (a bill or a stitching order) was in that month."),
                        ("Returning", "Named customers who had come before that month."),
                        ("From returning", "Returning customers' bills as a share of all the month's sales, walk-ins included."),
                    ],
                    &[("Under each month", "The month's sales, GST included, from new customers, returning customers, and walk-ins (bills with no name).")],
                    &[],
                ),
            },
            _ if spec.is_by_year() => h(
                "Every financial year side by side, the old program's years and this app's, so the shop's growth over the years shows. With Only … to … ticked, every year counts the same days the year still running has had, so each compares like for like.",
                &[
                    ("Financial year", "April to March. The year still running counts up to today."),
                    ("Bills", "How many bills were made in the year. Cancelled bills are not counted."),
                    ("Average bill", "What one bill came to on average: the sales divided by the bills."),
                    ("Sales", "What the year's bills came to, GST included. Customer returns are not taken off."),
                ],
                &[
                    ("Under each year", "Where the figures come from (the old program's records or this app), and how much more or less the year sold than the year before. The year still running is compared with the same days a year before."),
                    ("Bar", "Each year's sales against the best year."),
                    ("Shaded line", "Every year together."),
                ],
                &[],
            ),
            _ if spec.is_by_month() => h(
                "How much the shop sold each month of the financial year, against the same month a year before, so the busy festival and wedding months stand out. Customer returns and exchanges are taken off in the month they came back.",
                &[
                    ("Month", "The calendar month the bills were made in. The month still running counts up to today."),
                    ("Gross profit", "Sales before GST less what the goods cost the shop. Rent, salaries, and other running costs are not taken off. Not kept means the month's bills are from the old program, which kept no cost."),
                    ("A year before", "Sales before GST in the same month a year before; for the month still running, the same days a year before. No bills means none were made in the app then."),
                    ("Sales before GST", "What the month's bills came to after discount, without the GST, less what came back on returns and exchanges that month."),
                ],
                &[
                    ("Under each month", "How many bills, and how much more or less the month sold than a year before. Busy month marks a month that sold at least one and a half times the average month with bills, once three months have bills."),
                    ("Bar", "Each month's sales before GST against the busiest month of the year."),
                    ("Shaded line", "The year's totals, against the same days a year before."),
                ],
                &[BelowCost],
            ),
            _ => h(
                "How much the shop sold each day, newest day first, less what came back on returns and exchanges that day.",
                &[
                    ("Day", "The day the bills were made."),
                    ("Bills", "How many bills were made that day. Cancelled bills are not counted."),
                    ("Discount", "Money taken off listed prices on that day's bills."),
                    ("Sales", "What the day's bills came to, GST included."),
                ],
                &[("Under each day", "The GST collected, and the gross profit: sales before GST less what the goods cost the shop. Days from the old program's records say so, with the tax inside their bills and no profit, as the old program kept no cost.")],
                &[BelowCost],
            ),
        },
        1 => {
            if spec.outcomes {
                return h(
                    "Each discounted line with what the app knew when the discount was given, and how it turned out since, newest first, to learn which discounts helped.",
                    &[
                        ("Item", "The item, size, and colour."),
                        ("Discount", "The line's discount, with its share of any discount on the whole bill."),
                        ("Came back", "Pieces of this line returned since."),
                        ("Since then", "Pieces of the item sold on later bills, and how many are left now."),
                    ],
                    if spec.owner { &[
                        ("Under each line", "The safe price and whether it went below it (and who approved); the stock, days in the shop, and sales in the 30 days before; the price each against the listed price; the reason; and the bill and day."),
                        ("Safe price", "Cost plus the minimum margin in Settings, GST included: going lower needs the owner."),
                    ] } else {
                        &[("Under each line", "Stock and recent sales, the selling and listed prices, the reason and the bill date.")]
                    },
                    &[],
                );
            }
            let cut = spec.item_cut();
            if spec.is_tops() {
                return h(
                    "Which brands, items, sub-items, models, and sizes had the most discount, the top three of each, so you see at once where the money off went.",
                    &[
                        ("Most discounted", "Under each detail's shaded heading, its three groups with the most money off, or the highest share off with that Sort. A detail already kept with Show only is left out, and so are items with no value for a detail. Click a heading to see every group of that detail, or a line to see its items."),
                        ("At listed price", "What the items would have sold for at their listed price, GST included."),
                        ("Discount", "Money taken off the listed price: discounts on items and on the whole bill."),
                        ("% off", "The discount as a share of the listed price."),
                        ("Profit after discount", "What the goods sold for before GST, after discount, less what they cost the shop."),
                    ],
                    &[
                        ("Under each line", "How many items it holds, how many were sold on how many bills, and what was sold before GST."),
                        ("10%+", "Marks a line where the discount was 10% or more of the listed price."),
                        ("Group totals", "A line adds up its items, and a bill with two of them counts once. Each detail splits the same discount its own way, so the details do not add up to each other."),
                    ],
                    &[],
                );
            }
            let first = match spec.group {
                0 => ("Reason", "The reason written on the bill. No discount and No reason given are lines of their own."),
                1 => ("Cashier", "Who made the bills."),
                _ => cut_term(&cut, false),
            };
            let under = if !spec.has_cut() {
                "How many bills, and what was sold before GST."
            } else if cut.is_group() {
                "How many items it holds, how many were sold on how many bills, and what was sold before GST. Click a line to see its items."
            } else {
                "How many were sold on how many bills, and what was sold before GST."
            };
            let mut notes = vec![("Under each line", under), ("10%+", "Marks a line where the discount was 10% or more of the listed price.")];
            if spec.has_cut() && cut.is_group() {
                notes.extend(cut_notes("A line adds up its items, and a bill with two of them counts once. The discount share is worked out from those totals, so the lines add up to the report without grouping."));
            }
            if spec.has_cut() {
                notes.push(("Stitching and services", "Stitching and other services are a line of their own, as they are not goods."));
            }
            if spec.has_cut() && cut == ItemCut::Name && spec.budget {
                notes.push(("Budget", "An item with its own discount budget (Settings → Selling and returns → Discounts) says how much of it this financial year's bills have used, less returns, whatever the period shown."));
            }
            h(
                "Where the discounts went, biggest first. Cancelled bills are left out, and returns are not discounts.",
                &[
                    first,
                    ("At listed price", "What the items would have sold for at their listed price, GST included."),
                    ("Discount", "Money taken off the listed price: discounts on items and on the whole bill."),
                    ("% off", "The discount as a share of the listed price. Sort can put the highest share first."),
                    ("Profit after discount", "What the goods sold for before GST, after discount, less what they cost the shop."),
                ],
                &notes,
                &[BigDiscount, BelowCost],
            )
        }
        2 if spec.gst == 1 => by_vendor_help(),
        R_PURCHASES => match spec.purch {
            1 => {
                let cut = spec.item_cut();
                let mut notes = vec![if cut.is_group() {
                    ("Under each line", "How many items it holds, from how many vendors on how many bills, and how much was sent back. Click a line to see its items.")
                } else {
                    ("Under each item", "From how many vendors on how many bills, and how much was sent back.")
                }];
                if cut.is_group() {
                    notes.extend(cut_notes("A line adds up its items. The average cost is worked out from those totals."));
                }
                notes.push(("Old program", "Vendor bills from the shop's old program are not here, as they have no items. By vendor shows them."));
                h(
                    "What the shop bought, biggest value first, less goods sent back. Vendor bills count on the vendor's bill date, and goods sent back on the day they went back.",
                    &[
                        // Its size and colour sit under the item, as on Sales by item.
                        if cut == ItemCut::Variant { ("Item", "The product with its brand in brackets, and its size and colour under it.") } else { cut_term(&cut, true) },
                        ("Bought", "Pieces (or metres) on the vendor bills, less what was sent back."),
                        ("Value before GST", "What they cost without the GST, less goods sent back."),
                        ("Average cost", "Value before GST for each piece (or metre) kept."),
                        ("Total with GST", "What the vendor bills came to for them with GST, less what went back."),
                    ],
                    &notes,
                    &[],
                )
            }
            2 => h(
                "Every vendor bill in these days, newest first by the vendor's bill date, with the goods sent back to vendors. Click a bill to see it with its photo or PDF.",
                &[
                    ("Vendor", "Who the shop bought from, or sent goods back to."),
                    ("Bill date", "The date on the vendor's bill, or the day the goods went back."),
                    ("Value before GST", "The goods' value without the GST. Goods sent back show with a minus."),
                    ("GST", "GST on the bill."),
                    ("Total", "What the bill came to with GST."),
                ],
                &[("Under each bill", "The vendor's bill number, the pieces (or metres), and the day the goods came in when that was another day. Sent back lines give their own number.")],
                &[],
            ),
            _ => by_vendor_help(),
        },
        2 => h(
            "GST collected on sales, by rate, after returns. Your accountant files the GST return from this and the GST return files.",
            &[
                ("GST rate", "The rate charged on the items."),
                ("Value before GST", "Sales at that rate without the GST, less returns (the taxable value)."),
                ("CGST + SGST", "GST on sales inside the state, half to the centre and half to the state."),
                ("IGST", "GST on sales to customers in another state."),
            ],
            &[("Input credit", "GST the shop paid on vendor bills. It is taken off the GST collected, so less is paid.")],
            &[],
        ),
        3 => h(
            "Sales by HSN code after returns, bills to GST-registered customers, and the bill numbers used, for the GST return.",
            &[
                ("HSN / SAC", "The code for the kind of goods (HSN), or for stitching (SAC). B2B lines are bills to customers with a GSTIN; issued lines are the bill and credit note numbers used."),
                ("Quantity", "Pieces or metres sold under that code, less returns. On issued lines, how many numbers were used."),
                ("Value before GST", "Sales without the GST, less returns."),
                ("Tax", "CGST, SGST, and IGST together."),
            ],
            &[("Under each line", "The GST rate and how the tax splits. On B2B lines, the date, customer, GSTIN, and bill total.")],
            &[],
        ),
        4 => match spec.stock {
            1 => h(
                "Stock that went out without a bill, or was found: shelf counts, lost or damaged goods, own use, gifts, and samples.",
                &[("What happened", "A shelf count, goods lost or damaged, or own use, a gift, or a sample."), what_by[0], what_by[1], ("Value at cost", "What the stock that went out cost the shop. A + means stock found on a count.")],
                &[("Under each line", "The document number, each item and how many, and the note."), ("Purchase GST to reverse", "GST claimed on goods that went out for own use or as gifts. Your accountant takes it off the input credit.")],
                &[],
            ),
            2 => {
                let cut = spec.item_cut();
                let mut notes = under(&cut, "Size, colour, and item code.", "", "How many items it holds. Click a line to see its items.");
                if cut.is_group() {
                    notes.extend(cut_notes("A line adds up its items, and its average cost is worked out from those totals, so the lines add up to the report without grouping."));
                }
                notes.push(("Shaded line", "The total at cost: all stock, which should match the books, or the group's."));
                if !spec.kept().is_empty() || cut.is_group() {
                    notes.push(("Printed and saved", "Every size and colour under its group, with each group's total, for the year-end stock statement."));
                }
                h(
                    "Stock in the shop at the end of the day chosen, at what it cost, for the year-end stock statement.",
                    &[
                        stock_term(&cut),
                        ("Quantity", "Pieces (or metres) in the shop at the end of that day."),
                        ("Average cost", "What one piece cost on average, before GST."),
                        ("Value at cost", "Quantity times average cost."),
                    ],
                    &notes,
                    &[BelowZero, NoCost],
                )
            }
            3 => {
                let cut = spec.item_cut();
                let mut notes = under(&cut, "Size, colour, item code, and when it was last bought.", "When it was last bought.", "How many items it holds and when they were last bought. Click a line to see its items.");
                if cut.is_group() {
                    notes.extend(cut_notes("A line adds up its slow sizes and colours; its last sale is the latest of theirs."));
                }
                h(
                    if spec.owner {
                        "Items in the shop for a while with no sale in the days chosen, biggest value first, to decide what to clear. New arrivals are not counted. The owner's Plan a clearance sale… puts them in a sale, each at the most off that keeps it at or above its safe price."
                    } else {
                        "Items with no sale in the days chosen, biggest value first. New arrivals are excluded."
                    },
                    &[stock_term(&cut), ("In stock", "Pieces (or metres) in the shop now."), ("Last sold", "How long ago it last sold, or Never."), ("Value at cost", "What the stock on hand cost the shop.")],
                    &notes,
                    &[NoCost],
                )
            }
            _ => {
                let cut = spec.item_cut();
                let mut notes = under(&cut, "Size, colour, and item code.", "The average cost of one piece.", "How many items it holds, and the average cost of one piece. Click a line to see its items.");
                if cut.is_group() {
                    notes.extend(cut_notes("A line adds up its items, and its average cost is worked out from those totals, so the lines add up to the report without grouping."));
                }
                h(
                    "What is in the shop now, with its value at what it cost and at today's selling prices.",
                    &[
                        stock_term(&cut),
                        ("In stock", "Pieces (or metres) the app counts in the shop now."),
                        if cut == ItemCut::Variant { ("Price", "The selling price, GST included.") } else { ("At selling price", "What it would sell for at today's selling prices, GST included.") },
                        ("Value at cost", "In stock times the average cost paid to vendors, before GST."),
                    ],
                    &notes,
                    &[BelowZero, NoCost, Slow],
                )
            }
        },
        5 => h(
            "Whether the shop made money in the period: income less expenses. Amounts are before GST, because GST is not the shop's income.",
            &[("Account", "Each kind of income or expense in the books."), ("Amount", "The total for the period.")],
            &[
                ("Income", "Sales less returns, stitching charges, and round-off."),
                ("Expenses", "What the goods sold cost, stitching paid to tailors and cutters, gifts, stock lost, and running costs such as rent."),
                ("Shaded lines", "The totals, and the profit or loss."),
            ],
            &[],
        ),
        6 => h(
            "What the shop owns, what it owes, and the owner's share, on the day. The two sides always match.",
            &[("Account", "Each account with a balance on the day."), ("Amount", "The balance on the day.")],
            &[
                ("What the shop owns", "Cash, bank, stock at cost, and dues customers owe (assets)."),
                ("What the shop owes", "Vendor dues, GST to pay, and advances taken (liabilities)."),
                ("Owner's share", "Money the owner put in, less what was taken out, plus the profit so far (equity)."),
            ],
            &[],
        ),
        7 => match spec.acct {
            1 | 2 => h(
                if spec.acct == 2 { "Whom the shop owes, oldest dues first. Payments are set against the oldest bills." } else { "Who owes the shop, oldest dues first. Money collected on a bill pays that bill; other payments pay the oldest bills." },
                &[
                    if spec.acct == 2 { ("Vendor", "Each vendor the shop owes money.") } else { ("Customer", "Each customer who owes money.") },
                    ("Up to 60 days", "Dues from bills up to 60 days old."),
                    ("Over 60 days", "Dues from bills more than 60 days old."),
                    ("Total due", "Everything owed."),
                ],
                if spec.acct == 2 {
                    &[("Under each name", "Phone, the oldest unpaid bill, and the dues by age: up to 30, 31–60, 61–90, and over 90 days.")]
                } else {
                    &[
                        ("Under each name", "Phone, the oldest unpaid bill, and the dues by age: up to 30, 31–60, 61–90, and over 90 days."),
                        ("Over limit", "Owes more than the most this customer may owe: their own limit, or the shop's usual one in Settings. Leaving more due on a bill needs the owner."),
                    ]
                },
                &[OldDues],
            ),
            3 => h(
                "Every entry in one account for the period, with the balance after each.",
                &[
                    ("Entry", "What the entry was for."),
                    ("Debit", "Added on the debit side: money in, or something the shop has or spent."),
                    ("Credit", "Added on the credit side: money out, or something the shop owes or earned."),
                    ("Balance", "The account's balance after the entry, on its usual side."),
                ],
                &[("Usual side", "Assets and expenses usually have a debit balance; what the shop owes, the owner's share, and income usually have a credit balance. Other side means the balance went the unusual way.")],
                &[],
            ),
            _ => h(
                "Every account with a balance on the day. Debits and credits add up to the same total, which shows every entry was recorded on both sides.",
                &[
                    ("Account", "Each account in the books. Click one to see its ledger."),
                    ("Debit", "A balance on the debit side: what the shop has or spent (assets and expenses)."),
                    ("Credit", "A balance on the credit side: what the shop owes or earned (liabilities, owner's share, and income)."),
                ],
                &[],
                &[],
            ),
        },
        8 => match spec.book {
            1 | 2 => h(
                if spec.book == 2 { "The bank account: the balance at the start, every amount in and out, and the balance after each." } else { "Cash in the shop: the balance at the start, every amount in and out, and the balance after each." },
                &[("What", "What the money was for."), ("In", "Money that came in."), ("Out", "Money that went out."), ("Balance", "What was left after it.")],
                &[("Below zero", "Marks a balance below zero after an entry.")],
                &[MoneyBelowZero],
            ),
            3 if spec.is_expense_head() => h(
                "Each expense of one head in the period, newest first. Click one to see the photo or PDF of its receipt; the owner can add one there.",
                &[("Note", "What was written when it was recorded, or the head when nothing was."), ("Date", "The day it was paid."), ("Paid by", "Cash, UPI, or bank."), ("Amount", "What was paid.")],
                &[("Receipt kept", "Under the note: a photo or PDF of the receipt is kept with the expense.")],
                &[],
            ),
            3 => h(
                "Running costs recorded in the period, by head, biggest first. Click a head to see each expense and its receipt. Stock bought and payments to vendors or tailors are not expenses here.",
                &[("Spent on", "The expense head, such as rent or electricity."), ("Entries", "How many expenses were recorded."), ("Share", "This head's part of all expenses."), ("Amount", "The total spent.")],
                &[],
                &[],
            ),
            4 => h(
                "Money that actually moved in the period, by how it was paid.",
                &[("Paid by", "Cash, UPI, card, or bank."), ("In", "Money that came in."), ("Out", "Money that went out."), ("Net", "In less out.")],
                &[("Under each line", "What the money was for: bills, dues collected, vendors, and so on.")],
                &[],
            ),
            5 => h(
                "Each end-of-day closing, newest first: the cash the app expected, what was counted, and any difference.",
                &[("Closing", "The day that was closed."), ("Expected", "The cash the app expected in the drawer."), ("Counted", "The cash counted in the drawer."), ("Short or over", "Counted less expected. Matched means no difference.")],
                &[("Under each closing", "Who closed it and when, the cash kept for tomorrow, and what was taken home or put in the bank.")],
                &[],
            ),
            _ => h(
                "Every entry in the books, in the order it happened.",
                &[("Entry", "What the entry was for."), what_by[0], what_by[1], ("Amount", "The entry's total.")],
                &[("Under each entry", "The accounts it moved money between: + on the debit side, − on the credit side.")],
                &[],
            ),
        },
        _ if spec.act_view == 1 => h(
            "Each person's work in the period, to see who gives what discounts, asks for what approvals, and takes what off a bill before finishing it.",
            &[
                ("Person", "Everyone who uses the app, the owner first. Someone switched off is listed only when they did something in the period."),
                ("Bills", "How many bills they made, and their total."),
                ("Discounts typed", "The discounts they typed on their bills, and their share of the price before them. Sales and price lists the owner set are not counted."),
                ("Taken off bills", "Lines deleted, or pieces lowered, on a bill before it was finished, and their price. Clearing or holding a whole bill is not counted."),
                ("Approvals", "Owner approvals on their bills (a low price, selling without stock, dues over a limit, a bigger discount), and approvals the person gave."),
            ],
            &[("Look at this", "Their discounts are at least twice the others' and 2% or more, over three or more bills; or they took three or more lines off, at least twice as often a bill as the others. Not proof of anything: ask what happened.")],
            &[],
        ),
        _ => h(
            "Everything important done in the app, newest first: who did it and when. It cannot be edited.",
            &[("What happened", "The action, with when it was done, who did it, and the details under it.")],
            &[("Who and What", "Show one person's actions, or one kind: sign-ins, bills, owner approvals, returns, cancellations, money, stock, people, or the rest.")],
            &[],
        ),
    }
}

/// What the dialog shows for a report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Explained {
    pub title: String,
    pub about: String,
    /// Each column heading shown, then the other notes, with its meaning.
    pub terms: Vec<(String, String)>,
    /// Up to [`MAX_LOOKS`] rows worth a look, most urgent first, each run of rows followed by
    /// what to do about them.
    pub looks: Vec<LookLine>,
    /// How many more were left out of the list, by rule ("And 3 more sold below cost.").
    pub more: String,
    /// When nothing was found: what was checked ("Checked for sales below cost …").
    pub checked: String,
}

/// "a", "a and b", "a, b, and c".
fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// The rows worth a look, most urgent rule first (in row order within a rule), the first
/// [`MAX_LOOKS`] of them with what to do after each run that shares it, and a line counting
/// the rest by rule.
pub fn pick(mut looks: Vec<Look>) -> (Vec<LookLine>, String) {
    looks.sort_by_key(|l| l.rule);
    let rest = looks.split_off(looks.len().min(MAX_LOOKS));
    let mut counts: Vec<(Rule, usize)> = Vec::new();
    for l in &rest {
        match counts.last_mut() {
            Some((r, n)) if *r == l.rule => *n += 1,
            _ => counts.push((l.rule, 1)),
        }
    }
    let parts: Vec<String> = counts.iter().map(|(r, n)| format!("{n} more {}", r.more())).collect();
    let more = if parts.is_empty() { String::new() } else { format!("And {}.", and_list(&parts.iter().map(String::as_str).collect::<Vec<_>>())) };
    let mut lines = Vec::new();
    for (i, l) in looks.iter().enumerate() {
        lines.push(LookLine { text: l.text.clone(), advice: false });
        if looks.get(i + 1).is_none_or(|next| next.advice != l.advice) {
            lines.push(LookLine { text: l.advice.to_string(), advice: true });
        }
    }
    (lines, more)
}

/// The dialog for a report as built: the meaning of each column shown, and the rows worth a
/// look among the rows shown.
pub fn explain(store: &Store, spec: &ReportSpec, view: &ReportView) -> Explained {
    let help = help(spec);
    let heads = [&view.h_title, &view.h_a, &view.h_b, &view.h_d, &view.h_c, &view.h_e];
    let mut terms: Vec<(String, String)> = heads.iter().filter(|x| !x.is_empty()).filter_map(|x| help.columns.iter().find(|(c, _)| *c == x.as_str()).map(|(c, m)| (c.to_string(), m.to_string()))).collect();
    if !terms.is_empty() {
        terms.extend(help.notes.iter().map(|(c, m)| (c.to_string(), m.to_string())));
    }
    // The headline figures over the table, after the columns, unless a column of the same
    // name says it.
    let figures: Vec<(String, String)> = view
        .kpis
        .iter()
        .filter(|k| !terms.iter().any(|(t, _)| t == k.label.as_str()))
        .filter_map(|k| figure_meaning(&k.label).map(|m| (k.label.to_string(), m.to_string())))
        .collect();
    terms.extend(figures);
    let mut looks = view.looks.clone();
    // Stock on hand points to slow stock rather than listing it, as Slow stock does that.
    if spec.report == 4 && spec.stock == 0 && help.checks.contains(&Rule::Slow) {
        let slow = store.slow_stock(retail_store::clock::today(), 90).unwrap_or_default();
        if !slow.is_empty() {
            let value: Paise = slow.iter().map(|i| i.value).sum();
            let have = if slow.len() == 1 { "has" } else { "have" };
            looks.push(Look { rule: Rule::Slow, text: format!("{} worth {} at cost {have} had no sale in 90 days.", fmt::plural(slow.len() as i64, "item", "items"), value.format_inr()), advice: "Stock → Slow stock lists them." });
        }
    }
    let (list, more) = pick(looks);
    let checked = if list.is_empty() && !help.checks.is_empty() && !view.rows.is_empty() {
        format!("Checked for {}.", and_list(&help.checks.iter().map(|r| r.checks()).collect::<Vec<_>>()))
    } else {
        String::new()
    };
    Explained { title: report_title(spec, view), about: help.about.to_string(), terms, looks: list, more, checked }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::{P_YEAR, build_report, period_range};
    use retail_store::setup::CompanySetup;

    fn rs(r: i64) -> Paise {
        Paise::from_rupees(r)
    }

    /// Only brand Biba.
    fn biba() -> Vec<crate::admin::Kept> {
        vec![crate::admin::Kept { cut: ItemCut::Brand, key: "p:biba".into(), name: "Biba".into() }]
    }

    /// Every report and switch the Reports screen has.
    fn every_report() -> Vec<ReportSpec> {
        let (from, to, label) = period_range(P_YEAR, retail_store::clock::today(), time::Month::April);
        let base = ReportSpec::new(0, from, to, &label, "This financial year");
        let mut out = Vec::new();
        let mut add = |f: &dyn Fn(&mut ReportSpec)| {
            let mut s = base.clone();
            f(&mut s);
            out.push(s);
        };
        for i in 0..4 {
            add(&|s| s.sales = i);
        }
        for i in 0..3 {
            add(&|s| {
                s.sales = S_CUSTOMERS;
                s.cust = i;
            });
        }
        for i in 1..7 {
            add(&|s| {
                s.sales = S_RETURNS;
                s.ret = i;
            });
        }
        add(&|s| s.span = crate::admin::SPAN_MONTH);
        add(&|s| s.span = crate::admin::SPAN_YEAR);
        // Sales by item and Bought against sold by every other Group by choice, and one
        // brand's items.
        for sales in [S_ITEMS, S_BOUGHT] {
            for cut in 1..ItemCut::ALL.len() as i32 {
                add(&|s| {
                    s.sales = sales;
                    s.cut = cut;
                });
            }
            add(&|s| {
                s.sales = sales;
                s.kept = biba();
            });
        }
        // Discount Watch by reason, cashier, and every product detail, and one brand's items.
        for i in 0..2 + ItemCut::ALL.len() as i32 {
            add(&|s| {
                s.report = 1;
                s.group = i;
            });
        }
        add(&|s| {
            s.report = 1;
            s.group = 2;
            s.kept = biba();
        });
        add(&|s| {
            s.report = 1;
            s.outcomes = true;
        });
        // Highest discounts, by share off, and inside one brand.
        add(&|s| {
            s.report = 1;
            s.tops = true;
        });
        add(&|s| {
            s.report = 1;
            s.tops = true;
            s.pct_sort = true;
        });
        add(&|s| {
            s.report = 1;
            s.tops = true;
            s.kept = biba();
        });
        // Purchases by vendor, every vendor bill, and what you bought by every Group by
        // choice and in one brand.
        for purch in [0, 2] {
            add(&|s| {
                s.report = R_PURCHASES;
                s.purch = purch;
            });
        }
        for cut in 0..ItemCut::ALL.len() as i32 {
            add(&|s| {
                s.report = R_PURCHASES;
                s.purch = 1;
                s.purch_cut = cut;
            });
        }
        add(&|s| {
            s.report = R_PURCHASES;
            s.purch = 1;
            s.kept = biba();
        });
        for i in 0..2 {
            add(&|s| {
                s.report = 2;
                s.gst = i;
            });
        }
        add(&|s| s.report = 3);
        // Stock on hand, value on a date, and slow stock by every Group by choice, and one
        // brand's items; corrections and own use.
        add(&|s| {
            s.report = 4;
            s.stock = 1;
        });
        for stock in [0, 2, 3] {
            for cut in 0..ItemCut::ALL.len() as i32 {
                add(&|s| {
                    s.report = 4;
                    s.stock = stock;
                    s.stock_cut = cut;
                    s.val_cut = cut;
                });
            }
            add(&|s| {
                s.report = 4;
                s.stock = stock;
                s.stock_cut = 0;
                s.val_cut = 0;
                s.kept = biba();
            });
        }
        add(&|s| {
            s.report = 4;
            s.low_only = true;
        });
        add(&|s| s.report = 5);
        add(&|s| s.report = 6);
        for i in 0..4 {
            add(&|s| {
                s.report = 7;
                s.acct = i;
            });
        }
        for i in 0..6 {
            add(&|s| {
                s.report = 8;
                s.book = i;
            });
        }
        // An item by its sizes and by its colours (size curves), and one brand in one size.
        for cut in [ItemCut::Size, ItemCut::Colour] {
            add(&|s| {
                s.report = 0;
                s.sales = crate::admin::S_BOUGHT;
                s.cut = cut.index(&[]);
                s.kept = vec![crate::admin::Kept { cut: ItemCut::Name, key: "p:kurti".into(), name: "Kurti".into() }];
            });
        }
        add(&|s| {
            s.sales = S_ITEMS;
            s.cut = ItemCut::Colour.index(&[]);
            s.kept = [biba(), vec![crate::admin::Kept { cut: ItemCut::Size, key: "p:m".into(), name: "M".into() }]].concat();
        });
        // Books → Expenses opened to one head.
        add(&|s| {
            s.report = 8;
            s.book = 3;
            s.within = "Rent".into();
        });
        add(&|s| s.report = 9);
        out
    }

    #[test]
    fn every_column_on_every_report_is_explained() {
        let mut s = Store::open_in_memory().unwrap();
        s.create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        let specs = every_report();
        // 12 fewer since section and category left the six Group by menus (2026-11-21); 6 more
        // with Sub-item on them (2026-11-24); 1 more for a mix of details (2026-11-27); 16 more
        // for Highest discounts and Purchases (2026-12-03).
        assert_eq!(specs.len(), 120, "every report and switch, with each month and each year, the three customer reports, the six returns reports, how discounts turned out, every Group by choice, one brand's items, a brand in one size, Only items running low, and one expense head");
        for spec in specs {
            let view = build_report(&s, &spec);
            let help = help(&spec);
            // In the screen's order.
            let heads: Vec<&str> = [&view.h_title, &view.h_a, &view.h_b, &view.h_d, &view.h_c, &view.h_e].into_iter().map(|h| h.as_str()).filter(|h| !h.is_empty()).collect();
            let defined: Vec<&str> = help.columns.iter().map(|(c, _)| *c).collect();
            let what = format!("{}/{} {}", spec.report, spec.sales.max(spec.group).max(spec.gst).max(spec.stock).max(spec.acct).max(spec.book), report_title(&spec, &view));
            assert_eq!(heads, defined, "{what}: a meaning for each column heading, in order, and none for columns it does not have");
            assert!(!help.about.is_empty() && help.columns.iter().chain(&help.notes).all(|(c, m)| !c.is_empty() && m.ends_with('.')), "{what}: says what it is for, in sentences");
            assert!(view.looks.iter().all(|l| help.checks.contains(&l.rule)), "{what}: only finds what it says it checks");
            assert!(view.kpis.iter().all(|k| figure_meaning(&k.label).is_some()), "{what}: a meaning for each headline figure");
            let ex = explain(&s, &spec, &view);
            let figures = view.kpis.iter().filter(|k| !heads.contains(&k.label.as_str())).count();
            assert_eq!(ex.terms.len(), heads.len() + help.notes.len() + figures, "{what}: the dialog lists every headline figure, column, and note");
            assert!(ex.looks.is_empty() && ex.more.is_empty(), "{what}: an empty shop has nothing to look at");
        }
    }

    #[test]
    fn items_sold_below_cost_or_with_no_cost() {
        let kurti = ItemSales { id: 7, key: "p:7".into(), name: "Cotton kurti".into(), detail: "M, Teal".into(), brand: "Biba".into(), items: 1, sold: Qty::units(2), sales: rs(1_000), cost: rs(1_200), ..Default::default() };
        let look = item_sale(&kurti).unwrap();
        assert_eq!(look.rule, Rule::BelowCost);
        assert_eq!(look.text, "Cotton kurti (Biba), M, Teal: sold for ₹1,000.00 before GST, but cost the shop ₹1,200.00 (₹200.00 below cost).");
        assert_eq!(item_sale(&ItemSales { cost: rs(1_000), ..kurti.clone() }), None, "at cost is not below cost");
        assert_eq!(item_sale(&ItemSales { cost: Paise::ZERO, ..kurti.clone() }).map(|l| l.rule), Some(Rule::NoCost));
        // Stitching has no cost of goods.
        assert_eq!(item_sale(&ItemSales { id: 0, key: retail_store::cuts::SERVICES.into(), name: "Blouse stitching".into(), cost: Paise::ZERO, ..kurti.clone() }), None);
        // A group of items with no cost is worth a look.
        assert!(item_sale(&ItemSales { id: 0, key: "p:biba".into(), name: "Biba".into(), brand: String::new(), detail: String::new(), cost: Paise::ZERO, ..kurti.clone() }).is_some_and(|l| l.rule == Rule::NoCost && l.text.starts_with("Biba: sold with no cost")));
        // Everything returned: nothing sold, nothing to say.
        assert_eq!(item_sale(&ItemSales { sales: Paise::ZERO, cost: Paise::ZERO, ..kurti }), None);
        let day = DaySales { date: "2026-11-02".into(), bills: 3, discount: rs(900), tax: rs(50), total: rs(1_050), taxable: rs(1_000), cost: rs(1_100), ..Default::default() };
        assert!(day_sale(&day).is_some_and(|l| l.rule == Rule::BelowCost && l.text.starts_with("02 Nov 2026: sales before GST were ₹1,000.00")));
        assert_eq!(day_sale(&DaySales { cost: rs(1_000), ..day }), None);
    }

    #[test]
    fn discounts_over_a_fifth_of_the_listed_price() {
        let row = |discount: i64, taxable: i64, cost: i64| DiscountRow { label: "Festival offer".into(), bills: 4, gross: rs(10_000), discount: rs(discount), taxable: rs(taxable), cost: rs(cost), ..Default::default() };
        assert!(discount_row(&row(2_000, 7_600, 5_000)).is_empty(), "exactly 20% is not over 20%");
        let big = discount_row(&row(2_001, 7_600, 5_000));
        assert_eq!(big.iter().map(|l| l.rule).collect::<Vec<_>>(), [Rule::BigDiscount]);
        assert_eq!(big[0].text, "Festival offer: 20.01% off the listed price (₹2,001.00 off ₹10,000.00 on 4 bills).");
        let both = discount_row(&row(5_000, 4_700, 5_000));
        assert_eq!(both.iter().map(|l| l.rule).collect::<Vec<_>>(), [Rule::BigDiscount, Rule::BelowCost]);
        assert!(both[1].text.contains("₹300.00 less than they cost"));
        // Stitching and services carry no cost of goods; that is not a loss.
        assert!(discount_row(&DiscountRow { label: "Stitching and services".into(), ..row(0, 900, 0) }).is_empty());
        // By each size and colour, the row is named with its brand, size, and colour.
        let kurti = DiscountRow { label: "Cotton kurti".into(), brand: "Biba".into(), detail: "M Teal".into(), ..row(2_500, 7_000, 5_000) };
        assert!(discount_row(&kurti)[0].text.starts_with("Cotton kurti (Biba), M Teal: 25% off"));
    }

    #[test]
    fn stock_below_zero_or_with_no_cost() {
        let below = stock_row("Silk saree, Red", Qty::units(-2), rs(-3_000), false).unwrap();
        assert_eq!(below.rule, Rule::BelowZero);
        assert_eq!(below.text, "Silk saree, Red: -2 in stock, below zero.");
        let fabric = stock_row("Cotton fabric, White", Qty(2_500), Paise::ZERO, true).unwrap();
        assert_eq!(fabric.rule, Rule::NoCost);
        assert!(fabric.text.starts_with("Cotton fabric, White: 2.5 m in stock with no cost"));
        assert_eq!(stock_row("Kurti", Qty::units(3), rs(1_500), false), None);
        assert_eq!(stock_row("Kurti", Qty::ZERO, Paise::ZERO, false), None, "sold out is not missing a cost");
    }

    #[test]
    fn dues_over_ninety_days() {
        let mut r = AgeingRow { party_id: 1, name: "Lakshmi Rao".into(), phone: "9876543210".into(), total: rs(2_500), buckets: [rs(500), Paise::ZERO, rs(2_000), Paise::ZERO], oldest: "2026-08-25".into(), oldest_days: 86 };
        assert_eq!(dues(&r, false), None, "61–90 days is not over 90");
        r.buckets = [rs(500), Paise::ZERO, Paise::ZERO, rs(2_000)];
        r.oldest_days = 91;
        let look = dues(&r, false).unwrap();
        assert_eq!(look.rule, Rule::OldDues);
        assert_eq!((look.text.as_str(), look.advice), ("Lakshmi Rao: ₹2,000.00 unpaid for over 90 days (oldest bill 25 Aug 2026, 91 days ago).", "Remind them, or call."));
        assert!(dues(&r, true).is_some_and(|l| l.text.contains("of what the shop owes them is over 90 days old")));
    }

    #[test]
    fn cash_going_below_zero_once_each_time() {
        let line = |date: &str, narration: &str, balance: i64| BookLine { date: date.into(), doc_type: "expense".into(), narration: narration.into(), money_in: Paise::ZERO, money_out: Paise::ZERO, balance: rs(balance) };
        let lines = [line("2026-11-01", "Rent", 200), line("2026-11-02", "Electricity", -300), line("2026-11-02", "Tea", -350), line("2026-11-03", "Bill", 100), line("2026-11-04", "", -50)];
        let looks = balances(rs(500), &lines, false);
        assert_eq!(looks.len(), 2, "each time it goes below zero, not every line while it stays there");
        assert_eq!(looks[0].text, "02 Nov 2026: the balance went to −₹300.00 after \"Electricity\".");
        assert!(looks[0].advice.starts_with("Cash cannot go below zero"));
        assert_eq!(looks[1].text, "04 Nov 2026: the balance went to −₹50.00 after an entry.");
        assert!(balances(rs(-10), &lines[..1], true).is_empty(), "already below zero at the start: the start is not an entry");
        assert!(balances(rs(500), &lines[1..2], true)[0].advice.contains("overdraft"));
    }

    #[test]
    fn five_at_most_most_urgent_first_and_the_rest_counted() {
        let advice = |rule: Rule| match rule {
            Rule::BelowZero => "Count it.",
            Rule::BelowCost => "Check prices.",
            _ => "Check.",
        };
        let look = |rule: Rule, n: usize| Look { rule, text: format!("{rule:?} {n}"), advice: advice(rule) };
        let mut all: Vec<Look> = (0..4).map(|n| look(Rule::BigDiscount, n)).collect();
        all.extend((0..3).map(|n| look(Rule::BelowCost, n)));
        all.push(look(Rule::BelowZero, 0));
        let (list, more) = pick(all);
        let shown: Vec<(&str, bool)> = list.iter().map(|l| (l.text.as_str(), l.advice)).collect();
        assert_eq!(
            shown,
            [("BelowZero 0", false), ("Count it.", true), ("BelowCost 0", false), ("BelowCost 1", false), ("BelowCost 2", false), ("Check prices.", true), ("BigDiscount 0", false), ("Check.", true)],
            "most urgent first, each run of rows followed once by what to do"
        );
        assert_eq!(more, "And 3 more with discounts over 20%.");
        let (list, more) = pick((0..8).map(|n| look(Rule::NoCost, n)).chain([look(Rule::OldDues, 0)]).collect());
        assert_eq!((list.iter().filter(|l| !l.advice).count(), more.as_str()), (5, "And 3 more with no cost and 1 more with dues over 90 days old."));
        assert_eq!(pick(vec![look(Rule::Slow, 0)]).0.len(), 2, "one row and its advice");
        assert_eq!(and_list(&["a", "b", "c"]), "a, b, and c");
    }
}
