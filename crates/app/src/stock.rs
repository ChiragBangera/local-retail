//! Add stock: vendor bill drafts and owner posting (PRD §9).

use std::cell::RefCell;
use std::rc::Rc;

use slint::SharedString;

use retail_domain::accounting::PaymentMode;
use retail_domain::gst::{SupplyKind, purchase_rate_bps};
use retail_domain::purchase::{BillDiscount, PurchaseLineInput, compute_purchase};
use retail_domain::tags::{MAX_CODE, looks_scanned, tidy_scan};
use retail_domain::pricing::mrp_after;
use retail_domain::{Paise, Qty};
use retail_store::catalog::VariantInfo;
use retail_store::clock::{display_date, fmt_date, parse_date, today};
use retail_store::parties::{Vendor, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::setup::{STATES, User};
use slint::{ComponentHandle, Model, VecModel};

use crate::ctx::go;
use crate::{ItemFound, PurchaseRow, SearchRow, Shared, SizePick, Stock, StockLine, fmt};

#[derive(Clone, Default)]
struct Line {
    variant_id: i64,
    name: String,
    detail: String,
    qty: String,
    rate: String,
    discount: String,
    gst: String,
    /// The GST was typed over by hand, so it no longer follows the cost price.
    gst_typed: bool,
    /// A new selling price to set when the bill goes into stock; empty keeps the price.
    sell: String,
    /// The vendor's own code for the item, as on their bill.
    code: String,
    /// The item's selling price now, shown until a new one is typed.
    price_now: Paise,
    /// Its MRP now, which a new selling price moves (PRD §9.3a).
    mrp_now: Paise,
    /// The item the size is of, so an item's sizes stay together on the bill.
    product_id: i64,
    /// The pieces of the size in the shop now, which keep their price when it changes (PRD §28).
    in_shop: Qty,
    /// The size's pieces at each of its prices, "3 at ₹949 · 6 at ₹1,049"; "" for one price.
    split: String,
    /// How the pieces are tagged, chosen on purpose on each line (the owner, 2026-11-29).
    tagging: Tagging,
    /// The one barcode or QR code on all the pieces (`Tagging::OneCode`).
    one: String,
    /// Each piece's code, by slot (`Tagging::EachCode`, PRD §7.3a); "" for a slot not scanned.
    codes: Vec<String>,
}

/// How a line's pieces are tagged: the shop's own tag, or the maker's barcode or QR code, one
/// for them all or one each. Nothing is chosen at first, so no code is forgotten.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tagging {
    #[default]
    Unchosen,
    Ours,
    OneCode,
    EachCode,
}

impl Tagging {
    /// The choice on screen: none, our tag, one code, a code on each.
    fn index(self) -> i32 {
        match self {
            Tagging::Unchosen => -1,
            Tagging::Ours => 0,
            Tagging::OneCode => 1,
            Tagging::EachCode => 2,
        }
    }

    fn from_index(i: &str) -> Tagging {
        match i {
            "0" => Tagging::Ours,
            "1" => Tagging::OneCode,
            "2" => Tagging::EachCode,
            _ => Tagging::Unchosen,
        }
    }

    /// Whether the pieces carry the maker's code, so no shop tag is lined up.
    fn theirs(self) -> bool {
        matches!(self, Tagging::OneCode | Tagging::EachCode)
    }
}

impl Line {
    /// How many pieces the line has, for its barcode slots: the whole quantity, 0 if not one.
    fn pieces(&self) -> usize {
        Qty::parse(&self.qty).ok().filter(|q| q.is_whole() && q.is_positive()).map(|q| (q.0 / 1000) as usize).unwrap_or(0)
    }

    fn scanned(&self) -> usize {
        self.codes.iter().filter(|c| !c.trim().is_empty()).count()
    }

    /// How many slots the line shows: one per piece, more only while extra ones hold codes.
    fn slot_count(&self) -> usize {
        self.pieces().max(trimmed_codes(&self.codes).len())
    }

    /// "3 of 5": barcodes scanned of the pieces.
    fn slots_text(&self) -> String {
        format!("{} of {}", self.scanned(), self.slot_count())
    }

    /// The codes the bill keeps for the line: the one code, once for each piece, or the slots.
    fn barcodes(&self) -> Vec<String> {
        match self.tagging {
            Tagging::EachCode => trimmed_codes(&self.codes),
            Tagging::OneCode if !self.one.trim().is_empty() => vec![self.one.trim().to_string(); self.pieces().max(1)],
            _ => Vec::new(),
        }
    }

    /// Puts a saved draft's codes back on a line with the maker's code: the same one on every
    /// piece (or none yet) reads as one code, anything else as a code on each. Call after the
    /// quantity is set.
    fn take_barcodes(&mut self, saved: Vec<String>) {
        let first = saved.first().map(|c| c.trim().to_string()).unwrap_or_default();
        let one_for_all = saved.is_empty() || (!first.is_empty() && saved.len() == self.pieces().max(1) && saved.iter().all(|c| c.trim() == first));
        if one_for_all {
            self.tagging = Tagging::OneCode;
            self.one = first;
        } else {
            self.tagging = Tagging::EachCode;
            self.codes = saved;
        }
    }

    /// What line `n` still needs before it goes into stock: a choice of tags, and their code
    /// or codes when chosen (the owner, 2026-11-29: "he might miss it").
    fn tag_wanted(&self, n: usize) -> Option<String> {
        let name = &self.name;
        match self.tagging {
            Tagging::Unchosen => Some(format!("Line {n}: choose how {name} is tagged: our tag, or their barcode or QR code.")),
            Tagging::Ours => None,
            Tagging::OneCode => self.one.trim().is_empty().then(|| format!("Line {n}: scan the barcode or QR code on {name}.")),
            Tagging::EachCode => {
                let pieces = self.pieces().max(1);
                let scanned = self.scanned();
                (scanned < pieces).then(|| format!("Line {n}: scan the code on each piece of {name} ({scanned} of {pieces} so far)."))
            }
        }
    }

    /// A maker's code scanned in the bill's search: the line's one code, or its next empty
    /// slot. A second, different one means each piece has its own: the pieces before it keep
    /// the first.
    fn take_scanned(&mut self, code: &str) {
        match self.tagging {
            Tagging::Ours => return,
            Tagging::Unchosen | Tagging::OneCode if self.one.is_empty() || self.one == code => {
                self.tagging = Tagging::OneCode;
                self.one = code.to_string();
                return;
            }
            Tagging::Unchosen | Tagging::OneCode => {
                self.tagging = Tagging::EachCode;
                self.codes = vec![std::mem::take(&mut self.one); self.pieces().saturating_sub(1).max(1)];
            }
            Tagging::EachCode => {}
        }
        let pieces = self.pieces();
        if self.codes.len() < pieces {
            self.codes.resize(pieces, String::new());
        }
        match self.codes.iter().position(|x| x.trim().is_empty()) {
            Some(k) => self.codes[k] = code.to_string(),
            None => self.codes.push(code.to_string()),
        }
    }
}

/// Whether a scanned code is a maker's barcode rather than the shop's own code for the size
/// (its item code, or the shop's 13-digit codes starting with 2).
fn is_makers_code(sku: &str, code: &str) -> bool {
    !code.eq_ignore_ascii_case(sku) && !(code.len() == 13 && code.starts_with('2') && code.chars().all(|c| c.is_ascii_digit()))
}

#[derive(Default)]
struct Editor {
    bill_id: Option<i64>,
    vendors: Vec<Vendor>,
    lines: Vec<Line>,
    model: Rc<VecModel<StockLine>>,
}

type Ed = Rc<RefCell<Editor>>;

thread_local! {
    /// The vendor bill on screen, so Add product opened from it can put new items on it.
    static EDITOR: RefCell<Option<Ed>> = const { RefCell::new(None) };
    /// The items in the vendor bill's list of items found, each with its sizes and colours found.
    static FOUND: RefCell<Vec<Vec<VariantInfo>>> = const { RefCell::new(Vec::new()) };
    /// The sizes and colours in Which sizes, in its order.
    static PICKS: RefCell<Vec<VariantInfo>> = const { RefCell::new(Vec::new()) };
}

/// How many sizes and colours the vendor bill's search reads at most. A list that reaches it
/// says so and leaves out its last item, whose sizes may be cut short.
const FOUND_MAX: i64 = 1000;

/// Puts one size and colour on the vendor bill: a new line, or one more piece on its line.
fn put_on(c: &Shared, e: &Ed, vid: i64) {
    let existing = e.borrow().lines.iter().position(|l| l.variant_id == vid);
    match existing {
        Some(i) => {
            let mut ed = e.borrow_mut();
            let q = Qty::parse(&ed.lines[i].qty).unwrap_or(Qty::ZERO) + Qty::ONE;
            ed.lines[i].qty = q.to_string();
        }
        None => {
            let l = new_line(c, &e.borrow(), vid);
            if let Some(l) = l {
                // A size of an item already on the bill goes after its other sizes, so the
                // item's sizes stay together under their total (the user, 2026-12-06).
                let mut ed = e.borrow_mut();
                let at = ed.lines.iter().rposition(|x| x.product_id == l.product_id).map_or(ed.lines.len(), |i| i + 1);
                ed.lines.insert(at, l);
            }
        }
    }
}

/// Empties the search box and its list of items found.
fn clear_found(c: &Shared) {
    let ui = c.ui();
    let s = ui.global::<Stock>();
    s.set_search("".into());
    s.set_results(fmt::model(vec![]));
    s.set_not_found("".into());
    FOUND.with(|f| f.borrow_mut().clear());
}

/// Puts one size and colour on the vendor bill, from a scan or the list of items found.
fn add_line(c: &Shared, e: &Ed, vid: i64) {
    put_on(c, e, vid);
    clear_found(c);
    recompute(c, e, true);
}

/// An item in the list of items found, chosen: one size goes on the bill at once, several
/// open Which sizes.
fn pick_item(c: &Shared, e: &Ed, i: i32) {
    let Some(g) = FOUND.with(|f| f.borrow().get(i.max(0) as usize).cloned()) else { return };
    match g.as_slice() {
        [] => {}
        [one] => add_line(c, e, one.variant_id),
        _ => open_sizes(c, e, g),
    }
}

/// The words for an item found: the vendor's code it was found by, then its size, colour,
/// and SKU; or for an item with several, how many and which.
fn found_row(g: &[VariantInfo], their_code: Option<&str>) -> ItemFound {
    let first = &g[0];
    let stock = g.iter().fold(Qty::ZERO, |a, v| a + v.on_hand);
    let detail = if let [v] = g {
        let price = match (v.older(), v.other_prices) {
            (true, _) => format!("Older price {}", v.price.format_inr_short()),
            (false, true) => v.price.format_inr_short(),
            _ => String::new(),
        };
        [their_code.map(|c| format!("Their code {c}")).unwrap_or_default(), v.size.clone(), v.color.clone(), price, v.sku.clone()]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        let sizes = distinct(g.iter().map(|v| v.size.as_str()));
        let colours = distinct(g.iter().map(|v| v.color.as_str()));
        let list = |kind: &str, xs: &[&str]| {
            let shown: Vec<&str> = xs.iter().take(8).copied().collect();
            format!("{} {kind}{}: {}{}", xs.len(), if xs.len() == 1 { "" } else { "s" }, shown.join(", "), if xs.len() > 8 { ", …" } else { "" })
        };
        let all = match (sizes.len(), colours.len()) {
            (0, _) => list("colour", &colours),
            (_, 0 | 1) => list("size", &sizes),
            (_, k) => format!("{} · {k} colours", list("size", &sizes)),
        };
        // A size at two prices says how many pieces are at each (PRD §28), chosen in Which
        // sizes: "M: 3 at ₹949, 6 at ₹1,049".
        let mut split: Vec<String> = Vec::new();
        for v in g.iter().filter(|v| v.older()) {
            let colour = if colours.len() > 1 || v.size.trim().is_empty() { v.color.as_str() } else { "" };
            let label = [v.size.as_str(), colour].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" ");
            if split.iter().any(|x| x.starts_with(&format!("{label}:"))) {
                continue;
            }
            let mut same: Vec<&VariantInfo> = g.iter().filter(|w| w.size == v.size && w.color == v.color).collect();
            same.sort_by_key(|w| (!w.older(), w.variant_id));
            split.push(format!("{label}: {}", same.iter().map(|w| format!("{} at {}", w.on_hand, w.price.format_inr_short())).collect::<Vec<_>>().join(", ")));
        }
        if split.is_empty() { all } else { format!("{all} · {}", split.join(" · ")) }
    };
    ItemFound { name: first.product_name.clone().into(), detail: detail.into(), stock: stock.to_string().into(), sizes: g.len() as i32 }
}

/// The values that are not empty, each once, in the order they come.
fn distinct<'a>(xs: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for x in xs {
        if !x.trim().is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(x)) {
            out.push(x);
        }
    }
    out
}

/// Which sizes: the item's sizes and colours found, none ticked; those on the bill already
/// say so, and the keyboard starts on the first that is not.
fn open_sizes(c: &Shared, e: &Ed, g: Vec<VariantInfo>) {
    let on_bill: Vec<i64> = e.borrow().lines.iter().map(|l| l.variant_id).collect();
    let has_sizes = g.iter().any(|v| !v.size.trim().is_empty());
    let colours = distinct(g.iter().map(|v| v.color.as_str())).len();
    let title = match (has_sizes, colours > 1) {
        (false, _) => "Which colours are on their bill?",
        (true, true) => "Which sizes and colours are on their bill?",
        (true, false) => "Which sizes are on their bill?",
    };
    let rows: Vec<SizePick> = g
        .iter()
        .map(|v| {
            let mut name: Vec<&str> = Vec::new();
            if !v.size.trim().is_empty() {
                name.push(&v.size);
            }
            if (colours > 1 || !has_sizes) && !v.color.trim().is_empty() {
                name.push(&v.color);
            }
            let mut name = if name.is_empty() { v.sku.clone() } else { name.join(" · ") };
            // A size with pieces at two prices is two choices, each with its price (PRD §28):
            // pieces that still come at the old price go on the older row.
            if v.other_prices {
                name = format!("{name} · {}", v.price.format_inr_short());
            }
            let detail = if v.older() { "Older price · sells until gone".to_string() } else { v.sku.clone() };
            SizePick {
                size: name.into(),
                detail: detail.into(),
                stock: v.on_hand.to_string().into(),
                on_bill: on_bill.contains(&v.variant_id),
                ticked: false,
            }
        })
        .collect();
    let new = g.iter().filter(|v| !on_bill.contains(&v.variant_id)).count();
    let first_new = g.iter().position(|v| !on_bill.contains(&v.variant_id)).unwrap_or(0);
    let ui = c.ui();
    let s = ui.global::<Stock>();
    s.set_sz_title(title.into());
    s.set_sz_item(g[0].product_name.clone().into());
    s.set_sz_rows(fmt::model(rows));
    s.set_sz_index(first_new as i32);
    s.set_sz_ticked(0);
    s.set_sz_new(new as i32);
    PICKS.with(|p| *p.borrow_mut() = g);
    s.set_sz_open(true);
}

/// Puts the sizes ticked in Which sizes on the bill (the one ↑ ↓ are on when none is
/// ticked), or every one not on it yet; then the keyboard goes to the first one's quantity.
fn add_sizes(c: &Shared, e: &Ed, all: bool) {
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let rows: Vec<SizePick> = s.get_sz_rows().iter().collect();
    let picks = PICKS.with(|p| p.borrow().clone());
    let mut chosen: Vec<i64> = picks
        .iter()
        .zip(&rows)
        .filter(|(_, r)| if all { !r.on_bill } else { r.ticked })
        .map(|(v, _)| v.variant_id)
        .collect();
    if chosen.is_empty() && !all {
        chosen.extend(picks.get(s.get_sz_index().max(0) as usize).map(|v| v.variant_id));
    }
    if chosen.is_empty() {
        return;
    }
    for &vid in &chosen {
        put_on(c, e, vid);
    }
    s.set_sz_open(false);
    PICKS.with(|p| p.borrow_mut().clear());
    clear_found(c);
    let line = e.borrow().lines.iter().position(|l| l.variant_id == chosen[0]);
    s.set_focus_qty(line.map_or(-1, |i| i as i32));
    recompute(c, e, true);
    if let Some(i) = line {
        show_line(c, i);
    }
}

/// Brings a line just drawn into view whole, with the rows under it, once they are laid out
/// (its quantity took the keyboard as it was drawn).
pub fn show_line(ctx: &Shared, i: usize) {
    let c = ctx.clone();
    slint::Timer::single_shot(std::time::Duration::from_millis(60), move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_show_line(-1);
        s.set_show_line(i as i32);
    });
}

/// Opens Add product for an item not on the shop's products yet, from the vendor bill on
/// screen (B2): a scanned code goes on its first size and colour, and saving comes back to
/// the bill with the lines added. Everything typed on the bill stays as it was.
pub fn open_new_item(ctx: &Shared, code: &str) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let vendor = EDITOR.with(|e| {
        let e = e.borrow();
        let ed = e.as_ref()?.borrow();
        let i = s.get_vendor_index();
        if i < 0 { None } else { ed.vendors.get(i as usize).map(|v| v.name.clone()) }
    });
    // Only a scanned tag, barcode, or QR code is kept, not words typed to search.
    let code = &*tidy_scan(code);
    let scanned = looks_scanned(code) || (code.chars().count() >= 4 && !code.contains(' ') && code.chars().any(|c| c.is_ascii_digit()));
    *ctx.pending_barcode.borrow_mut() = scanned.then(|| code.to_string());
    s.set_not_found("".into());
    s.set_search("".into());
    s.set_results(fmt::model(vec![]));
    let p = ui.global::<crate::Products>();
    p.set_on_shelf(false);
    p.set_for_bill(true);
    p.set_for_bill_vendor(vendor.unwrap_or_default().into());
    go(ctx, "product-new");
}

/// Puts a just-made product's sizes and colours on the vendor bill on screen, each with how
/// many came and the vendor's rate, and goes back to it. A barcode scanned on the bill that
/// led here is the first size's pieces': its line has no shop tag and that barcode.
pub fn add_new_lines(ctx: &Shared, lines: &[(i64, Qty, Paise)], scanned: Option<String>) {
    let Some(ed) = EDITOR.with(|e| e.borrow().clone()) else { return };
    for &(vid, qty, rate) in lines {
        let existing = ed.borrow().lines.iter().position(|l| l.variant_id == vid);
        match existing {
            Some(i) => {
                let mut e = ed.borrow_mut();
                let q = Qty::parse(&e.lines[i].qty).unwrap_or(Qty::ZERO) + qty;
                e.lines[i].qty = q.to_string();
                set_rate(ctx, &mut e.lines[i], &rate.to_plain());
            }
            None => {
                let made = new_line(ctx, &ed.borrow(), vid);
                if let Some(mut l) = made {
                    l.qty = qty.to_string();
                    l.rate = rate.to_plain();
                    // The GST slab can depend on the rate (garments up to ₹2,500 a piece).
                    l.gst = gst_for(ctx, vid, rate);
                    ed.borrow_mut().lines.push(l);
                }
            }
        }
    }
    if let Some(code) = scanned
        && let Some(&(vid, ..)) = lines.first()
        && let Some(l) = ed.borrow_mut().lines.iter_mut().find(|l| l.variant_id == vid)
    {
        l.tagging = Tagging::OneCode;
        l.one = tidy_scan(&code);
    }
    recompute(ctx, &ed, true);
    go(ctx, "stock-new");
}

fn pct_to_bps(s: &str) -> Result<i64, String> {
    if s.trim().is_empty() {
        return Ok(0);
    }
    Paise::parse(s.trim().trim_end_matches('%')).map(|p| p.0).map_err(|_| format!("'{s}' is not a percentage"))
}

/// The discount on the whole bill as typed (the user, 2026-12-06): "2%" is a percentage,
/// "500" or "₹500" rupees; empty or zero is none. It comes off the value before GST.
fn bill_discount(text: &str) -> Result<BillDiscount, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(BillDiscount::None);
    }
    let bad = || format!("Discount on the whole bill: '{t}' is not an amount or a percentage, like 500 or 2%");
    if let Some(p) = t.strip_suffix('%') {
        let bps = Paise::parse(p.trim()).map_err(|_| bad())?.0;
        return Ok(if bps == 0 { BillDiscount::None } else { BillDiscount::Percent(bps) });
    }
    let amount = Paise::parse(t.trim_start_matches('₹').trim()).map_err(|_| bad())?;
    Ok(if amount.is_zero() { BillDiscount::None } else { BillDiscount::Amount(amount) })
}

/// A kept discount on the whole bill as it is typed back: "2%" or "500".
fn bill_discount_text(d: BillDiscount) -> String {
    match d {
        BillDiscount::None => String::new(),
        BillDiscount::Percent(bps) => format!("{}%", Paise(bps).to_plain().trim_end_matches(".00")),
        BillDiscount::Amount(a) => a.to_plain().trim_end_matches(".00").to_string(),
    }
}

/// The part of each line's value left after the discount on the whole bill, as a fraction
/// (left, before), for the line's own cost and margin; 1/1 when there is none or the bill
/// does not add up yet.
type Keep = (i64, i64);
const ALL: Keep = (1, 1);

fn keeps(result: &Result<(Vec<retail_domain::purchase::PurchaseLineResult>, retail_domain::purchase::PurchaseTotals), String>, n: usize) -> Vec<Keep> {
    match result {
        Ok((lines, _)) => lines.iter().map(|l| if l.bill_share.is_zero() || (l.gross - l.discount).0 <= 0 { ALL } else { (l.taxable.0, (l.gross - l.discount).0) }).collect(),
        Err(_) => vec![ALL; n],
    }
}

/// A cost price less the line's part of the discount on the whole bill.
fn kept_rate(rate: Paise, keep: Keep) -> Paise {
    if keep == ALL { rate } else { Paise(retail_domain::money::div_round(rate.0 as i128 * keep.0 as i128, keep.1 as i128)) }
}

fn inputs(lines: &[Line]) -> Result<Vec<PurchaseLineInput>, String> {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let qty = Qty::parse(&l.qty).map_err(|e| format!("Line {}: {e}", i + 1))?;
            if l.rate.trim().is_empty() {
                return Err(format!("Line {}: type the cost price before GST, as on their bill", i + 1));
            }
            let rate = Paise::parse(&l.rate).map_err(|e| format!("Line {}: cost price – {e}", i + 1))?;
            Ok(PurchaseLineInput { qty, rate, discount_bps: pct_to_bps(&l.discount)?, gst_rate_bps: pct_to_bps(&l.gst)? })
        })
        .collect()
}

fn supply(ctx: &Shared, ed: &Editor, vendor_index: i32) -> SupplyKind {
    let company_state = ctx.store.borrow().company().map(|c| c.state_code).unwrap_or_default();
    let vendor_state = ed.vendors.get(vendor_index.max(0) as usize).map(|v| v.state_code.clone());
    SupplyKind::between(&company_state, vendor_state.as_deref())
}

/// A line's selling price typed, as paise: zero when empty (keep the price).
fn sell_price(l: &Line) -> Result<Paise, String> {
    if l.sell.trim().is_empty() { Ok(Paise::ZERO) } else { Paise::parse(&l.sell).map_err(|e| format!("selling price – {e}")) }
}

/// What a line earns at its selling price, for the owner: "25% margin", or the safe price
/// it is below (PRD §9.3a). Empty while the rate or the price is not a number yet.
fn margin_text(ctx: &Shared, l: &Line, keep: Keep) -> (String, bool) {
    let (Ok(rate), Ok(sell)) = (Paise::parse(&l.rate), sell_price(l)) else { return (String::new(), false) };
    let rate = kept_rate(rate, keep);
    let discount = pct_to_bps(&l.discount).unwrap_or(0);
    let gst = pct_to_bps(&l.gst).unwrap_or(0);
    match ctx.store.borrow().bill_line_margin(l.variant_id, rate, discount, gst, sell) {
        // The safe price in whole rupees, rounded up so it is safe.
        Ok(m) if m.below_safe => (format!("Below safe {}", fmt::money_short(Paise((m.safe_price.0 + 99).div_euclid(100) * 100))), true),
        Ok(m) => (m.margin_bps.map(|b| format!("{}% margin", (b + 50).div_euclid(100))).unwrap_or_default(), false),
        Err(_) => (String::new(), false),
    }
}

/// "Our cost ₹273" under the cost price: what one piece costs the shop, less their discount
/// and with the GST it cannot claim back (the owner, 2026-11-29: 260 on the bill, 273 ours).
/// Empty when it is the price typed, as for a shop that claims the GST and has no discount.
/// The line's part of a discount on the whole bill is off it too. With it, for the Our cost
/// column (2026-12-13), "₹273": the price typed when it is the same, empty while none is typed.
fn our_cost_texts(ctx: &Shared, l: &Line, keep: Keep) -> (String, String) {
    let Ok(rate) = Paise::parse(&l.rate) else { return (String::new(), String::new()) };
    let discount = pct_to_bps(&l.discount).unwrap_or(0);
    let gst = pct_to_bps(&l.gst).unwrap_or(0);
    match ctx.store.borrow().bill_line_margin(l.variant_id, kept_rate(rate, keep), discount, gst, Paise::ZERO) {
        Ok(m) if m.cost != rate => (format!("Our cost {}", fmt::money_short(m.cost)), fmt::money_short(m.cost).to_string()),
        Ok(_) => (String::new(), fmt::money_short(rate).to_string()),
        Err(_) => (String::new(), String::new()),
    }
}

/// The lines that still need their tags chosen or their codes scanned, or have a code that is
/// on another item, with what to say about each.
fn tags_wanted(ctx: &Shared, ed: &Editor) -> Vec<(usize, String)> {
    ed.lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let problem = barcode_problem(ctx, l);
            let message = if problem.is_empty() { l.tag_wanted(i + 1) } else { Some(format!("Line {}: that code is {}{}.", i + 1, problem[..1].to_lowercase(), &problem[1..])) };
            message.map(|m| (i, m))
        })
        .collect()
}

/// Why the one barcode typed cannot go on this line: it is already on another item.
fn barcode_problem(ctx: &Shared, l: &Line) -> String {
    let code = l.one.trim();
    if l.tagging != Tagging::OneCode || code.is_empty() {
        return String::new();
    }
    match ctx.store.borrow().find_by_code(code).ok().flatten() {
        Some(v) if v.variant_id != l.variant_id => format!("Already on {}", v.display_name()),
        _ => String::new(),
    }
}

/// What a new selling price typed on a line does (the user, 2026-12-06): the MRP moves with
/// it, and pieces of the size already in the shop keep their price, the new ones kept apart
/// (PRD §9.3a, §28). Empty while no new price is typed.
fn price_note(l: &Line) -> String {
    // A size at two prices says how many pieces are at each (the user, 2026-12-06).
    let in_shop = if l.split.is_empty() { String::new() } else { format!("In the shop: {}", l.split) };
    let Ok(sell) = sell_price(l) else { return in_shop };
    if sell.is_zero() || sell == l.price_now {
        return in_shop;
    }
    let mrp = mrp_after(l.price_now, l.mrp_now, sell);
    let short = |p: Paise| p.format_inr_short();
    if !l.split.is_empty() {
        return format!("New pieces at {} (MRP {}), kept apart: in the shop {} stay at their prices until sold", short(sell), short(mrp), l.split);
    }
    if l.in_shop > Qty::ZERO {
        return format!("New pieces at {} (MRP {}), kept apart: the {} in the shop stay at {} until sold", short(sell), short(mrp), l.in_shop, short(l.price_now));
    }
    match () {
        _ if mrp == l.mrp_now => format!("MRP stays {}", short(mrp)),
        _ if mrp == sell => format!("Price and MRP become {}", short(sell)),
        _ => format!("MRP becomes {}", short(mrp)),
    }
}

/// The check's sentence for a line with a new selling price: "Brief · M: the 12 new pieces
/// sell at ₹399 (MRP ₹399) with new tags; the 4 older pieces stay at ₹359 until sold."
fn price_sentence(ctx: &Shared, l: &Line) -> Option<String> {
    let sell = sell_price(l).ok().filter(|p| !p.is_zero() && *p != l.price_now)?;
    let name = ctx.store.borrow().variant(l.variant_id).map(|v| v.display_name()).unwrap_or_else(|_| l.name.clone());
    let mrp = mrp_after(l.price_now, l.mrp_now, sell);
    let short = |p: Paise| p.format_inr_short();
    let mrp_said = if mrp == l.mrp_now && mrp != sell { format!("MRP stays {}", short(mrp)) } else { format!("MRP {}", short(mrp)) };
    if l.in_shop > Qty::ZERO {
        let tags = if l.tagging == Tagging::Ours { " with new tags" } else { "" };
        let qty = Qty::parse(&l.qty).unwrap_or(Qty::ZERO);
        let new = if qty == Qty::ONE { "the new piece sells".to_string() } else { format!("the {qty} new pieces sell") };
        let old = if l.in_shop == Qty::ONE { "the older piece stays".to_string() } else { format!("the {} older pieces stay", l.in_shop) };
        Some(format!("{name}: {new} at {} ({mrp_said}){tags}; {old} at {} until sold.", short(sell), short(l.price_now)))
    } else {
        Some(format!("{name} sells at {} from now ({mrp_said}).", short(sell)))
    }
}

/// "All sizes of Brief: 18 pieces · ₹12,340.00" under the last line of each item with two
/// or more lines on the bill (the user, 2026-12-06), "" on the others; with its pieces ("18
/// pieces") and money ("₹12,340.00") apart, the money to stand under the Line total column
/// (2026-12-13).
fn item_totals(lines: &[Line], totals: &[Option<Paise>]) -> Vec<ItemTotal> {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let last = lines.get(i + 1).is_none_or(|n| n.product_id != l.product_id);
            let of: Vec<usize> = (0..lines.len()).filter(|&j| lines[j].product_id == l.product_id).collect();
            if !last || of.len() < 2 {
                return ItemTotal::default();
            }
            let pieces: Qty = of.iter().filter_map(|&j| Qty::parse(&lines[j].qty).ok()).sum();
            let money: Option<Paise> = of.iter().try_fold(Paise::ZERO, |a, &j| totals.get(j).copied().flatten().map(|t| a + t));
            let qty = match pieces.to_string() {
                n if n == "1" => "1 piece".to_string(),
                n if n.contains('.') => format!("quantity {n}"),
                n => format!("{n} pieces"),
            };
            match money {
                Some(m) => ItemTotal { text: format!("All sizes of {}: {qty} · {}", l.name, fmt::money(m)), qty, money: fmt::money(m).to_string() },
                None => ItemTotal { text: format!("All sizes of {}: {qty}", l.name), qty, money: "–".into() },
            }
        })
        .collect()
}

/// An item's sizes added up, under the last of them.
#[derive(Default)]
struct ItemTotal {
    text: String,
    qty: String,
    money: String,
}

/// The line's size ("M") and the rest of what tells it apart ("MUSTARD · DEMO-MUS-M"), so the
/// size can stand out on a long bill of one item's sizes (2026-12-13).
fn size_and_more(detail: &str) -> (String, String) {
    match detail.strip_prefix("Size ") {
        Some(rest) => match rest.split_once(" · ") {
            Some((size, more)) => (size.to_string(), more.to_string()),
            None => (rest.to_string(), String::new()),
        },
        None => (String::new(), detail.to_string()),
    }
}

/// A code as it stands in the line's box: a barcode whole, a long QR code by its end, where
/// codes differ.
fn code_end(code: &str) -> String {
    let n = code.chars().count();
    if n <= 14 { code.to_string() } else { format!("…{}", code.chars().skip(n - 12).collect::<String>()) }
}

fn line_row(ctx: &Shared, i: usize, l: &Line, total: Option<Paise>, keep: Keep) -> StockLine {
    let (margin, below) = margin_text(ctx, l, keep);
    let (our_cost, our_cost_short) = our_cost_texts(ctx, l, keep);
    let (size, more) = size_and_more(&l.detail);
    StockLine {
        index: i as i32,
        name: l.name.clone().into(),
        detail: l.detail.clone().into(),
        size: size.into(),
        more: more.into(),
        qty: l.qty.clone().into(),
        rate: l.rate.clone().into(),
        discount: l.discount.clone().into(),
        gst: l.gst.clone().into(),
        total: total.map(fmt::money).unwrap_or_else(|| "–".into()),
        sell: l.sell.clone().into(),
        price_now: l.price_now.to_plain().trim_end_matches(".00").into(),
        code: l.code.clone().into(),
        margin_short: margin.trim_end_matches(" margin").into(),
        margin: margin.into(),
        our_cost: our_cost.into(),
        our_cost_short: our_cost_short.into(),
        below,
        tag: l.tagging.index(),
        one: l.one.clone().into(),
        one_short: code_end(&l.one).into(),
        problem: barcode_problem(ctx, l).into(),
        wanted: l.tag_wanted(i + 1).is_some(),
        slots: l.slots_text().into(),
        price_note: price_note(l).into(),
        item_total: Default::default(),
        item_qty: Default::default(),
        item_money: Default::default(),
    }
}

/// Recomputes totals; updates line totals in place without rebuilding the table.
fn recompute(ctx: &Shared, ed: &Ed, rebuild: bool) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let e = ed.borrow();
    let round = if s.get_round_off().trim().is_empty() { Ok(Paise::ZERO) } else { Paise::parse(&s.get_round_off()) };
    let result = inputs(&e.lines).and_then(|inp| {
        let r = round.clone().map_err(|e| e.to_string())?;
        let off = bill_discount(&s.get_bill_discount())?;
        compute_purchase(&inp, supply(ctx, &e, s.get_vendor_index()), off, r).map_err(|e| e.to_string())
    });
    let totals: Vec<Option<Paise>> = match &result {
        Ok((lines, _)) => lines.iter().map(|l| Some(l.total)).collect(),
        Err(_) => vec![None; e.lines.len()],
    };
    let keep = keeps(&result, e.lines.len());
    let items = item_totals(&e.lines, &totals);
    if rebuild {
        e.model.set_vec(e.lines.iter().enumerate().map(|(i, l)| StockLine { item_total: items[i].text.clone().into(), item_qty: items[i].qty.clone().into(), item_money: items[i].money.clone().into(), ..line_row(ctx, i, l, totals[i], keep[i]) }).collect::<Vec<_>>());
        s.set_lines(e.model.clone().into());
    } else {
        for (i, t) in totals.iter().enumerate() {
            if let Some(mut row) = e.model.row_data(i) {
                let text = t.map(fmt::money).unwrap_or_else(|| "–".into());
                let (margin, below) = margin_text(ctx, &e.lines[i], keep[i]);
                let (our_cost, our_cost_short) = our_cost_texts(ctx, &e.lines[i], keep[i]);
                let problem = barcode_problem(ctx, &e.lines[i]);
                let wanted = e.lines[i].tag_wanted(i + 1).is_some();
                let note = price_note(&e.lines[i]);
                if row.price_note != note || row.item_total != items[i].text || row.item_qty != items[i].qty || row.item_money != items[i].money || row.our_cost_short != our_cost_short || row.total != text || row.margin != margin || row.our_cost != our_cost || row.below != below || row.slots != e.lines[i].slots_text() || row.tag != e.lines[i].tagging.index() || row.gst != e.lines[i].gst || row.one != e.lines[i].one || row.problem != problem || row.wanted != wanted {
                    row.total = text;
                    row.margin_short = margin.trim_end_matches(" margin").into();
                    row.margin = margin.into();
                    row.our_cost = our_cost.into();
                    row.our_cost_short = our_cost_short.into();
                    row.below = below;
                    row.sell = e.lines[i].sell.clone().into();
                    row.code = e.lines[i].code.clone().into();
                    // Keep the typed values exactly as typed.
                    let l = &e.lines[i];
                    row.qty = l.qty.clone().into();
                    row.rate = l.rate.clone().into();
                    row.discount = l.discount.clone().into();
                    row.gst = l.gst.clone().into();
                    row.slots = l.slots_text().into();
                    row.tag = l.tagging.index();
                    row.one = l.one.clone().into();
                    row.one_short = code_end(&l.one).into();
                    row.problem = problem.into();
                    row.wanted = wanted;
                    row.price_note = note.into();
                    row.item_total = items[i].text.clone().into();
                    row.item_qty = items[i].qty.clone().into();
                    row.item_money = items[i].money.clone().into();
                    e.model.set_row_data(i, row);
                }
            }
        }
    }
    // Our cost has a column of its own where it says something: always for a shop that cannot
    // claim the vendor's GST, otherwise once a discount makes it differ (2026-12-13).
    let composition = !ctx.store.borrow().company().map(|x| x.scheme.charges_gst()).unwrap_or(true);
    s.set_our_cost_col(composition || slint::Model::iter(&*e.model).any(|r| !r.our_cost.is_empty()));
    match result {
        Ok((_, t)) => {
            s.set_bill_off(if t.bill_discount.is_zero() { "".into() } else { fmt::money(t.bill_discount) });
            s.set_taxable(fmt::money(t.taxable));
            s.set_gst(fmt::money(t.tax()));
            s.set_total(fmt::money(t.total));
            s.set_error("".into());
        }
        Err(err) => {
            // Never leave the last bill's figures showing.
            s.set_bill_off("".into());
            s.set_taxable("–".into());
            s.set_gst("–".into());
            s.set_total("–".into());
            // A cost price not typed yet is asked for when the bill is checked, not in red
            // while the lines are being typed.
            let waiting = e.lines.iter().any(|l| l.rate.trim().is_empty());
            s.set_error(if waiting { "".into() } else { err.into() });
        }
    }
    let pieces: Qty = e.lines.iter().filter_map(|l| Qty::parse(&l.qty).ok()).sum();
    s.set_pieces(pieces.to_string().into());
}

pub fn refresh_list(ctx: &Shared) {
    let ui = ctx.ui();
    // Tags lined up by vendor bills (and pieces already in the shop), to print now (B4).
    let tags = crate::tags::waiting_pieces(ctx);
    ui.global::<Stock>().set_tags_waiting(if tags == 0 { "".into() } else { format!("{} for the shop's QR tag: new pieces from vendor bills, or pieces with no tag of their own.", fmt::plural(tags, "piece waits", "pieces wait")).into() });
    let bills = ctx.store.borrow().purchase_bills(None).unwrap_or_default();
    ui.global::<Stock>().set_bills(fmt::model(
        bills
            .into_iter()
            .map(|b| PurchaseRow {
                id: b.id as i32,
                vendor: b.vendor_name.into(),
                number: b.supplier_bill_no.into(),
                date: fmt::date_text(&b.bill_date).into(),
                status: if b.status == "draft" { "Draft – not in stock yet".into() } else { "Added to stock".into() },
                total: fmt::money(b.total),
                items: b.line_count.to_string().into(),
                draft: b.status == "draft",
                files: b.files as i32,
                files_text: match b.files {
                    0 => "".into(),
                    1 => "Attached".into(),
                    n => format!("{n} attached").into(),
                },
            })
            .collect(),
    ));
}

/// The most digits a model number typed in a search has; more is a barcode.
pub const MODEL_DIGITS: usize = 7;

/// Picks vendor `id` on the bill and closes the New vendor dialog.
fn use_vendor(ctx: &Shared, ed: &Ed, id: i64) {
    load_vendors(ctx, ed);
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let idx = ed.borrow().vendors.iter().position(|v| v.id == id).map(|i| i as i32).unwrap_or(-1);
    s.set_vendor_index(idx);
    s.set_vendor_open(false);
    s.set_v_name("".into());
    s.set_v_phone("".into());
    s.set_v_gstin("".into());
    s.set_v_state(-1);
    s.set_v_error("".into());
    s.set_v_warn("".into());
    s.set_v_same_id(-1);
    recompute(ctx, ed, false);
}

fn load_vendors(ctx: &Shared, ed: &Ed) {
    let vendors = ctx.store.borrow().vendors("").unwrap_or_default();
    let ui = ctx.ui();
    ui.global::<Stock>().set_vendors(fmt::strings(vendors.iter().map(|v| v.name.clone())));
    ed.borrow_mut().vendors = vendors;
}

/// The GST rate on a vendor bill line for an item at `rate` a piece, from its HSN code.
fn gst_bps(store: &retail_store::Store, hsn: &str, rate: Paise) -> i64 {
    purchase_rate_bps(&store.tax_rules().unwrap_or_default(), hsn, today(), rate)
}

fn gst_for(ctx: &Shared, vid: i64, rate: Paise) -> String {
    let store = ctx.store.borrow();
    let hsn = store.variant(vid).map(|v| v.hsn).unwrap_or_default();
    retail_domain::gst::pct(gst_bps(&store, &hsn, rate))
}

/// A line for an item with no cost price yet: each caller fills in the one it starts with.
fn line_from_variant(ctx: &Shared, vid: i64) -> Option<Line> {
    let store = ctx.store.borrow();
    let v = store.variant(vid).ok()?;
    let gst = gst_bps(&store, &v.hsn, Paise::ZERO);
    let mut detail = vec![];
    if !v.size.is_empty() {
        detail.push(format!("Size {}", v.size));
    }
    if !v.color.is_empty() {
        detail.push(v.color.clone());
    }
    // Pieces at an older price are a choice of their own, said with their price.
    if v.older() {
        detail.push(format!("Older price {}", v.price.format_inr_short()));
    } else if v.other_prices {
        detail.push(format!("Price now {}", v.price.format_inr_short()));
    }
    detail.push(v.sku.clone());
    Some(Line {
        variant_id: vid,
        name: v.product_name.clone(),
        detail: detail.join(" · "),
        qty: "1".into(),
        rate: String::new(),
        discount: String::new(),
        gst: retail_domain::gst::pct(gst),
        gst_typed: false,
        sell: String::new(),
        code: String::new(),
        price_now: v.price,
        mrp_now: v.mrp,
        product_id: v.product_id,
        in_shop: v.on_hand,
        split: if v.other_prices { fmt::price_split(&store.size_prices(vid).unwrap_or_default()) } else { String::new() },
        tagging: Tagging::Unchosen,
        one: String::new(),
        codes: Vec::new(),
    })
}

/// The vendor chosen on the bill on screen.
fn chosen_vendor(ctx: &Shared, ed: &Editor) -> Option<i64> {
    let i = ctx.ui().global::<Stock>().get_vendor_index();
    if i < 0 { None } else { ed.vendors.get(i as usize).map(|v| v.id) }
}

/// A new line for an item: the cost price before GST on its last vendor bill (this vendor's
/// first), and the code its vendor used for it last time.
fn new_line(ctx: &Shared, ed: &Editor, vid: i64) -> Option<Line> {
    let mut l = line_from_variant(ctx, vid)?;
    let vendor = chosen_vendor(ctx, ed);
    last_price(ctx, &mut l, vendor);
    if let Some(vendor) = vendor {
        l.code = ctx.store.borrow().vendor_code(vendor, vid).unwrap_or_default();
    }
    Some(l)
}

/// Fills in the cost price a line starts with (PRD §9.3a), and the GST for it: the price
/// before GST on the item's last vendor bill; left empty for an item never on one.
fn last_price(ctx: &Shared, l: &mut Line, vendor: Option<i64>) {
    let last = ctx.store.borrow().last_purchase_rate_from(l.variant_id, vendor).ok().flatten();
    if let Some((rate, _)) = last {
        l.rate = rate.to_plain();
        l.gst = gst_for(ctx, l.variant_id, rate);
    }
}

/// A cost price typed on a line: the GST follows it (garments up to ₹2,500 a piece are at a
/// lower rate) unless the GST was typed over.
fn set_rate(ctx: &Shared, l: &mut Line, value: &str) {
    l.rate = value.to_string();
    if l.gst_typed {
        return;
    }
    if let Ok(rate) = Paise::parse(value) {
        l.gst = gst_for(ctx, l.variant_id, rate);
    }
}

fn open_editor(ctx: &Shared, ed: &Ed, bill_id: Option<i64>) {
    ctx.ui().global::<Stock>().set_unsaved("".into());
    load_vendors(ctx, ed);
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    s.set_search("".into());
    s.set_results(fmt::model(vec![]));
    s.set_not_found("".into());
    s.set_error("".into());
    s.set_pay_mode(0);
    s.set_pay_amount("".into());
    match bill_id.and_then(|id| ctx.store.borrow().purchase_draft(id).ok().map(|d| (id, d))) {
        Some((id, d)) => {
            let idx = ed.borrow().vendors.iter().position(|v| v.id == d.vendor_id).map(|i| i as i32).unwrap_or(-1);
            s.set_vendor_index(idx);
            s.set_supplier_no(d.supplier_bill_no.clone().into());
            s.set_supplier_no_missing(false);
            s.set_bill_date(display_date(d.bill_date).into());
            s.set_received_date(display_date(d.received_date).into());
            s.set_round_off(if d.round_off.is_zero() { "".into() } else { d.round_off.to_plain().into() });
            s.set_bill_discount(bill_discount_text(d.bill_discount).into());
            s.set_notes(d.notes.clone().into());
            let lines = d
                .lines
                .iter()
                .filter_map(|l| {
                    let mut line = line_from_variant(ctx, l.variant_id)?;
                    line.qty = l.qty.to_string();
                    line.rate = l.rate.to_plain();
                    line.discount = if l.discount_bps == 0 { String::new() } else { retail_domain::gst::pct(l.discount_bps) };
                    line.gst = retail_domain::gst::pct(l.gst_rate_bps);
                    line.gst_typed = line.gst != gst_for(ctx, l.variant_id, l.rate);
                    line.sell = if l.sell_price.is_zero() { String::new() } else { l.sell_price.to_plain() };
                    line.code = l.vendor_code.clone();
                    if l.no_tags {
                        line.take_barcodes(l.barcodes.clone());
                    } else if !l.undecided {
                        line.tagging = Tagging::Ours;
                    }
                    Some(line)
                })
                .collect();
            let mut e = ed.borrow_mut();
            e.bill_id = Some(id);
            e.lines = lines;
            s.set_bill_id(id as i32);
        }
        None => {
            s.set_vendor_index(-1);
            s.set_supplier_no("".into());
            s.set_supplier_no_missing(false);
            let t = display_date(today());
            s.set_bill_date(t.clone().into());
            s.set_received_date(t.into());
            s.set_round_off("".into());
            s.set_bill_discount("".into());
            s.set_notes("".into());
            let mut e = ed.borrow_mut();
            e.bill_id = None;
            e.lines.clear();
            s.set_bill_id(-1);
        }
    }
    crate::bill_files::editor_open(ctx, bill_id);
    recompute(ctx, ed, true);
    go(ctx, "stock-new");
}

/// The bill on screen is finished with (saved, added to stock, or deleted): nothing is left
/// to keep when the page is left.
fn done(ed: &Ed) {
    let mut e = ed.borrow_mut();
    e.lines.clear();
    e.bill_id = None;
}

/// Leaving the vendor bill page with items on it (the user, 2026-11-25: going to Products to
/// look, then back, lost the bill): it is saved as a draft when it can be; otherwise it stays
/// on screen to come back to, and Add stock says so.
pub fn leaving(ctx: &Shared) {
    let Some(ed) = EDITOR.with(|e| e.borrow().clone()) else { return };
    if ed.borrow().lines.is_empty() {
        return;
    }
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let why = draft(ctx, &ed).err();
    if why.is_none() && save(ctx, &ed).is_some() {
        s.set_unsaved("".into());
        ctx.toast("The vendor bill was saved as a draft. Open it from Add stock to carry on.", "success");
        done(&ed);
        return;
    }
    s.set_error("".into());
    let n = ed.borrow().lines.len() as i64;
    let why = why.unwrap_or_else(|| "it could not be saved".into());
    s.set_unsaved(format!("A vendor bill you started ({}) is not saved yet. To save it: {why}.", fmt::plural(n, "item", "items")).into());
}

/// A line's slots as kept: spaces trimmed, empty slots at the end left off.
fn trimmed_codes(codes: &[String]) -> Vec<String> {
    let mut v: Vec<String> = codes.iter().map(|c| c.trim().to_string()).collect();
    while v.last().is_some_and(|c| c.is_empty()) {
        v.pop();
    }
    v
}

/// Gives the keyboard to a box of the bill once the window over it is gone.
fn go_to_box(ctx: &Shared, name: String) {
    let c = ctx.clone();
    slint::Timer::single_shot(std::time::Duration::from_millis(60), move || c.ui().global::<crate::Nav>().invoke_go(name.into()));
}

/// Keeps the one code on all of a line's pieces, or none for an empty box. Says why when the
/// code cannot go there.
fn set_one_code(ctx: &Shared, l: &mut Line, code: &str) -> Result<(), String> {
    let code = tidy_scan(code);
    check_code(ctx, l, &code)?;
    l.one = code;
    Ok(())
}

/// Why a code cannot go on a line's pieces: too long, or on another item already.
fn check_code(ctx: &Shared, l: &Line, code: &str) -> Result<(), String> {
    if code.len() > MAX_CODE {
        return Err("That code is too long to keep".into());
    }
    match ctx.store.borrow().find_by_code(code).ok().flatten() {
        Some(v) if !code.is_empty() && v.variant_id != l.variant_id => Err(format!("Barcode {code} is already on {}, not this item", v.display_name())),
        _ => Ok(()),
    }
}

/// Puts a scanned code in a line's next empty slot; with every slot full, it is one more
/// piece (PRD §7.3a). Says what happened, or why the code cannot go there.
fn fill_slot(ctx: &Shared, l: &mut Line, code: &str) -> Result<String, String> {
    let code = &*tidy_scan(code);
    if code.is_empty() {
        return Err(String::new());
    }
    check_code(ctx, l, code)?;
    let pieces = l.pieces();
    // Empty slots past the quantity (it was lowered) go first.
    l.codes = trimmed_codes(&l.codes);
    if l.codes.len() < pieces {
        l.codes.resize(pieces, String::new());
    }
    let more = match l.codes.iter().position(|c| c.trim().is_empty()) {
        Some(i) => {
            l.codes[i] = code.to_string();
            false
        }
        None => {
            l.codes.push(code.to_string());
            true
        }
    };
    if more || l.codes.len() > pieces {
        l.qty = l.codes.len().to_string();
        return Ok(format!("Piece {} scanned: the quantity is now {}", l.codes.len(), l.codes.len()));
    }
    Ok(String::new())
}

/// Shows line `i` in the Tags window, with its barcode slots.
fn show_slots(ctx: &Shared, ed: &Ed, i: usize) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let e = ed.borrow();
    let Some(l) = e.lines.get(i) else { return };
    let n = l.slot_count();
    let slots: Vec<SharedString> = (0..n).map(|k| l.codes.get(k).cloned().unwrap_or_default().into()).collect();
    s.set_pc_line(i as i32);
    s.set_pc_title(format!("{} · {}", l.name, l.detail).into());
    s.set_pc_slots(Rc::new(VecModel::from(slots)).into());
    s.set_pc_count(l.slots_text().into());
}

fn draft(ctx: &Shared, ed: &Ed) -> Result<PurchaseDraft, String> {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let e = ed.borrow();
    let vendor = e.vendors.get(s.get_vendor_index().max(-1) as usize).filter(|_| s.get_vendor_index() >= 0).ok_or("Choose the vendor")?;
    if e.lines.is_empty() {
        return Err("Add the items on this bill".into());
    }
    let inp = inputs(&e.lines)?;
    let sells: Vec<Paise> = e.lines.iter().enumerate().map(|(i, l)| sell_price(l).map_err(|err| format!("Line {}: {err}", i + 1))).collect::<Result<_, _>>()?;
    let bill_date = parse_date(&s.get_bill_date()).map_err(|e| e.to_string())?;
    let received = parse_date(&s.get_received_date()).map_err(|e| e.to_string())?;
    let round_off = if s.get_round_off().trim().is_empty() { Paise::ZERO } else { Paise::parse(&s.get_round_off()).map_err(|e| e.to_string())? };
    Ok(PurchaseDraft {
        vendor_id: vendor.id,
        supplier_bill_no: s.get_supplier_no().to_string(),
        bill_date,
        received_date: received,
        bill_discount: bill_discount(&s.get_bill_discount())?,
        round_off,
        notes: s.get_notes().to_string(),
        lines: e
            .lines
            .iter()
            .zip(inp)
            .zip(sells)
            .map(|((l, i), sell)| PurchaseLineDraft { variant_id: l.variant_id, qty: i.qty, rate: i.rate, discount_bps: i.discount_bps, gst_rate_bps: i.gst_rate_bps, sell_price: sell, vendor_code: l.code.trim().to_string(), no_tags: l.tagging.theirs(), undecided: l.tagging == Tagging::Unchosen, barcodes: l.barcodes() })
            .collect(),
    })
}

fn save(ctx: &Shared, ed: &Ed) -> Option<i64> {
    let d = match draft(ctx, ed) {
        Ok(d) => d,
        Err(e) => {
            ctx.ui().global::<Stock>().set_error(e.into());
            return None;
        }
    };
    let user = ctx.actor();
    let id = ed.borrow().bill_id;
    // The photos and PDFs attached on screen are kept with the draft, in the same save.
    let (add, remove) = crate::bill_files::editor_changes();
    let r = ctx.store.borrow_mut().save_purchase_draft_with_files(&user, id, &d, &add, &remove);
    match r {
        Ok(id) => {
            ed.borrow_mut().bill_id = Some(id);
            ctx.ui().global::<Stock>().set_bill_id(id as i32);
            crate::bill_files::editor_open(ctx, Some(id));
            Some(id)
        }
        Err(e) => {
            ctx.ui().global::<Stock>().set_error(e.to_string().into());
            None
        }
    }
}

fn post(ctx: &Shared, ed: &Ed, owner: &User) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let Some(id) = save(ctx, ed) else { return };
    let paid = match s.get_pay_mode() {
        0 => vec![],
        m => {
            let mode = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank][(m - 1).clamp(0, 2) as usize];
            match Paise::parse(&s.get_pay_amount()) {
                Ok(a) if a.0 > 0 => vec![(mode, a)],
                _ => {
                    s.set_error("Enter the amount paid now, or choose Not yet".into());
                    s.set_review_open(false);
                    return;
                }
            }
        }
    };
    let r = ctx.store.borrow_mut().post_purchase(owner, id, &paid);
    match r {
        Ok(()) => {
            s.set_review_open(false);
            if let Some(ed) = EDITOR.with(|e| e.borrow().clone()) {
                done(&ed);
            }
            go(ctx, "stock");
            let tags = crate::tags::waiting_pieces(ctx);
            if tags > 0 {
                ctx.toast(format!("Stock added. {} to print: Print tags is at the top.", fmt::plural(tags, "tag waits", "tags wait")), "success");
            } else {
                ctx.toast("Stock added. Vendor dues and GST are updated.", "success");
            }
        }
        Err(e) => {
            s.set_review_open(false);
            s.set_error(e.to_string().into());
        }
    }
}

pub fn wire(ctx: &Shared) {
    let ed: Ed = Rc::new(RefCell::new(Editor::default()));
    EDITOR.with(|e| *e.borrow_mut() = Some(ed.clone()));
    ctx.on_page("stock", refresh_list);
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    s.set_states(fmt::strings(STATES.iter().map(|(_, n)| n.to_string())));

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_new_bill(move || open_editor(&c, &e, None));
    let c = ctx.clone();
    s.on_continue_bill(move || {
        c.ui().global::<Stock>().set_unsaved("".into());
        go(&c, "stock-new");
    });
    let c = ctx.clone();
    s.on_clear_tags(move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_tc_open(false);
        let user = c.actor();
        let r = c.store.borrow_mut().clear_waiting_tags(&user);
        match r {
            Ok(n) => {
                refresh_list(&c);
                c.toast(format!("{} off the waiting list, not printed.", fmt::plural(n, "piece", "pieces")), "success");
            }
            Err(e) => c.error(&e),
        }
    });
    let c = ctx.clone();
    s.on_print_tags(move || {
        crate::tags::print_waiting(&c);
        refresh_list(&c);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_vb_reopen(move || {
        let Some(id) = crate::bill_files::shown_bill() else { return };
        let owner = c.actor();
        let r = c.store.borrow_mut().reopen_purchase(&owner, id);
        let ui = c.ui();
        let s = ui.global::<Stock>();
        match r {
            Ok(()) => {
                s.set_vb_reopen_ask(false);
                s.set_vb_open(false);
                refresh_list(&c);
                open_editor(&c, &e, Some(id));
                c.toast("The bill is a draft again. Correct it, then add it to stock.", "success");
            }
            Err(err) => {
                s.set_vb_reopen_ask(false);
                s.set_vb_error(err.to_string().into());
            }
        }
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_open_bill(move |id| {
        let draft = c.store.borrow().purchase_bills(Some("draft")).unwrap_or_default().iter().any(|b| b.id == id as i64);
        if draft {
            open_editor(&c, &e, Some(id as i64));
        } else {
            // A bill in stock opens to look at, with its photos and PDFs; the owner can open it
            // again as a draft from there (Edit this bill).
            crate::bill_files::show_bill(&c, id as i64);
        }
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_search_changed(move |t| {
        // A long code being scanned (a QR web address): nothing to search until its Enter.
        if t.contains("://") || t.chars().count() > 40 {
            let ui = c.ui();
            let s = ui.global::<Stock>();
            s.set_results(fmt::model(vec![]));
            s.set_not_found("".into());
            return;
        }
        // A model number is often only digits (4410, 8820), so up to 7 digits are searched too
        // (the user, 2026-12-06: could not find an item by its model number); a longer run of
        // digits is a barcode being scanned, looked up on its Enter.
        let digits = t.trim().chars().all(|c| c.is_ascii_digit());
        let words = t.trim().chars().count() >= 2 && (!digits || t.trim().chars().count() <= MODEL_DIGITS);
        // The vendor's own code finds what it was used for on their earlier bills (B3), first.
        let vendor = chosen_vendor(&c, &e.borrow());
        let mut found = match vendor {
            Some(v) if t.trim().chars().count() >= 2 => c.store.borrow().find_by_vendor_code(v, &t).unwrap_or_default(),
            _ => vec![],
        };
        let theirs = found.len();
        let mut cut = false;
        if words {
            let more = c.store.borrow().search_variants(&t, FOUND_MAX).unwrap_or_default();
            cut = more.len() as i64 >= FOUND_MAX;
            found.extend(more.into_iter().filter(|m| !found.iter().any(|f| f.variant_id == m.variant_id)).collect::<Vec<_>>());
        }
        // Typed words that match nothing offer Add new item (B2).
        c.ui().global::<Stock>().set_not_found(if words && !digits && found.is_empty() { t.trim().into() } else { "".into() });
        c.ui().global::<Stock>().set_not_found_shown(fmt::short_code(t.trim()).into());
        c.ui().global::<Stock>().set_not_found_scanned(false);
        // One row for each item, its sizes chosen after (the user, 2026-12-06: searching again
        // for each size was slow); the vendor's own codes each name one size and come first.
        let mut rest = found.into_iter();
        let mut groups: Vec<Vec<VariantInfo>> = rest.by_ref().take(theirs).map(|v| vec![v]).collect();
        for v in rest {
            let same_item = groups.len() > theirs && groups.last().is_some_and(|g| g[0].product_id == v.product_id);
            if same_item && let Some(g) = groups.last_mut() {
                g.push(v);
            } else {
                groups.push(vec![v]);
            }
        }
        if cut && groups.len() > theirs + 1 {
            groups.pop();
        }
        let rows: Vec<ItemFound> = groups.iter().enumerate().map(|(i, g)| found_row(g, if i < theirs { Some(t.trim()) } else { None })).collect();
        let n = rows.len();
        let heading = if cut {
            format!("The first {n} items found · type more words to find fewer")
        } else {
            format!("{} found · click one, or ↓ ↑ and Enter", if n == 1 { "1 item".to_string() } else { format!("{n} items") })
        };
        FOUND.with(|f| *f.borrow_mut() = groups);
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_results_heading(heading.into());
        s.set_results(fmt::model(rows));
    });

    let add = add_line;
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_add_item(move |vid| add(&c, &e, vid as i64));
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pick_item(move |i| pick_item(&c, &e, i));
    let c = ctx.clone();
    s.on_sz_set(move |i, on| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let rows = s.get_sz_rows();
        if let Some(mut r) = rows.row_data(i as usize) {
            r.ticked = on;
            rows.set_row_data(i as usize, r);
        }
        s.set_sz_ticked(rows.iter().filter(|r| r.ticked).count() as i32);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_sz_add(move |all| add_sizes(&c, &e, all));
    let c = ctx.clone();
    s.on_add_new_item(move || {
        let code = c.ui().global::<Stock>().get_not_found().to_string();
        open_new_item(&c, &code);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_scan(move |code| {
        let found = c.store.borrow().find_by_code(&code).ok().flatten();
        // A code printed on the vendor's bill that names one item goes straight on.
        let vendor = chosen_vendor(&c, &e.borrow());
        let theirs = vendor.map(|v| c.store.borrow().find_by_vendor_code(v, &code).unwrap_or_default()).unwrap_or_default();
        match found {
            Some(v) => {
                add(&c, &e, v.variant_id);
                // On a line whose pieces carry the maker's barcode, the scanned code is theirs
                // (PRD §7.3a).
                let mut ed = e.borrow_mut();
                if let Some(l) = ed.lines.iter_mut().find(|l| l.variant_id == v.variant_id)
                    && is_makers_code(&v.sku, code.trim())
                {
                    l.take_scanned(code.trim());
                }
                drop(ed);
                recompute(&c, &e, true);
            }
            None if theirs.len() == 1 => add(&c, &e, theirs[0].variant_id),
            None => {
                let results = c.ui().global::<Stock>().get_results();
                if results.row_count() == 1 {
                    pick_item(&c, &e, 0);
                } else if !code.trim().is_empty() && results.row_count() == 0 {
                    let ui = c.ui();
                    let s = ui.global::<Stock>();
                    let code = &*tidy_scan(&code);
                    s.set_not_found(code.into());
                    s.set_not_found_shown(fmt::short_code(code).into());
                    s.set_not_found_scanned(looks_scanned(code) || (!code.contains(' ') && code.chars().any(|c| c.is_ascii_digit())));
                }
            }
        }
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_edit_line(move |i, field, value| {
        if i >= 0 {
            if let Some(l) = e.borrow_mut().lines.get_mut(i as usize) {
                match field.as_str() {
                    "qty" => l.qty = value.to_string(),
                    "rate" => set_rate(&c, l, &value),
                    "discount" => l.discount = value.to_string(),
                    "sell" => l.sell = value.to_string(),
                    "code" => l.code = value.to_string(),
                    "tag" => l.tagging = Tagging::from_index(&value),
                    _ => {
                        l.gst = value.to_string();
                        l.gst_typed = true;
                    }
                }
            }
        }
        recompute(&c, &e, false);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_open_tags(move |i| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let Some((tag, one)) = e.borrow().lines.get(i as usize).map(|l| (l.tagging.index(), l.one.clone())) else { return };
        s.set_pc_error("".into());
        s.set_pc_note("".into());
        s.set_pc_tag(tag);
        s.set_pc_one(one.into());
        show_slots(&c, &e, i as usize);
        s.set_pc_open(true);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pc_choose(move |tag| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let i = s.get_pc_line() as usize;
        if let Some(l) = e.borrow_mut().lines.get_mut(i) {
            l.tagging = Tagging::from_index(&tag.to_string());
        }
        s.set_pc_error("".into());
        s.set_pc_note("".into());
        s.set_pc_tag(tag);
        show_slots(&c, &e, i);
        recompute(&c, &e, false);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pc_done(move |code| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let i = s.get_pc_line() as usize;
        let count = {
            let mut ed = e.borrow_mut();
            let count = ed.lines.len();
            let Some(l) = ed.lines.get_mut(i) else { return };
            if l.tagging == Tagging::OneCode
                && let Err(problem) = set_one_code(&c, l, &code)
            {
                s.set_pc_error(problem.into());
                return;
            }
            count
        };
        recompute(&c, &e, false);
        s.set_pc_open(false);
        // On to the next line, or back to the search after the last.
        go_to_box(&c, if i + 1 < count { format!("vb-qty-{}", i + 1) } else { "vb-search".into() });
    });
    let c = ctx.clone();
    s.on_pc_close(move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_pc_open(false);
        go_to_box(&c, format!("vb-tag-{}", s.get_pc_line()));
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pc_scan(move |code| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let i = s.get_pc_line() as usize;
        let r = {
            let mut ed = e.borrow_mut();
            match ed.lines.get_mut(i) {
                Some(l) => fill_slot(&c, l, &code),
                None => return,
            }
        };
        match r {
            Ok(note) => {
                s.set_pc_error("".into());
                s.set_pc_note(note.into());
            }
            Err(err) => {
                s.set_pc_note("".into());
                s.set_pc_error(err.into());
            }
        }
        show_slots(&c, &e, i);
        recompute(&c, &e, true);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pc_edit(move |k, code| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let i = s.get_pc_line() as usize;
        let err = {
            let mut ed = e.borrow_mut();
            let Some(l) = ed.lines.get_mut(i) else { return };
            let code = code.trim().to_string();
            let owner = if code.is_empty() { None } else { c.store.borrow().find_by_code(&code).ok().flatten() };
            let k = k as usize;
            if l.codes.len() <= k {
                l.codes.resize(k + 1, String::new());
            }
            l.codes[k] = code.clone();
            match owner {
                Some(v) if v.variant_id != l.variant_id => format!("Piece {}: barcode {code} is already on {}, not this item", k + 1, v.display_name()),
                _ => String::new(),
            }
        };
        s.set_pc_error(err.into());
        s.set_pc_count(e.borrow().lines.get(i).map(|l| l.slots_text()).unwrap_or_default().into());
        recompute(&c, &e, false);
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_pc_clear(move |k| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let i = s.get_pc_line() as usize;
        if let Some(l) = e.borrow_mut().lines.get_mut(i)
            && let Some(code) = l.codes.get_mut(k as usize)
        {
            code.clear();
        }
        s.set_pc_error("".into());
        show_slots(&c, &e, i);
        recompute(&c, &e, false);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_remove_line(move |i| {
        {
            let mut ed = e.borrow_mut();
            if (i as usize) < ed.lines.len() {
                ed.lines.remove(i as usize);
            }
        }
        recompute(&c, &e, true);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_save_draft(move || {
        let wanted = tags_wanted(&c, &e.borrow()).len() as i64;
        if save(&c, &e).is_some() {
            done(&e);
            go(&c, "stock");
            let tags = if wanted == 0 { String::new() } else { format!(" {} its tags chosen or codes scanned first.", fmt::plural(wanted, "line needs", "lines need")) };
            c.toast(format!("Draft saved. Stock does not change until the owner adds it.{tags}"), if wanted == 0 { "success" } else { "warning" });
        }
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_delete_draft(move || {
        let id = e.borrow().bill_id;
        if let Some(id) = id {
            let user = c.actor();
            let r = c.store.borrow_mut().delete_purchase_draft(&user, id);
            match r {
                Ok(()) => {
                    done(&e);
                    go(&c, "stock");
                    c.toast("Draft deleted", "success");
                }
                Err(err) => c.error(&err),
            }
        } else {
            // Never saved: there is nothing in the books, so it is only dropped from the screen.
            done(&e);
            go(&c, "stock");
            c.toast("Vendor bill dropped", "success");
        }
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_review(move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        // The vendor's bill number before anything goes into stock (the owner, 2026-11-26):
        // stopped here, next to the field, not after the review.
        if s.get_supplier_no().trim().is_empty() {
            s.set_supplier_no_missing(true);
            s.set_error("Enter the vendor's bill number, as printed on their bill, before adding it to stock.".into());
            return;
        }
        s.set_error("".into());
        let d = match draft(&c, &e) {
            Ok(d) => d,
            Err(err) => {
                s.set_error(err.into());
                return;
            }
        };
        // Every line's tags are chosen, and their codes scanned, before it goes into stock.
        let wanted = tags_wanted(&c, &e.borrow());
        if let Some((i, message)) = wanted.first() {
            let more = match wanted.len() - 1 {
                0 => String::new(),
                n => format!(" {} this too.", fmt::plural(n as i64, "more line needs", "more lines need")),
            };
            s.set_error(format!("{message}{more}").into());
            let unchosen = e.borrow().lines.get(*i).is_some_and(|l| l.tagging == Tagging::Unchosen);
            ui.global::<crate::Nav>().invoke_go(format!("{}-{i}", if unchosen { "vb-tag" } else { "vb-code" }).into());
            return;
        }
        let sup = supply(&c, &e.borrow(), s.get_vendor_index());
        let inp: Vec<PurchaseLineInput> = d.lines.iter().map(|l| PurchaseLineInput { qty: l.qty, rate: l.rate, discount_bps: l.discount_bps, gst_rate_bps: l.gst_rate_bps }).collect();
        let Ok((_, t)) = compute_purchase(&inp, sup, d.bill_discount, d.round_off) else { return };
        let pieces: Qty = d.lines.iter().map(|l| l.qty).sum();
        let vendor = e.borrow().vendors.get(s.get_vendor_index() as usize).map(|v| v.name.clone()).unwrap_or_default();
        // Under Composition (or not registered) the GST cannot be claimed back: it is part of
        // the stock's cost.
        let credit = c.store.borrow().company().map(|x| x.scheme.charges_gst()).unwrap_or(true);
        let text = if credit {
            format!(
                "Stock goes up by {pieces} pieces across {} items, valued at {} before GST.\nYou will owe {vendor} {} in total, including {} GST that the shop can claim back.\nBill dated {}.",
                d.lines.len(),
                t.taxable.format_inr(),
                t.total.format_inr(),
                t.tax().format_inr(),
                display_date(d.bill_date)
            )
        } else {
            format!(
                "Stock goes up by {pieces} pieces across {} items, valued at {} including the {} GST (the shop cannot claim it back under its GST scheme).\nYou will owe {vendor} {} in total.\nBill dated {}.",
                d.lines.len(),
                (t.taxable + t.tax()).format_inr(),
                t.tax().format_inr(),
                t.total.format_inr(),
                display_date(d.bill_date)
            )
        };
        // The discount on the whole bill, said once, so it can be checked against their bill.
        let text = if t.bill_discount.is_zero() {
            text
        } else {
            let typed = match d.bill_discount {
                BillDiscount::Percent(bps) => format!(" ({})", bill_discount_text(BillDiscount::Percent(bps))),
                _ => String::new(),
            };
            format!("{text}\nTheir discount on the whole bill{typed}, {}, is off the value before GST.", t.bill_discount.format_inr())
        };
        s.set_review_text(text.into());
        // Each new selling price, said plainly: the MRP moves with it, and pieces already in
        // the shop keep their price, the new ones kept apart (the user, 2026-12-06).
        let said: Vec<String> = e.borrow().lines.iter().filter_map(|l| price_sentence(&c, l)).collect();
        if !said.is_empty() {
            let head = format!("The selling price changes on {} as typed:", fmt::plural(said.len() as i64, "item", "items"));
            let text = format!("{}\n{head}\n{}", s.get_review_text(), said.iter().map(|x| format!("• {x}")).collect::<Vec<_>>().join("\n"));
            s.set_review_text(text.into());
        }
        s.set_pay_amount(t.total.to_plain().into());
        s.set_review_open(true);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_post(move || {
        if c.is_owner() {
            let owner = c.actor();
            post(&c, &e, &owner);
        } else {
            let e2 = e.clone();
            c.ask_owner_pin("Owner approval to add stock", "", move |c2, owner, _| post(c2, &e2, &owner));
        }
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_save_vendor(move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let input = VendorInput {
            name: s.get_v_name().to_string(),
            phone: s.get_v_phone().to_string(),
            state_code: STATES.get(s.get_v_state().max(0) as usize).filter(|_| s.get_v_state() >= 0).map(|x| x.0.to_string()).unwrap_or_default(),
            gstin: s.get_v_gstin().to_string(),
            payment_terms_days: 0,
            notes: String::new(),
        };
        // The same vendor twice is refused, with the one already in the shop to use instead; a
        // name a letter or two from another's is asked about once (the user, 2026-12-06).
        let already = c.store.borrow().vendor_already(&retail_domain::casing::capitals(&input.name), &input.gstin, None).ok().flatten();
        if let Some((v, why)) = already {
            let text = match why {
                retail_store::same_vendor::Why::Gstin => format!("{} already has this GSTIN, so it is the same vendor.", v.name),
                _ => format!("{} is already a vendor. If this is another business, add a word to tell them apart.", v.name),
            };
            s.set_v_warn("".into());
            s.set_v_same_id(v.id as i32);
            s.set_v_same_name(v.name.into());
            s.set_v_error(text.into());
            return;
        }
        if s.get_v_warn().is_empty() {
            let alike = c.store.borrow().vendor_look_alikes(&input.name, None).unwrap_or_default();
            if let Some(v) = alike.first() {
                s.set_v_error("".into());
                s.set_v_same_id(v.id as i32);
                s.set_v_same_name(v.name.clone().into());
                s.set_v_warn(format!("Is it {}? Its name is a letter or two from the one typed.", v.name).into());
                return;
            }
        }
        let user = c.actor();
        let r = c.store.borrow_mut().save_vendor(&user, None, &input);
        match r {
            Ok(id) => use_vendor(&c, &e, id),
            Err(err) => {
                s.set_v_same_id(-1);
                s.set_v_error(err.to_string().into());
            }
        }
    });
    let (c, e) = (ctx.clone(), ed.clone());
    s.on_use_vendor(move |id| use_vendor(&c, &e, id as i64));
    let _ = fmt_date;
}

// ---------- Return to vendor ----------

#[derive(Default)]
struct ReturnEditor {
    lines: Vec<Line>,
    vendors: Vec<Vendor>,
    model: Rc<VecModel<StockLine>>,
}

fn return_totals(ctx: &Shared, r: &ReturnEditor, rebuild: bool) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let company_state = ctx.store.borrow().company().map(|c| c.state_code).unwrap_or_default();
    let vendor_state = r.vendors.get(s.get_r_vendor().max(0) as usize).map(|v| v.state_code.clone());
    let supply = SupplyKind::between(&company_state, vendor_state.as_deref());
    let res = inputs(&r.lines).and_then(|i| compute_purchase(&i, supply, BillDiscount::None, Paise::ZERO).map_err(|e| e.to_string()));
    let totals: Vec<Option<Paise>> = match &res {
        Ok((l, _)) => l.iter().map(|x| Some(x.total)).collect(),
        Err(_) => vec![None; r.lines.len()],
    };
    if rebuild {
        r.model.set_vec(r.lines.iter().enumerate().map(|(i, l)| line_row(ctx, i, l, totals[i], ALL)).collect::<Vec<_>>());
        s.set_r_lines(r.model.clone().into());
    } else {
        for (i, t) in totals.iter().enumerate() {
            if let Some(mut row) = r.model.row_data(i) {
                let text = t.map(fmt::money).unwrap_or_else(|| "–".into());
                if row.total != text {
                    let l = &r.lines[i];
                    row.total = text;
                    row.qty = l.qty.clone().into();
                    row.rate = l.rate.clone().into();
                    row.gst = l.gst.clone().into();
                    r.model.set_row_data(i, row);
                }
            }
        }
    }
    match res {
        Ok((_, t)) => {
            s.set_r_total(fmt::money(t.total));
            s.set_r_error("".into());
        }
        Err(e) => {
            s.set_r_total("–".into());
            s.set_r_error(e.into());
        }
    }
}

pub fn wire_returns(ctx: &Shared) {
    let ed: Rc<RefCell<ReturnEditor>> = Rc::new(RefCell::new(ReturnEditor::default()));
    let ui = ctx.ui();
    let s = ui.global::<Stock>();

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_open_return(move || {
        let vendors = c.store.borrow().vendors("").unwrap_or_default();
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_vendors(fmt::strings(vendors.iter().map(|v| v.name.clone())));
        s.set_r_claims_gst(c.store.borrow().company().map(|x| x.scheme.charges_gst()).unwrap_or(true));
        s.set_r_vendor(-1);
        s.set_r_reason("".into());
        s.set_r_search("".into());
        s.set_r_results(fmt::model(vec![]));
        s.set_r_settle(0);
        {
            let mut r = e.borrow_mut();
            r.vendors = vendors;
            r.lines.clear();
        }
        return_totals(&c, &e.borrow(), true);
        go(&c, "stock-return");
    });

    let c = ctx.clone();
    s.on_r_search_changed(move |t| {
        let store = c.store.borrow();
        let found = match store.find_by_code(&t).ok().flatten() {
            Some(v) => vec![v],
            None if t.trim().chars().count() >= 2 => store.search_variants(&t, 60).unwrap_or_default(),
            None => vec![],
        };
        c.ui().global::<Stock>().set_r_results(fmt::model(
            found
                .iter()
                .map(|v| SearchRow {
                    id: v.variant_id as i32,
                    name: v.product_name.clone().into(),
                    detail: [v.size.clone(), v.color.clone(), v.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into(),
                    stock: v.on_hand.to_string().into(),
                    price: fmt::money_short(v.price),
                    low: false,
                })
                .collect(),
        ));
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_r_add(move |vid| {
        if e.borrow().lines.iter().any(|l| l.variant_id == vid as i64) {
            return;
        }
        let Some(mut line) = line_from_variant(&c, vid as i64) else { return };
        // The cost price and GST on that vendor's last bill with it (anyone's if none).
        let vendor = {
            let i = c.ui().global::<Stock>().get_r_vendor();
            if i < 0 { None } else { e.borrow().vendors.get(i as usize).map(|v| v.id) }
        };
        if let Ok(Some((rate, gst))) = c.store.borrow().last_purchase_rate_from(vid as i64, vendor) {
            line.rate = rate.to_plain();
            line.gst = retail_domain::gst::pct(gst);
        }
        e.borrow_mut().lines.push(line);
        let ui = c.ui();
        let s = ui.global::<Stock>();
        s.set_r_search("".into());
        s.set_r_results(fmt::model(vec![]));
        return_totals(&c, &e.borrow(), true);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_r_edit(move |i, field, value| {
        if let Some(l) = e.borrow_mut().lines.get_mut(i as usize) {
            match field.as_str() {
                "qty" => l.qty = value.to_string(),
                "rate" => l.rate = value.to_string(),
                _ => l.gst = value.to_string(),
            }
        }
        return_totals(&c, &e.borrow(), false);
    });

    let (c, e) = (ctx.clone(), ed.clone());
    s.on_r_remove(move |i| {
        {
            let mut r = e.borrow_mut();
            if (i as usize) < r.lines.len() {
                r.lines.remove(i as usize);
            }
        }
        return_totals(&c, &e.borrow(), true);
    });

    let (c, e) = (ctx.clone(), ed);
    s.on_r_post(move || {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let r = e.borrow();
        let Some(vendor) = r.vendors.get(s.get_r_vendor().max(0) as usize).filter(|_| s.get_r_vendor() >= 0) else {
            return s.set_r_error("Choose the vendor".into());
        };
        let lines = match inputs(&r.lines) {
            Ok(i) => r
                .lines
                .iter()
                .zip(i)
                .map(|(l, i)| retail_store::purchase::PurchaseReturnLine { variant_id: l.variant_id, qty: i.qty, rate: i.rate, gst_rate_bps: i.gst_rate_bps })
                .collect::<Vec<_>>(),
            Err(err) => return s.set_r_error(err.into()),
        };
        let refund = match s.get_r_settle() {
            0 => None,
            1 => Some(PaymentMode::Cash),
            _ => Some(PaymentMode::Bank),
        };
        let vendor_id = vendor.id;
        drop(r);
        let user = c.actor();
        let res = c.store.borrow_mut().post_purchase_return(&user, vendor_id, &lines, &s.get_r_reason(), refund);
        match res {
            Ok(res) => {
                go(&c, "stock");
                c.toast(format!("Debit note {} recorded for {}", res.number, res.total.format_inr()), "success");
            }
            Err(err) => s.set_r_error(err.to_string().into()),
        }
    });
}
