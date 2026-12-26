//! New bill: scanner-first counter billing (PRD §11).

mod held;
pub(crate) mod review;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use retail_domain::tags::{looks_scanned, tidy_scan};
use retail_domain::accounting::PaymentMode;
use retail_domain::gst::validate_gstin;
use retail_domain::{Paise, Qty};
use retail_store::StoreError;
use retail_store::catalog::VariantInfo;
use retail_store::parties::normalize_phone;
use retail_store::sales::{APPROVAL_REQUIRED, Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, OwnerOverride, new_client_key};
use slint::{ComponentHandle, SharedString};

use crate::ctx::go;
use crate::{Bill, BillRow, SearchRow, Shared, Suggestion, fmt};

pub const DISCOUNT_REASONS: &[&str] = &[
    "Customer negotiation",
    "Regular customer",
    "End of season",
    "Clearance",
    "Damaged / defective",
    "Promotion",
    "Price match",
    "Owner discretion",
];

#[derive(Default)]
pub struct BillState {
    pub cart: Cart,
    held: Vec<held::Held>,
    request: Option<review::Request>,
    grant: Option<retail_store::sales::review::Grant>,
    review_qr: bool,
    client_key: String,
    flash: i32,
    focus_tick: i32,
    unknown_code: String,
    pub last_sale: Option<FinalizedSale>,
    /// The owner editing a bill already made: it keeps its number (the owner, 2026-11-26).
    editing: Option<Editing>,
    /// The UPI IDs in the counter's "UPI to" menu, default first.
    upi_ids: Vec<i64>,
    /// The customer whose counter card is shown, and its lines.
    card: Option<(i64, retail_store::customers::CounterCard)>,
    /// The customers the customer bar's box matches, as its list shows them.
    cust_found: Vec<retail_store::parties::Customer>,
    /// The line whose discount box is being typed in, and its discount before: a scan that
    /// goes into the box puts it back.
    typing: Option<(usize, CartDiscount)>,
}

pub type State = Rc<RefCell<BillState>>;

/// A bill the owner is editing.
#[derive(Clone)]
pub struct Editing {
    pub invoice_id: i64,
    pub number: String,
    pub paid_before: Paise,
    /// The UPI the old bill's QR asks for and nobody has paid yet.
    pub waiting: Paise,
    pub owner: retail_store::setup::User,
}

/// The exchange credits on the bill that can still be used.
fn bill_credits(ctx: &Shared, cart: &Cart) -> Vec<retail_store::credits::OpenCredit> {
    cart.credits.iter().filter_map(|id| ctx.store.borrow().store_credit(*id).ok()).filter(|c| c.status == "open" && c.left().0 > 0).collect()
}

/// What the customer pays: the bill total less the exchange credit and (when editing) what
/// was paid before. Returns (credit used, paid before counted, to pay).
fn settle(ctx: &Shared, s: &BillState, total: Paise) -> (Paise, Paise, Paise) {
    settle_cart(ctx, &s.cart, s.editing.as_ref(), total)
}

fn settle_cart(ctx: &Shared, cart: &Cart, editing: Option<&Editing>, total: Paise) -> (Paise, Paise, Paise) {
    let available: Paise = bill_credits(ctx, cart).iter().map(|c| c.left()).sum();
    let credit = available.min(total);
    let before = editing.map(|e| e.paid_before).unwrap_or(Paise::ZERO).min(total - credit);
    (credit, before, total - credit - before)
}

fn search_row(v: &VariantInfo) -> SearchRow {
    let mut detail = Vec::new();
    if !v.size.is_empty() {
        detail.push(format!("Size {}", v.size));
    }
    if !v.color.is_empty() {
        detail.push(v.color.clone());
    }
    // A size at two prices is two rows, each sold at its own (PRD §28): the older pieces
    // until they are gone.
    if v.older() {
        detail.push("Older price, until sold".into());
    } else if v.other_prices {
        detail.push("New price".into());
    }
    detail.push(v.sku.clone());
    SearchRow {
        id: v.variant_id as i32,
        name: v.product_name.clone().into(),
        detail: detail.join(" · ").into(),
        stock: v.on_hand.to_string().into(),
        price: fmt::money_short(v.price),
        low: !v.on_hand.is_positive(),
    }
}

fn discount_text(d: CartDiscount) -> String {
    match d {
        CartDiscount::None => String::new(),
        CartDiscount::Percent(bps) => format!("{}%", retail_domain::gst::pct(bps)),
        CartDiscount::Amount(p) => Paise(p).format_inr().trim_end_matches(".00").to_string(),
    }
}

/// `10%`, `12.5 %`, `50`, `₹50` → a line or bill discount.
pub fn parse_discount(text: &str) -> Result<CartDiscount, String> {
    let t = text.trim();
    if t.is_empty() || t == "0" {
        return Ok(CartDiscount::None);
    }
    if let Some(p) = t.strip_suffix('%') {
        let p = p.trim();
        let bps = Paise::parse(p).map_err(|_| "Type a percentage like 10%".to_string())?.0;
        if !(0..=10_000).contains(&bps) {
            return Err("A percentage must be between 0% and 100%".into());
        }
        return Ok(CartDiscount::Percent(bps));
    }
    let amount = Paise::parse(t).map_err(|e| e.to_string())?;
    if amount.is_negative() {
        return Err("A discount cannot be negative".into());
    }
    Ok(CartDiscount::Amount(amount.0))
}

// Capture the actual controls once so a held checkout can be repriced without
// borrowing the next customer's payment or discount fields.
#[derive(Clone)]
struct Form {
    mode: i32,
    /// Part of the bill is paid later: ticked, with what is paid now.
    part_paid: bool,
    paid_now: SharedString,
    cash: SharedString,
    split_cash: SharedString,
    split_upi: SharedString,
    split_card: SharedString,
    upi_id: Option<i64>,
    bill_discount: SharedString,
    discount_open: bool,
    reason: i32,
    walk_in: bool,
    key: String,
}

impl Form {
    fn read(ctx: &Shared, st: &State) -> Self {
        let ui = ctx.ui();
        let b = ui.global::<Bill>();
        Self {
            mode: b.get_pay_mode(), part_paid: b.get_part_paid(), paid_now: b.get_paid_now(), cash: b.get_cash_given(),
            split_cash: b.get_split_cash(), split_upi: b.get_split_upi(), split_card: b.get_split_card(),
            upi_id: chosen_upi(ctx, st), bill_discount: b.get_bill_discount(),
            discount_open: b.get_discount_open(), reason: b.get_reason_index(),
            walk_in: b.get_walk_in(), key: st.borrow().client_key.clone(),
        }
    }

    fn restore(self, ctx: &Shared, st: &State) {
        let ui = ctx.ui();
        let b = ui.global::<Bill>();
        st.borrow_mut().client_key = self.key;
        b.set_pay_mode(self.mode);
        b.set_part_paid(self.part_paid);
        b.set_paid_now(self.paid_now);
        b.set_cash_given(self.cash);
        b.set_split_cash(self.split_cash);
        b.set_split_upi(self.split_upi);
        b.set_split_card(self.split_card);
        let i = self.upi_id.and_then(|id| st.borrow().upi_ids.iter().position(|x| *x == id));
        b.set_upi_index(i.unwrap_or(0) as i32);
        b.set_bill_discount(self.bill_discount);
        b.set_discount_open(self.discount_open);
        b.set_reason_index(self.reason);
        b.set_walk_in(self.walk_in);
    }
}

/// How a bill is paid: the payments applied, the change to give, and the amount left to pay
/// later. Money is left only when Part paid is ticked; it is never ticked by itself, so a
/// number typed wrong never becomes something a customer owes.
fn payments(form: &Form, total: Paise) -> Result<(Vec<(PaymentMode, Paise)>, Paise, Paise), String> {
    let parse = |s: &str| -> Result<Paise, String> {
        if s.trim().is_empty() {
            return Ok(Paise::ZERO);
        }
        let amount = Paise::parse(s).map_err(|e| e.to_string())?;
        if amount.is_negative() { Err("An amount cannot be below zero".into()) } else { Ok(amount) }
    };
    let left = |paid: Paise| format!("{} is left to pay. Tick Part paid if they pay it later.", (total - paid).format_inr());
    let mode = match form.mode {
        1 => PaymentMode::Upi,
        2 => PaymentMode::Card,
        _ => PaymentMode::Cash,
    };
    if form.mode == 3 {
        let parts = [(PaymentMode::Cash, parse(&form.split_cash)?), (PaymentMode::Upi, parse(&form.split_upi)?), (PaymentMode::Card, parse(&form.split_card)?)];
        let paid = parts.iter().map(|(_, a)| *a).sum::<Paise>();
        if paid > total {
            return Err(format!("The payments add up to more than {}", total.format_inr()));
        }
        if paid < total && !form.part_paid {
            return Err(left(paid));
        }
        return Ok((parts.into_iter().filter(|(_, a)| a.0 > 0).collect(), Paise::ZERO, total - paid));
    }
    if form.part_paid {
        let paid = parse(&form.paid_now)?;
        if paid > total {
            return Err(format!("Paid now is more than {}. Take the tick off Part paid if they pay it all.", total.format_inr()));
        }
        return Ok((if paid.0 > 0 { vec![(mode, paid)] } else { vec![] }, Paise::ZERO, total - paid));
    }
    if mode == PaymentMode::Cash && !form.cash.trim().is_empty() {
        let given = parse(&form.cash)?;
        if given < total {
            return Err(left(given));
        }
        return Ok((vec![(mode, total)], given - total, Paise::ZERO));
    }
    Ok((vec![(mode, total)], Paise::ZERO, Paise::ZERO))
}

/// The UPI IDs this person may take money on, for the counter's "UPI to" menu.
fn refresh_upi_choices(ctx: &Shared, st: &State) {
    let user = ctx.actor();
    let choices = ctx.store.borrow().upi_choices(&user).unwrap_or_default();
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let ids: Vec<i64> = choices.iter().map(|u| u.id).collect();
    if ids != st.borrow().upi_ids {
        b.set_upi_index(0);
    }
    b.set_upi_ready(!choices.is_empty());
    b.set_upi_choices(fmt::strings(choices.iter().map(|u| u.label())));
    st.borrow_mut().upi_ids = ids;
}

/// The UPI ID chosen in the "UPI to" menu.
fn chosen_upi(ctx: &Shared, st: &State) -> Option<i64> {
    let i = ctx.ui().global::<Bill>().get_upi_index().max(0) as usize;
    st.borrow().upi_ids.get(i).copied()
}

/// The saved customer on the bill, if any: picked, or found by their mobile number.
fn bill_customer(ctx: &Shared, st: &State) -> Option<i64> {
    let c = st.borrow().cart.customer.clone()?;
    c.id.or_else(|| ctx.store.borrow().customer_by_phone(&c.phone).ok().flatten().map(|x| x.id))
}

/// The counter card for the bill's customer (Customers PRD §4), worked out once per customer.
fn refresh_card(ctx: &Shared, st: &State) {
    let id = bill_customer(ctx, st);
    let cached = st.borrow().card.as_ref().map(|(i, _)| *i);
    if id != cached {
        let card = id.and_then(|i| ctx.store.borrow().counter_card(i).ok().map(|c| (i, c)));
        st.borrow_mut().card = card;
    }
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let s = st.borrow();
    let (lines, ask) = match &s.card {
        Some((_, c)) => (c.lines.iter().map(|l| crate::ListRow { title: l.text.clone().into(), kind: l.kind.clone().into(), ..Default::default() }).collect(), c.ask_offers),
        None => (vec![], false),
    };
    b.set_card_lines(fmt::model(lines));
    b.set_card_ask(ask);
    let owes = id.and_then(|i| ctx.store.borrow().customer(i).ok()).is_some_and(|c| c.dues.0 > 0);
    b.set_card_dues(owes);
}

/// After dues were collected at the counter: the card shows what is left.
pub fn refresh_card_now(ctx: &Shared) {
    let Some(st) = ctx.bill_state.borrow().clone() else { return };
    st.borrow_mut().card = None;
    refresh_card(ctx, &st);
}

/// The whole-bill discount as its box has it (`10%` of the bill, or rupees) goes on the bill,
/// with the reason chosen beside it. What can't be taken off takes none off, and says why.
fn take_bill_discount(ctx: &Shared, st: &State) -> Result<(), String> {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let reason = DISCOUNT_REASONS[b.get_reason_index().max(0) as usize].to_string();
    let subtotal: Paise = {
        let s = st.borrow();
        match ctx.store.borrow().preview_sale(&Cart { bill_discount: 0, ..s.cart.clone() }) {
            Ok(p) => p.totals.net,
            Err(_) => Paise::ZERO,
        }
    };
    let amount = parse_discount(&b.get_bill_discount()).map(|d| match d {
        CartDiscount::None => Paise::ZERO,
        CartDiscount::Percent(bps) => subtotal.mul_bps(bps),
        CartDiscount::Amount(p) => Paise(p),
    });
    let mut s = st.borrow_mut();
    let amount = match amount {
        Ok(a) if a > subtotal => {
            s.cart.bill_discount = 0;
            return Err("The discount is more than the bill".into());
        }
        Ok(a) => a,
        Err(e) => {
            s.cart.bill_discount = 0;
            return Err(e);
        }
    };
    s.cart.bill_discount = amount.0;
    if amount.0 > 0 {
        s.cart.discount_reason = reason;
    }
    Ok(())
}

/// A computer date before the last bill's stops every bill (PRD §24 R4). The app opens on
/// New bill, so it is said here before items are scanned, not only when finishing.
fn show_clock(ctx: &Shared) {
    let note = match ctx.store.borrow().clock_behind().ok().flatten() {
        Some((now, last)) => format!("It says {}, but the last bill was made on {}. Bills cannot be made until the date and time are corrected in the computer's settings.", fmt::date_text(&now), fmt::date_text(&last)),
        None => String::new(),
    };
    ctx.ui().global::<Bill>().set_clock_note(note.into());
}

pub fn refresh(ctx: &Shared, st: &State) {
    // A percentage off the whole bill follows the items as they change.
    {
        let ui = ctx.ui();
        let b = ui.global::<Bill>();
        if b.get_discount_open() && b.get_bill_discount().trim().ends_with('%') {
            let _ = take_bill_discount(ctx, st);
        }
    }
    refresh_upi_choices(ctx, st);
    refresh_card(ctx, st);
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_upi_part(false);
    b.set_left_to_pay("".into());
    b.set_payer_missing(0);
    {
        let mut state = st.borrow_mut();
        if state.grant.as_ref().is_some_and(|g| g.expired() || !g.matches(&state.cart)) { state.grant = None; }
        b.set_approved(state.grant.is_some());
    }
    let s = st.borrow();
    b.set_flash_index(s.flash);
    b.set_focus_tick(s.focus_tick);
    b.set_held_count(ctx.store.borrow().held_bills().map(|h| h.len() as i32).unwrap_or(0));

    match &s.cart.customer {
        Some(c) => {
            b.set_has_customer(true);
            b.set_customer_label(c.name.clone().into());
            let mut d = vec![c.phone.clone()];
            if !c.gstin.is_empty() {
                d.push(format!("GSTIN {}", c.gstin));
            }
            b.set_customer_detail(d.join(" · ").into());
        }
        None => {
            b.set_has_customer(false);
            b.set_customer_label("Walk-in customer".into());
            b.set_customer_detail("".into());
        }
    }

    let store = ctx.store.borrow();
    let shortfalls = store.stock_shortfalls(&s.cart).unwrap_or_default();
    let preview = if s.cart.is_empty() { None } else { Some(store.preview_sale(&s.cart)) };
    let sale = preview.as_ref().and_then(|result| result.as_ref().ok());
    let pricing = sale.and_then(|_| store.sale_pricing().ok());
    let mut has_low_price = false;
    let mut margins = Vec::new();
    let paired = crate::counter::paired(ctx);
    let owner = ctx.is_owner();
    let over_allowance = !owner && retail_store::sales::has_hand_discount(&s.cart) && ctx.user().is_some_and(|user| {
        let limit = store.allowances(&user).map(|a| a.discount_bps).unwrap_or(0);
        retail_store::sales::discount_share(&s.cart) > limit
    });
    // Scheduled sales on today: each line says its sale, or why a matching sale is not on it.
    let sales = if s.cart.is_empty() { vec![] } else { store.sales_on_bill(&s.cart).unwrap_or_default() };
    let mut rows = Vec::with_capacity(s.cart.lines.len());
    for (i, l) in s.cart.lines.iter().enumerate() {
        // A size at two prices says how many pieces are at each, "3 at ₹949 · 6 at ₹1,299"
        // (PRD §28; the user, 2026-12-06), in the chip under the item when nothing else is.
        let mut split = String::new();
        let variant = l.variant_id.and_then(|v| store.variant(v).ok());
        let result = sale.and_then(|p| p.lines.get(i));
        let discounted = result.is_some_and(|r| !r.total_discount().is_zero());
        let guidance = match (&pricing, result, &variant) {
            (Some(policy), Some(r), Some(v)) if paired || discounted => policy.line(l, r, v.unit_cost),
            _ => None,
        };
        if paired { margins.push(guidance); }
        let (name, detail) = match variant {
            Some(v) => {
                let mut d = Vec::new();
                if !v.size.is_empty() {
                    d.push(format!("Size {}", v.size));
                }
                if !v.color.is_empty() {
                    d.push(v.color.clone());
                }
                if v.other_prices {
                    split = fmt::price_split(&store.size_prices(v.variant_id).unwrap_or_default());
                }
                d.push(v.sku.clone());
                (v.product_name, d.join(" · "))
            }
            None => (l.description.clone(), if l.is_service { "Stitching service".into() } else { String::new() }),
        };
        let net = result.map(|r| r.net).unwrap_or_else(|| Qty(l.qty).times(Paise(l.unit_price)));
        let short = l.variant_id.and_then(|v| shortfalls.iter().find(|x| x.variant_id == v));
        let below = guidance.filter(|m| discounted && m.below);
        has_low_price |= below.is_some();
        // Keep the exception at bill level for staff. Flagging a particular line
        // would disclose which item triggered a price check.
        let below = below.filter(|_| owner);
        rows.push(BillRow {
            index: i as i32,
            name: name.into(),
            detail: detail.into(),
            qty: Qty(l.qty).to_string().into(),
            price: fmt::money_short(Paise(l.unit_price)),
            discount: discount_text(l.discount).into(),
            amount: fmt::money(net),
            // An employee never sees the safe price or the shop's cost in a number (Users and
            // Access PRD §7).
            note: match (short, below, sales.get(i)) {
                // Only the reason: the banner under the list says the owner's PIN is needed.
                (Some(x), _, _) if !x.on_hand.is_positive() => "None in stock".to_string(),
                (Some(x), _, _) => format!("Only {} in stock", x.on_hand),
                (None, Some(b), _) => format!("Below safe price {}", b.floor.format_inr()),
                (None, None, Some(sale)) if !owner && sale.note.contains("safe price") => "Offer unavailable".to_string(),
                (None, None, Some(sale)) if !sale.note.is_empty() => sale.note.clone(),
                _ => split,
            }
            .into(),
            warn: short.is_some() || below.is_some(),
            sale: short.is_none() && below.is_none() && sales.get(i).is_some_and(|x| x.applied.is_some()),
            service: l.is_service,
        });
    }
    // The lines stay the same rows while only their numbers change, so a quantity or discount
    // box keeps the keyboard after Enter or an arrow key (Nav).
    b.set_rows(fmt::keep_rows(b.get_rows(), rows));
    let items: Qty = s.cart.lines.iter().map(|l| Qty(l.qty)).sum();
    b.set_item_count(items.to_string().into());

    let mut message = String::new();
    let mut can_finish = !s.cart.is_empty();
    // The GST lines follow the shop's scheme on an empty bill too (the user, 2026-11-30: a new
    // bill under Composition showed CGST and SGST until the first item).
    b.set_charges_gst(ctx.store.borrow().company().map(|c| c.scheme.charges_gst()).unwrap_or(true));
    match &preview {
        Some(Ok(p)) => {
            let t = &p.totals;
            b.set_gross(fmt::money(t.gross));
            b.set_discount(if t.discount.is_zero() { "–".into() } else { format!("−{}", t.discount.format_inr()).into() });
            b.set_taxable(fmt::money(t.taxable));
            b.set_cgst(fmt::money(t.cgst));
            b.set_sgst(fmt::money(t.sgst));
            b.set_igst(fmt::money(t.igst));
            b.set_inter_state(!t.igst.is_zero());
            b.set_round_off(fmt::money(t.round_off));
            let (credit, before, to_pay) = settle(ctx, &s, t.grand_total);
            b.set_total(fmt::money_short(to_pay));
            b.set_new_items_total(fmt::money_short(t.grand_total));
            b.set_credit_applied(if credit.0 > 0 { format!("−{}", credit.format_inr()).into() } else { "".into() });
            b.set_paid_before(if before.0 > 0 { format!("−{}", before.format_inr()).into() } else { "".into() });
            let available: Paise = bill_credits(ctx, &s.cart).iter().map(|c| c.left()).sum();
            let left = available - credit;
            let named = retail_store::sales::names_customer(&s.cart);
            b.set_credit_left(if left.0 > 0 && named {
                format!("{} of the credit stays as {}'s credit for next time.", left.format_inr(), s.cart.customer.as_ref().map(|c| c.name.as_str()).unwrap_or("the customer")).into()
            } else {
                "".into()
            });
            if left.0 > 0 && !named {
                message = format!(
                    "The exchange credit is {} more than this bill. Add items worth {} more, or add the customer's name and mobile to keep it as their credit.",
                    left.format_inr(),
                    left.format_inr()
                );
                can_finish = false;
            }
            if available.0 > 0 && retail_store::sales::has_hand_discount(&s.cart) {
                message = "An exchange bill takes no hand discount. Take the discount off to finish.".into();
                can_finish = false;
            }
            let give_back = s.editing.as_ref().map(|e| e.paid_before - before).unwrap_or(Paise::ZERO);
            match payments(&Form::read(ctx, st), to_pay) {
                Ok((pays, change, due)) => {
                    b.set_upi_part(pays.iter().any(|(m, a)| *m == PaymentMode::Upi && a.0 > 0));
                    b.set_change_text(if give_back.0 > 0 {
                        format!("Give back {} (the bill now costs less than was paid)", give_back.format_inr()).into()
                    } else if change.0 > 0 {
                        format!("Give back {}", change.format_inr()).into()
                    } else {
                        "".into()
                    });
                    b.set_left_to_pay(if due.0 > 0 { fmt::money_short(due) } else { "".into() });
                    // Finish asks who pays the rest: a saved customer, or a name and mobile.
                    b.set_payer_missing(match &s.cart.customer {
                        _ if due.0 <= 0 => 0,
                        None => 1,
                        Some(c) if c.id.is_none() && (c.name.trim().is_empty() || normalize_phone(&c.phone).len() != 10) => 2,
                        Some(_) => 0,
                    });
                }
                Err(e) => {
                    message = e;
                    can_finish = false;
                    b.set_change_text("".into());
                }
            }
        }
        Some(Err(e)) => {
            message = e.to_string();
            can_finish = false;
        }
        None => {
            for set in [Bill::set_gross, Bill::set_taxable, Bill::set_cgst, Bill::set_sgst, Bill::set_igst, Bill::set_round_off] {
                set(&b, "₹0.00".into());
            }
            b.set_discount("–".into());
            b.set_total("₹0".into());
            b.set_change_text("".into());
            b.set_inter_state(false);
        }
    }
    if message.is_empty() && (!shortfalls.is_empty() || has_low_price || over_allowance) {
        b.set_message_kind("warning".into());
        message = if !owner && (over_allowance || has_low_price) {
            APPROVAL_REQUIRED.into()
        } else if !shortfalls.is_empty() && has_low_price {
            "Short stock and below safe price · Owner approval needed".into()
        } else if !shortfalls.is_empty() {
            "Short stock · Owner approval needed".into()
        } else if owner && s.editing.is_none() && retail_store::sales::has_hand_discount(&s.cart) {
            "Below safe price".into()
        } else {
            "Below safe price · Owner approval needed".into()
        };
    } else {
        b.set_message_kind(if can_finish || s.cart.is_empty() { "info".into() } else { "danger".into() });
    }
    if b.get_approved() && can_finish {
        message = if s.grant.as_ref().is_some_and(|g| g.with_qr()) {
            "Owner approved · Print with QR"
        } else {
            "Owner approved · Check payment and finish"
        }.into();
        b.set_message_kind("success".into());
    }
    b.set_message(message.into());
    b.set_can_finish(can_finish);
    let credits = bill_credits(ctx, &s.cart);
    b.set_exchanges(fmt::model(
        credits
            .iter()
            .map(|c| crate::ExchangeRow {
                id: c.id as i32,
                number: c.number.clone().into(),
                from: if c.from_bill.is_empty() { format!("{} · returned without a bill", c.number) } else { format!("{} · from bill {}", c.number, c.from_bill) }.into(),
                items: c.items.clone().into(),
                amount: format!("−{}", c.left().format_inr()).into(),
                can_undo: c.can_undo,
            })
            .collect(),
    ));
    if credits.is_empty() || s.cart.is_empty() {
        b.set_credit_applied("".into());
        b.set_credit_left("".into());
    }
    if s.editing.is_none() || s.cart.is_empty() {
        b.set_paid_before("".into());
    }
    b.set_editing(s.editing.as_ref().map(|e| if e.paid_before.0 > 0 { format!("Editing bill {} · {} paid on it already", e.number, e.paid_before.format_inr()) } else { format!("Editing bill {}", e.number) }).unwrap_or_default().into());
    // The old bill's QR still asks for its old amount, so that paper must not stay out.
    b.set_editing_waiting(s.editing.as_ref().filter(|e| e.waiting.0 > 0).map(|e| fmt::money_short(e.waiting)).unwrap_or_default());
    // The customer's own credit from an earlier exchange, not yet on this bill.
    let theirs: Vec<_> = if s.editing.is_some() {
        vec![]
    } else {
        bill_customer(ctx, st).and_then(|id| ctx.store.borrow().open_credits(Some(id)).ok()).unwrap_or_default().into_iter().filter(|c| !s.cart.credits.contains(&c.id)).collect()
    };
    if paired && review::front(&s).is_none() { crate::counter::publish(ctx, &b, sale, &margins); }
    b.set_customer_credit(if theirs.is_empty() {
        "".into()
    } else {
        let total: Paise = theirs.iter().map(|c| c.left()).sum();
        let numbers: Vec<&str> = theirs.iter().map(|c| c.number.as_str()).collect();
        format!("{} has {} credit from an earlier exchange ({}).", theirs[0].customer_name, total.format_inr(), numbers.join(", ")).into()
    });
}

fn bump_focus(st: &State) {
    st.borrow_mut().focus_tick += 1;
}

/// The keyboard goes back to the scan box, and not where a box was sending it (Nav).
fn stay_on_scan(ctx: &Shared, st: &State) {
    ctx.ui().global::<crate::Nav>().set_target("".into());
    bump_focus(st);
}

/// A barcode scanned while the keyboard was in a quantity or discount box (six or more letters
/// and digits, which no quantity or discount is): the item goes on the bill as if scanned in
/// the scan box, and the box keeps its number.
/// Whether what came into a quantity or discount box is a scan rather than a number.
fn scan_like(text: &str) -> bool {
    let t = &*tidy_scan(text);
    let n = t.chars().count();
    let barcode = n >= 6 && t.chars().all(|c| c.is_ascii_alphanumeric());
    barcode || t.contains("://") || n > 12
}

fn scanned_into_box(ctx: &Shared, st: &State, text: &str) -> bool {
    if !scan_like(text) {
        return false;
    }
    let t = &*tidy_scan(text);
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    // The lines are made again, so the box shows its own number, not the code.
    b.set_rows(fmt::model(vec![]));
    stay_on_scan(ctx, st);
    refresh(ctx, st);
    b.invoke_scan(t.into());
    true
}

fn add_variant(ctx: &Shared, st: &State, v: &VariantInfo) {
    {
        let mut s = st.borrow_mut();
        if let Some(i) = s.cart.lines.iter().position(|l| l.variant_id == Some(v.variant_id) && !l.is_service) {
            s.cart.lines[i].qty += Qty::ONE.0;
            s.flash = i as i32;
        } else {
            s.cart.lines.push(CartLine {
                variant_id: Some(v.variant_id),
                description: v.display_name(),
                hsn: v.hsn.clone(),
                is_service: false,
                unit_price: v.price.0,
                qty: Qty::ONE.0,
                discount: CartDiscount::None,
                rate_override_bps: v.rate_override_bps,
            });
            s.flash = s.cart.lines.len() as i32 - 1;
        }
        s.focus_tick += 1;
    }
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_scan_text("".into());
    b.set_results(fmt::model(vec![]));
    b.set_result_index(0);
    refresh(ctx, st);
    // Clear the highlight after a moment, without moving anything.
    let (c, s2) = (ctx.clone(), st.clone());
    slint::Timer::single_shot(Duration::from_millis(900), move || {
        s2.borrow_mut().flash = -1;
        c.ui().global::<Bill>().set_flash_index(-1);
    });
}

fn reset(ctx: &Shared, st: &State) {
    reset_inputs(ctx, st);
    refresh(ctx, st);
}

fn reset_inputs(ctx: &Shared, st: &State) {
    review::clear(ctx, st, "Cleared");
    {
        let mut s = st.borrow_mut();
        s.cart = Cart::default();
        s.editing = None;
        s.typing = None;
        s.client_key = new_client_key();
        s.focus_tick += 1;
    }
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_scan_text("".into());
    b.set_results(fmt::model(vec![]));
    b.set_part_paid(false);
    b.set_paid_now("".into());
    b.set_cash_given("".into());
    b.set_split_cash("".into());
    b.set_split_upi("".into());
    b.set_split_card("".into());
    b.set_pay_mode(0);
    b.set_bill_discount("".into());
    b.set_discount_open(false);
    b.set_reason_index(0);
    clear_customer_box(&b, st);
    b.set_walk_in(false);
    b.set_ask_who(false);
}

/// The customer bar's box, empty again: no list, no new customer.
fn clear_customer_box(b: &Bill, st: &State) {
    st.borrow_mut().cust_found.clear();
    b.set_cust_search("".into());
    b.set_cust_matches(fmt::model(vec![]));
    b.set_cust_note("".into());
    b.set_cust_new(false);
    b.set_cust_error("".into());
}

/// How a found customer reads in the customer bar's list.
pub(crate) fn customer_choice(c: &retail_store::parties::Customer) -> String {
    if c.phone.is_empty() { c.name.clone() } else { format!("{} · {}", c.name, c.phone) }
}

/// The customer a choice on the customer bar's list names ("Priya Rao · 9845077665"): one of
/// those found, or, should the list have changed meanwhile, the customer with that mobile.
fn chosen_customer(ctx: &Shared, st: &State, value: &str) -> Option<retail_store::parties::Customer> {
    if let Some(x) = st.borrow().cust_found.iter().find(|x| customer_choice(x) == value) {
        return Some(x.clone());
    }
    let phone = normalize_phone(value.rsplit(" · ").next().unwrap_or(""));
    if phone.len() != 10 || !value.contains(" · ") {
        return None;
    }
    ctx.store.borrow().customer_by_phone(&phone).ok().flatten()
}

/// What is typed in the customer bar is a mobile number, or digits scanned there.
pub(crate) fn all_digits(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|ch| ch.is_ascii_digit() || matches!(ch, ' ' | '+' | '-'))
}

/// Puts the customer in Bill's cust- boxes on the bill (the details window, the customer
/// bar's pick and its new customer): their name is needed, the mobile is 10 digits or none,
/// and a GSTIN gives their state. `saved` is the customer picked or already on the bill, kept
/// when no mobile says otherwise: a saved customer may have none, and is still that customer.
/// False with the reason in `cust-error`.
fn use_customer(ctx: &Shared, st: &State, saved: Option<i64>) -> bool {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let phone = normalize_phone(&b.get_cust_phone());
    let name = b.get_cust_name().trim().to_string();
    let gstin = b.get_cust_gstin().trim().to_ascii_uppercase();
    if name.is_empty() {
        b.set_cust_error("Enter the customer's name".into());
        return false;
    }
    if !phone.is_empty() && phone.len() != 10 {
        b.set_cust_error("Enter a 10-digit mobile number".into());
        return false;
    }
    let state = if gstin.is_empty() {
        String::new()
    } else {
        match validate_gstin(&gstin) {
            Ok(st) => st,
            Err(e) => {
                b.set_cust_error(e.into());
                return false;
            }
        }
    };
    let existing = if phone.len() == 10 { ctx.store.borrow().customer_by_phone(&phone).ok().flatten() } else { None };
    let id = existing.map(|e| e.id).or(saved);
    st.borrow_mut().cart.customer = Some(CartCustomer { id, name, phone, gstin, state_code: state });
    b.set_customer_open(false);
    clear_customer_box(&b, st);
    b.set_walk_in(false);
    b.set_ask_who(false);
    stay_on_scan(ctx, st);
    bump_focus(st);
    refresh(ctx, st);
    true
}

/// A customer found in the customer bar goes on the bill.
fn pick_customer(ctx: &Shared, st: &State, c: &retail_store::parties::Customer) {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_cust_phone(c.phone.clone().into());
    b.set_cust_name(c.name.clone().into());
    b.set_cust_gstin(c.gstin.clone().into());
    use_customer(ctx, st, Some(c.id));
}

fn checkout(ctx: &Shared, st: &State, cart: &Cart, with_qr: bool) -> Result<(Checkout, Paise), String> {
    checkout_form(ctx, &Form::read(ctx, st), cart, st.borrow().editing.as_ref(), with_qr)
}

fn checkout_form(ctx: &Shared, form: &Form, cart: &Cart, editing: Option<&Editing>, with_qr: bool) -> Result<(Checkout, Paise), String> {
    let total = ctx.store.borrow().preview_sale(cart).map_err(|e| e.to_string())?.totals.grand_total;
    let (_, _, to_pay) = settle_cart(ctx, cart, editing, total);
    let (mut pays, change, _) = payments(form, to_pay)?;
    let upi_waiting: Paise = if with_qr { pays.iter().filter(|(m, _)| *m == PaymentMode::Upi).map(|(_, a)| *a).sum() } else { Paise::ZERO };
    if with_qr {
        pays.retain(|(m, _)| *m != PaymentMode::Upi);
    }
    // The store works out the exchange credit and what was paid before.
    let co = Checkout { upi_id: form.upi_id, upi_waiting, payments: pays, client_key: form.key.clone(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    Ok((co, change))
}

/// Finishes the bill. With `with_qr`, the UPI part is printed on the receipt as a QR and
/// waits until the cashier sees it arrive (UPI QR PRD §5.2); otherwise UPI was received.
fn finalize(ctx: &Shared, st: &State, stock_override: Option<OwnerOverride>, with_qr: bool) {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    if !b.get_review_stage().is_empty() { return; }
    let cart = st.borrow().cart.clone();
    let editing = st.borrow().editing.clone();
    let (mut co, change) = match checkout(ctx, st, &cart, with_qr) {
        Ok(parts) => parts,
        Err(e) => return ctx.toast(e, "danger"),
    };
    co.stock_override = stock_override.clone();
    let Some(user) = ctx.user() else { return };
    if let Some(g) = &st.borrow().grant
        && g.with_qr() != with_qr
    {
        return ctx.toast(if with_qr { "Approval is for UPI received" } else { "Approval is for Print with QR" }, "warning");
    }
    let grant = st.borrow_mut().grant.take();
    let reviewed = grant.is_some();
    b.set_approved(false);
    let (result, given_back) = match &editing {
        Some(e) => match ctx.store.borrow_mut().edit_bill(&e.owner, e.invoice_id, &cart, &co, "") {
            Ok(r) => (Ok(r.sale), r.given_back.iter().map(|(_, a)| *a).sum::<Paise>()),
            Err(err) => (Err(err), Paise::ZERO),
        },
        None => {
            let sale = match grant {
                Some(g) if stock_override.is_none() => ctx.store.borrow_mut().finish_reviewed(&user, &cart, &co, g),
                _ => ctx.store.borrow_mut().finish_counter_bill(&user, &cart, &co),
            };
            (sale, Paise::ZERO)
        }
    };
    match result {
        Ok(sale) => {
            let sale = if editing.is_some() { FinalizedSale { number: format!("{} (changed)", sale.number), ..sale } } else { sale };
            b.set_done_number(format!("Bill number {}", sale.number).into());
            b.set_done_total(fmt::money_short(sale.total));
            b.set_done_change(if change.0 > 0 { format!("Give back {}", change.format_inr()).into() } else { "".into() });
            b.set_done_due(if sale.due.0 > 0 { format!("{} left to pay", sale.due.format_inr()).into() } else { "".into() });
            match crate::upi::wait_for_invoice(ctx, sale.invoice_id) {
                Some(w) => {
                    b.set_done_wait_id(w.id as i32);
                    b.set_done_waiting(format!("Waiting for {} by UPI", w.left.format_inr()).into());
                }
                None => {
                    b.set_done_wait_id(0);
                    b.set_done_waiting("".into());
                }
            }
            if given_back.0 > 0 {
                b.set_done_change(format!("Give back {} (the bill now costs less than was paid)", (given_back + change).format_inr()).into());
            }
            let printed = with_qr.then_some(sale.invoice_id);
            st.borrow_mut().last_sale = Some(sale);
            b.set_done_printed(with_qr);
            b.set_finished(true);
            reset(ctx, st);
            crate::home::refresh_badges(ctx);
            crate::upi::refresh_waiting(ctx);
            if let Some(id) = printed {
                crate::print::print_invoice(ctx, id, "thermal");
            }
        }
        Err(StoreError::NeedsApproval(msg)) if stock_override.is_none() => {
            if editing.is_none() && ui.global::<crate::Phones>().get_can_request() {
                st.borrow_mut().review_qr = with_qr;
                b.set_review_message(msg.into());
                b.set_review_stage("choose".into());
            } else {
                review::pin(ctx, st, &msg, with_qr);
            }
        }
        Err(e) => {
            if reviewed { refresh(ctx, st); }
            ctx.error(&e);
        }
    }
}

pub fn wire(ctx: &Shared) -> State {
    let st: State = Rc::new(RefCell::new(BillState { client_key: new_client_key(), flash: -1, ..Default::default() }));
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_reasons(fmt::strings(DISCOUNT_REASONS.iter().map(|s| s.to_string())));

    let s2 = st.clone();
    ctx.on_page("bill", move |c| {
        bump_focus(&s2);
        show_clock(c);
        refresh(c, &s2);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_search_changed(move |text| {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let t = text.trim();
        // Scanners type digits, and long QR codes, very fast; wait for Enter instead of searching
        // each character. A model number of up to 7 digits (4410) is searched (the user,
        // 2026-12-06), but Enter still looks it up as a barcode first: no row is chosen.
        let digits = t.chars().all(|ch| ch.is_ascii_digit());
        if t.chars().count() < 2 || (digits && t.chars().count() > crate::stock::MODEL_DIGITS) || t.contains("://") || t.chars().count() > 40 {
            b.set_results(fmt::model(vec![]));
            return;
        }
        // Every size and colour, not the first thirty (the user, 2026-12-06: size 40 of an item
        // with many sizes never showed).
        let found = c.store.borrow().search_variants(t, 300).unwrap_or_default();
        b.set_results(fmt::model(found.iter().map(search_row).collect()));
        b.set_result_index(if digits { -1 } else { 0 });
        let _ = &s;
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_scan(move |code| {
        let code = tidy_scan(&code);
        if code.is_empty() {
            return;
        }
        let found = c.store.borrow().find_by_code(&code);
        match found {
            Ok(Some(v)) => add_variant(&c, &s, &v),
            Ok(None) => {
                let ui = c.ui();
                let b = ui.global::<Bill>();
                // Not a barcode but a model number that names items: one goes on the bill, more
                // stay listed to choose from.
                if code.chars().all(|ch| ch.is_ascii_digit()) && code.chars().count() <= crate::stock::MODEL_DIGITS {
                    let found = c.store.borrow().search_variants(&code, 30).unwrap_or_default();
                    if let [v] = found.as_slice() {
                        add_variant(&c, &s, v);
                        return;
                    }
                    if !found.is_empty() {
                        b.set_result_index(0);
                        return;
                    }
                }
                // A barcode or a maker's QR code the shop does not have yet: offer to keep it.
                if (code.chars().all(|ch| ch.is_ascii_alphanumeric()) && code.len() >= 6) || looks_scanned(&code) {
                    s.borrow_mut().unknown_code = code.clone();
                    b.set_unknown_code(fmt::short_code(&code).into());
                    b.set_unknown_search("".into());
                    b.set_unknown_results(fmt::model(vec![]));
                    b.set_unknown_open(true);
                    b.set_scan_text("".into());
                } else {
                    c.toast(format!("No item matches \"{code}\". Try fewer letters, or check the spelling."), "danger");
                }
            }
            Err(e) => c.error(&e),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_pick_result(move |id| {
        let v = c.store.borrow().variant(id as i64);
        match v {
            Ok(v) => add_variant(&c, &s, &v),
            Err(e) => c.error(&e),
        }
    });

    // The quantity box: Enter or an arrow key keeps the number, and the keyboard goes where the
    // box said (Nav), or back to the scan box when the line is gone.
    let (c, s) = (ctx.clone(), st.clone());
    b.on_set_qty(move |idx, text| {
        if scanned_into_box(&c, &s, &text) {
            return;
        }
        match Qty::parse(&text) {
            Ok(q) if q.is_positive() => {
                if let Some(l) = s.borrow_mut().cart.lines.get_mut(idx as usize) {
                    if q.0 < l.qty {
                        note_removed(&c, l, Qty(l.qty - q.0));
                    }
                    l.qty = q.0;
                }
            }
            Ok(_) => {
                {
                    let mut b = s.borrow_mut();
                    if (idx as usize) < b.cart.lines.len() {
                        let gone = b.cart.lines.remove(idx as usize);
                        note_removed(&c, &gone, Qty(gone.qty));
                    }
                }
                stay_on_scan(&c, &s);
            }
            Err(e) => {
                // The keyboard stays in the box to put it right.
                c.ui().global::<crate::Nav>().set_target("".into());
                c.toast(e.to_string(), "danger");
            }
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_step_qty(move |idx, delta| {
        {
            let mut b = s.borrow_mut();
            if let Some(l) = b.cart.lines.get_mut(idx as usize) {
                let next = l.qty + delta as i64 * 1000;
                if next < l.qty {
                    note_removed(&c, l, Qty(l.qty - next.max(0)));
                }
                if next <= 0 {
                    b.cart.lines.remove(idx as usize);
                } else {
                    l.qty = next;
                }
            }
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_set_discount(move |idx, text| {
        let before = s.borrow_mut().typing.take();
        if scan_like(&text)
            && let Some((i, d)) = before
            && let Some(l) = s.borrow_mut().cart.lines.get_mut(i)
        {
            // A scan is not a discount: the line keeps what it had before the box was typed in.
            l.discount = d;
        }
        if scanned_into_box(&c, &s, &text) {
            return;
        }
        match parse_discount(&text) {
            Ok(d) => {
                if let Some(l) = s.borrow_mut().cart.lines.get_mut(idx as usize) {
                    l.discount = d;
                }
                if d != CartDiscount::None {
                    let ui = c.ui();
                    let b = ui.global::<Bill>();
                    if s.borrow().cart.discount_reason.is_empty() {
                        s.borrow_mut().cart.discount_reason = DISCOUNT_REASONS[b.get_reason_index().max(0) as usize].into();
                    }
                }
            }
            Err(e) => {
                c.ui().global::<crate::Nav>().set_target("".into());
                c.toast(e, "danger");
            }
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_typing_discount(move |idx, text| {
        // What is typed counts at once: the line's amount and To pay follow it, and it is
        // kept however the box is left, by Enter, a click elsewhere, or Tab (the user's dad,
        // 2026-12-07: a discount typed and then a click elsewhere was not taken off). A
        // mistake is said on leaving the box (`set-discount`).
        {
            let mut st = s.borrow_mut();
            let i = idx as usize;
            let Some(now) = st.cart.lines.get(i).map(|l| l.discount) else { return };
            if !matches!(st.typing, Some((j, _)) if j == i) {
                st.typing = Some((i, now));
            }
            let before = st.typing.map_or(now, |(_, d)| d);
            // A scan going into the box is not a discount; half-typed text keeps the one before.
            let d = if scan_like(&text) { before } else { parse_discount(&text).unwrap_or(before) };
            if d == now {
                return;
            }
            st.cart.lines[i].discount = d;
            if d != CartDiscount::None && st.cart.discount_reason.is_empty() {
                let ui = c.ui();
                let b = ui.global::<Bill>();
                st.cart.discount_reason = DISCOUNT_REASONS[b.get_reason_index().max(0) as usize].into();
            }
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_remove(move |idx| {
        {
            let mut b = s.borrow_mut();
            b.typing = None;
            if (idx as usize) < b.cart.lines.len() {
                let gone = b.cart.lines.remove(idx as usize);
                note_removed(&c, &gone, Qty(gone.qty));
            }
        }
        bump_focus(&s);
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_clear(move || {
        reset(&c, &s);
        c.toast("Bill cleared", "success");
    });

    let (c, s) = (ctx.clone(), st.clone());
    // Cash given only changes the change due. The net tender is still the bill total.
    b.on_cash_changed(move || refresh(&c, &s));

    let (c, s) = (ctx.clone(), st.clone());
    b.on_payment_changed(move || {
        s.borrow_mut().grant = None;
        refresh(&c, &s);
    });

    // Cash typed below the total is what is paid now, so ticking Part paid keeps it, and
    // taking the tick off puts it back.
    let c = ctx.clone();
    b.on_part_paid_changed(move || {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let (on, mode) = (b.get_part_paid(), b.get_pay_mode());
        let typed = if on { b.get_cash_given() } else { b.get_paid_now() };
        b.set_paid_now(if on && mode == 0 { typed.clone() } else { "".into() });
        b.set_cash_given(if !on && mode == 0 { typed } else { "".into() });
        b.invoke_payment_changed();
    });

    // The whole-bill discount counts as it is typed, with no Apply button (the user,
    // 2026-12-07: "it should apply automatically when value is added"); a mistake is said
    // on Enter or on leaving the box, and Enter takes the keyboard back to the scan box.
    let (c, s) = (ctx.clone(), st.clone());
    b.on_typing_bill_discount(move || {
        let _ = take_bill_discount(&c, &s);
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_check_bill_discount(move || {
        if let Err(e) = take_bill_discount(&c, &s) {
            c.toast(e, "danger");
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_apply_discount(move || {
        match take_bill_discount(&c, &s) {
            Ok(()) => bump_focus(&s),
            Err(e) => c.toast(e, "danger"),
        }
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    review::wire(ctx, &st);
    b.on_finish(move || finalize(&c, &s, None, false));

    let (c, s) = (ctx.clone(), st.clone());
    b.on_print_with_qr(move || finalize(&c, &s, None, true));

    let (c, s) = (ctx.clone(), st.clone());
    b.on_show_qr(move || {
        let cart = s.borrow().cart.clone();
        let total = match c.store.borrow().preview_sale(&cart) {
            Ok(p) => p.totals.grand_total,
            Err(e) => return c.error(&e),
        };
        let (_, _, to_pay) = settle(&c, &s.borrow(), total);
        let upi: Paise = match payments(&Form::read(&c, &s), to_pay) {
            Ok((pays, _, _)) => pays.iter().filter(|(m, _)| *m == PaymentMode::Upi).map(|(_, a)| *a).sum(),
            Err(e) => return c.toast(e, "danger"),
        };
        let shop = c.store.borrow().company().map(|co| co.name).unwrap_or_default();
        let req = c.store.borrow().upi_request_for(chosen_upi(&c, &s), upi, &format!("Bill at {shop}"), "");
        match req {
            Ok(Some(req)) => crate::upi::show_qr(
                &c,
                &req,
                "counter",
                "Customer scans to pay",
                "Turn the screen to the customer. When the money shows on the shop's phone (the bank's app or SMS), not the customer's, press UPI received.",
            ),
            Ok(None) => c.toast("Set up the shop's UPI ID in Settings first", "danger"),
            Err(e) => c.error(&e),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    ui.global::<crate::Upi>().on_qr_finish(move || {
        c.ui().global::<crate::Upi>().set_qr_open(false);
        finalize(&c, &s, None, false);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_new_bill(move || {
        c.ui().global::<Bill>().set_finished(false);
        reset(&c, &s);
    });

    held::wire(ctx, &st);

    // Dues collected from the counter card, in the same window as Customers (§6.1).
    let (c, s) = (ctx.clone(), st.clone());
    b.on_card_collect(move || {
        if let Some(id) = bill_customer(&c, &s) {
            c.ui().global::<crate::People>().invoke_collect(id as i32);
        }
    });

    // Customer
    let (c, s) = (ctx.clone(), st.clone());
    b.on_open_customer(move || {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let cur = s.borrow().cart.customer.clone().unwrap_or_default();
        b.set_cust_phone(cur.phone.into());
        b.set_cust_name(cur.name.into());
        b.set_cust_gstin(cur.gstin.into());
        b.set_cust_error("".into());
        b.set_cust_found("".into());
        b.set_customer_open(true);
        if b.get_payer_missing() == 2 {
            b.set_cust_error(format!("{} is left to pay. Their mobile number is needed.", b.get_left_to_pay()).into());
        }
    });

    let c = ctx.clone();
    b.on_customer_phone_changed(move |phone| {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let p = normalize_phone(&phone);
        if p.len() == 10 {
            if let Ok(Some(cust)) = c.store.borrow().customer_by_phone(&p) {
                b.set_cust_name(cust.name.clone().into());
                b.set_cust_gstin(cust.gstin.clone().into());
                let mut note = "Existing customer".to_string();
                if cust.dues.0 > 0 {
                    note.push_str(&format!(" · owes {}", cust.dues.format_inr()));
                }
                if cust.advance.0 > 0 {
                    note.push_str(&format!(" · stitching advance {}", cust.advance.format_inr()));
                }
                b.set_cust_found(note.into());
                return;
            }
        }
        b.set_cust_found("".into());
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_save(move || {
        // The same person with a detail changed, unless the name says it is someone else.
        let ui = c.ui();
        let name = ui.global::<Bill>().get_cust_name();
        let saved = s.borrow().cart.customer.as_ref().filter(|x| x.name.trim().eq_ignore_ascii_case(name.trim())).and_then(|x| x.id);
        let saved = saved.filter(|id| c.store.borrow().customer(*id).is_ok_and(|x| x.phone.is_empty()));
        use_customer(&c, &s, saved);
    });

    // The customer bar (the user, 2026-12-01): typing finds customers by mobile or name; a
    // whole mobile no customer has offers to add them there with a name.
    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_typed(move |text| {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let t = text.trim();
        b.set_cust_error("".into());
        if t.is_empty() {
            clear_customer_box(&b, &s);
            return;
        }
        // A choice taken from the list comes here first, just before `customer-picked`: it is
        // no new search, and searching for it would empty the list the pick is looked up in
        // (the shop, 2026-12-03: a customer picked from the list never went on the bill, so
        // Finish and Print with QR kept asking who the bill was for).
        if s.borrow().cust_found.iter().any(|x| customer_choice(x) == t) {
            return;
        }
        let digits = all_digits(t);
        let search = if digits { normalize_phone(t) } else { t.to_string() };
        let found: Vec<_> = c.store.borrow().customers(&search).unwrap_or_default().into_iter().take(6).collect();
        b.set_cust_matches(fmt::model(
            found.iter().map(|x| Suggestion { value: customer_choice(x).into(), note: if x.dues.0 > 0 { format!("owes {}", x.dues.format_inr()).into() } else { "".into() } }).collect(),
        ));
        let whole = digits && search.len() == 10;
        let new = whole && !found.iter().any(|x| x.phone == search);
        b.set_cust_new(new);
        if new {
            b.set_cust_phone(search.clone().into());
            b.set_cust_gstin("".into());
        }
        b.set_cust_note(if !found.is_empty() || new {
            "".into()
        } else if digits {
            "No customer has this number yet. Type all 10 digits to add them.".into()
        } else {
            "No customer by this name. Type their mobile number to add them.".into()
        });
        s.borrow_mut().cust_found = found;
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_picked(move |value| {
        if let Some(x) = chosen_customer(&c, &s, &value) {
            pick_customer(&c, &s, &x);
        }
    });

    // Enter in the customer bar's box: a mobile already known puts that customer on the bill,
    // a new one goes on to their name, and part of a name only one customer has takes them.
    // Digits that are no mobile were scanned there: they go on the bill as an item.
    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_enter(move |text| {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        let t = text.trim().to_string();
        if t.is_empty() {
            return;
        }
        if let Some(x) = chosen_customer(&c, &s, &t) {
            pick_customer(&c, &s, &x);
            return;
        }
        let digits = all_digits(&t);
        let phone = normalize_phone(&t);
        if digits && phone.len() == 10 {
            let known = c.store.borrow().customer_by_phone(&phone).ok().flatten();
            match known {
                Some(x) => pick_customer(&c, &s, &x),
                None => ui.global::<crate::Nav>().invoke_go("bill-cust-name".into()),
            }
            return;
        }
        let only = {
            let st = s.borrow();
            if st.cust_found.len() == 1 { st.cust_found.first().cloned() } else { None }
        };
        if let Some(x) = only {
            pick_customer(&c, &s, &x);
        } else if digits {
            clear_customer_box(&b, &s);
            stay_on_scan(&c, &s);
            b.invoke_scan(t.into());
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_add(move || {
        use_customer(&c, &s, None);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_card_offers(move |yes| {
        let Some(id) = bill_customer(&c, &s) else { return };
        let user = c.actor();
        let r = c.store.borrow_mut().set_offers(&user, id, yes);
        match r {
            Ok(()) => c.toast(if yes { "Noted: OK to send offers" } else { "Noted: no offers" }, "success"),
            Err(e) => c.error(&e),
        }
        s.borrow_mut().card = None;
        bump_focus(&s);
        refresh(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_customer_walkin(move || {
        s.borrow_mut().cart.customer = None;
        c.ui().global::<Bill>().set_customer_open(false);
        bump_focus(&s);
        refresh(&c, &s);
    });

    // Unknown barcode
    let c = ctx.clone();
    b.on_unknown_search_changed(move |t| {
        let found = if t.trim().len() < 2 { vec![] } else { c.store.borrow().search_variants(&t, 12).unwrap_or_default() };
        c.ui().global::<Bill>().set_unknown_results(fmt::model(found.iter().map(search_row).collect()));
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_unknown_attach(move |vid| {
        let code = s.borrow().unknown_code.clone();
        let user = c.actor();
        let r = c.store.borrow_mut().attach_barcode(&user, vid as i64, &code);
        match r {
            Ok(()) => {
                c.ui().global::<Bill>().set_unknown_open(false);
                if let Ok(v) = c.store.borrow().variant(vid as i64) {
                    drop(v.clone());
                }
                let v = c.store.borrow().variant(vid as i64);
                if let Ok(v) = v {
                    add_variant(&c, &s, &v);
                }
                c.toast("Barcode saved. It will scan straight away next time.", "success");
            }
            Err(e) => c.error(&e),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_unknown_new_product(move || {
        let code = s.borrow().unknown_code.clone();
        c.ui().global::<Bill>().set_unknown_open(false);
        let open = move |c: &Shared, by_owner: Option<retail_store::setup::User>| {
            *c.product_by_owner.borrow_mut() = by_owner;
            *c.pending_barcode.borrow_mut() = Some(code);
            c.return_to_bill.set(true);
            go(c, "product-new");
        };
        // Without the allowance the owner approves this one product (Users and Access PRD §5.3).
        if crate::access::may(&c, retail_store::people::Allow::AddProducts) {
            open(&c, None);
        } else {
            c.ask_owner_pin("Owner approval to add a new product", "", move |c2, owner, _| open(c2, Some(owner)));
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_print(move |kind| {
        let sale = s.borrow().last_sale.clone();
        if let Some(sale) = sale {
            crate::print::print_invoice(&c, sale.invoice_id, &kind);
            c.ui().global::<Bill>().set_done_printed(true);
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_share(move || {
        let sale = s.borrow().last_sale.clone();
        if let Some(sale) = sale {
            crate::print::save_invoice_pdf(&c, sale.invoice_id);
        }
    });

    st
}

/// Pieces taken off the bill before it is finished, recorded with who (Users and Access PRD
/// §11); a bill cleared or held is not counted.
fn note_removed(ctx: &Shared, line: &CartLine, qty: Qty) {
    if let Some(u) = ctx.user() {
        let _ = ctx.store.borrow().note_line_removed(&u, line, qty);
    }
}

/// When the app locks: the bill being made is held under `by`'s name and the counter cleared,
/// with its windows closed. Returns whether there was a bill to hold.
pub fn hold_at_lock(ctx: &Shared, st: &State, by: &retail_store::setup::User) -> bool {
    review::lock(ctx, st);
    let cart = st.borrow().cart.clone();
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_customer_open(false);
    b.set_unknown_open(false);
    b.set_held_open(false);
    ui.global::<crate::Upi>().set_qr_open(false);
    b.set_finished(false);
    if cart.is_empty() {
        return false;
    }
    let r = ctx.store.borrow_mut().hold_bill_at_lock(by, &cart);
    match r {
        Ok(_) => {
            reset(ctx, st);
            true
        }
        // Kept on the counter rather than lost.
        Err(_) => false,
    }
}

/// Adds a just-created product to the bill (unknown-barcode → new product flow).
pub fn add_after_new_product(ctx: &Shared, st: &State, variant_id: i64) {
    let v = ctx.store.borrow().variant(variant_id);
    if let Ok(v) = v {
        add_variant(ctx, st, &v);
    }
}

/// Replaces the bill on screen with `cart` (a cancelled bill made again). A bill already
/// being made is held first; returns whether one was.
pub fn load_cart(ctx: &Shared, st: &State, cart: retail_store::sales::Cart) -> bool {
    let current = st.borrow().cart.clone();
    let held = !current.is_empty();
    if held {
        let _ = ctx.store.borrow_mut().hold_bill(&ctx.actor(), "", &current);
    }
    // Nothing typed for the bill before (its payment, its discount) is left on this one.
    reset_inputs(ctx, st);
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    if cart.bill_discount > 0 {
        b.set_bill_discount(discount_text(CartDiscount::Amount(cart.bill_discount)).into());
        b.set_discount_open(true);
        b.set_reason_index(DISCOUNT_REASONS.iter().position(|r| *r == cart.discount_reason).unwrap_or(0) as i32);
    }
    st.borrow_mut().cart = cart;
    b.set_finished(false);
    refresh(ctx, st);
    held
}

/// Puts an exchange credit on the bill being made. Hand discounts come off: an exchange bill
/// takes none (the owner, 2026-11-26).
pub fn add_credit(ctx: &Shared, st: &State, credit_id: i64) {
    let mut dropped = false;
    {
        let mut s = st.borrow_mut();
        if !s.cart.credits.contains(&credit_id) {
            s.cart.credits.push(credit_id);
        }
        // The credit's customer comes onto a bill that has none yet.
        if s.cart.customer.is_none() {
            if let Ok(cr) = ctx.store.borrow().store_credit(credit_id) {
                if cr.customer_id.is_some() {
                    s.cart.customer = Some(CartCustomer { id: cr.customer_id, name: cr.customer_name.clone(), phone: cr.customer_phone.clone(), ..Default::default() });
                }
            }
        }
        if s.cart.bill_discount > 0 {
            s.cart.bill_discount = 0;
            dropped = true;
        }
        for l in &mut s.cart.lines {
            if l.discount != CartDiscount::None {
                l.discount = CartDiscount::None;
                dropped = true;
            }
        }
        s.focus_tick += 1;
    }
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    b.set_finished(false);
    b.set_bill_discount("".into());
    b.set_discount_open(false);
    if dropped {
        ctx.toast("The discount came off: an exchange bill takes no hand discount", "info");
    }
    refresh(ctx, st);
}

/// New bill for a customer, from their page (the user, 2026-11-27: easier to use): an empty
/// bill, or one being made with no customer yet, gets them. A bill being made for someone else
/// is left as it is; the error says so.
pub fn start_for_customer(ctx: &Shared, st: &State, customer_id: i64) -> Result<(), String> {
    let c = ctx.store.borrow().customer(customer_id).map_err(|e| e.to_string())?;
    {
        let mut s = st.borrow_mut();
        if let Some(e) = &s.editing {
            return Err(format!("Bill {} is being edited. Save or drop the changes on New bill first.", e.number));
        }
        match &s.cart.customer {
            Some(other) if !s.cart.lines.is_empty() && other.id != Some(customer_id) && !(other.id.is_none() && other.phone == c.phone) => {
                let who = if other.name.trim().is_empty() { "another customer".to_string() } else { other.name.clone() };
                return Err(format!("A bill is being made for {who}. Finish it or hold it on New bill first."));
            }
            _ => {}
        }
        s.cart.customer = Some(CartCustomer { id: Some(c.id), name: c.name, phone: c.phone, gstin: c.gstin, state_code: c.state_code });
    }
    bump_focus(st);
    refresh(ctx, st);
    Ok(())
}

/// Opens a bill on New bill for the owner to change; it keeps its number. A bill already being
/// made is held first; returns whether one was. How it was paid is kept: money left to pay
/// stays left to pay, never cash received, and a UPI bill keeps its UPI ID. A bill whose QR
/// nobody has paid yet opens with that UPI chosen again, to print a new QR.
pub fn start_edit(ctx: &Shared, st: &State, invoice_id: i64, owner: retail_store::setup::User) -> Result<bool, String> {
    let check = ctx.store.borrow().edit_check(invoice_id).map_err(|e| e.to_string())?;
    if let Some(why) = check.blocked {
        return Err(why);
    }
    let cart = ctx.store.borrow().cart_for_edit(invoice_id).map_err(|e| e.to_string())?;
    let doc = ctx.store.borrow().invoice(invoice_id).map_err(|e| e.to_string())?;
    let held = load_cart(ctx, st, cart);
    let last = doc.parts.last().map(|p| (p.mode, p.upi_id)).or_else(|| doc.carried.first().map(|c| (c.0, c.1)));
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let last = if check.waiting.0 > 0 { Some((PaymentMode::Upi, check.waiting_upi)) } else { last };
    if let Some((PaymentMode::Upi, id)) = last {
        b.set_pay_mode(1);
        let i = id.and_then(|id| st.borrow().upi_ids.iter().position(|x| *x == id));
        b.set_upi_index(i.unwrap_or(0) as i32);
    }
    keep_rest_left(&b, doc.due, check.waiting);
    st.borrow_mut().editing = Some(Editing { invoice_id, number: check.number, paid_before: check.paid_before, waiting: check.waiting, owner });
    refresh(ctx, st);
    Ok(held)
}

/// A bill being edited with money left to pay: its QR's amount is asked for again, and the
/// rest stays left.
fn keep_rest_left(b: &Bill, due: Paise, waiting: Paise) {
    if due.0 > 0 {
        b.set_part_paid(true);
        b.set_paid_now(if waiting.0 > 0 { waiting.to_plain() } else { String::new() }.into());
    }
}

/// The bill being edited changed elsewhere: its QR was paid or given up, or its customer
/// changed (`moved`). The edit goes on from what the bill is now, or finishing it would count
/// that money twice, or give the bill back to the customer it had.
pub fn edited_elsewhere(ctx: &Shared, moved: bool) {
    let Some(st) = ctx.bill_state.borrow().clone() else { return };
    let Some(e) = st.borrow().editing.clone() else { return };
    let (check, cart, doc) = {
        let store = ctx.store.borrow();
        let (Ok(check), Ok(cart), Ok(doc)) = (store.edit_check(e.invoice_id), store.cart_for_edit(e.invoice_id), store.invoice(e.invoice_id)) else { return };
        (check, cart, doc)
    };
    {
        let mut s = st.borrow_mut();
        if moved || s.cart.customer.is_none() {
            s.cart.customer = cart.customer;
        }
        s.editing = Some(Editing { paid_before: check.paid_before, waiting: check.waiting, ..e.clone() });
    }
    if check.paid_before != e.paid_before || check.waiting != e.waiting {
        keep_rest_left(&ctx.ui().global::<Bill>(), doc.due, check.waiting);
    }
    refresh(ctx, &st);
}

pub fn wire_credit(ctx: &Shared, st: &State) {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let (c, s) = (ctx.clone(), st.clone());
    b.on_undo_exchange(move |id| {
        let r = c.store.borrow_mut().undo_exchange(&c.actor(), id as i64);
        match r {
            Ok(number) => {
                s.borrow_mut().cart.credits.retain(|x| *x != id as i64);
                refresh(&c, &s);
                crate::returns::refresh_credits(&c);
                c.toast(format!("Exchange {number} undone: the items are the customer's again, as on their bill"), "success");
            }
            Err(e) => c.error(&e),
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    b.on_remove_credit(move |id| {
        let number = c.store.borrow().store_credit(id as i64).map(|x| x.number).unwrap_or_default();
        s.borrow_mut().cart.credits.retain(|x| *x != id as i64);
        refresh(&c, &s);
        c.toast(format!("{number} is off this bill. Its credit waits on Returns & exchanges"), "info");
    });
    let (c, s) = (ctx.clone(), st.clone());
    b.on_use_customer_credit(move || {
        let Some(id) = bill_customer(&c, &s) else { return };
        let theirs = c.store.borrow().open_credits(Some(id)).unwrap_or_default();
        for cr in theirs {
            add_credit(&c, &s, cr.id);
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    b.on_stop_editing(move || {
        let number = s.borrow().editing.as_ref().map(|e| e.number.clone()).unwrap_or_default();
        reset(&c, &s);
        c.toast(format!("Bill {number} stays as it was"), "info");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(mode: i32, part_paid: bool, paid_now: &str, cash: &str, split: [&str; 3]) -> Form {
        let [c, u, k] = split;
        Form {
            mode, part_paid, paid_now: paid_now.into(), cash: cash.into(), split_cash: c.into(), split_upi: u.into(), split_card: k.into(),
            upi_id: None, bill_discount: "".into(), discount_open: false, reason: 0, walk_in: false, key: "k".into(),
        }
    }

    /// Money is left only with the tick, never more than the bill, and an amount below zero is
    /// refused in every box: it would show more left than the bill comes to.
    #[test]
    fn what_is_paid_and_left_never_passes_the_bill() {
        let rs = Paise::from_rupees;
        let pay = |f: Form| payments(&f, rs(1_000));
        assert_eq!(pay(form(0, true, "500", "", ["", "", ""])), Ok((vec![(PaymentMode::Cash, rs(500))], Paise::ZERO, rs(500))));
        assert_eq!(pay(form(1, true, "", "", ["", "", ""])), Ok((vec![], Paise::ZERO, rs(1_000))));
        assert_eq!(pay(form(0, false, "", "1200", ["", "", ""])), Ok((vec![(PaymentMode::Cash, rs(1_000))], rs(200), Paise::ZERO)));
        assert!(pay(form(0, false, "", "500", ["", "", ""])).is_err_and(|e| e.contains("Tick Part paid")));
        assert!(pay(form(2, true, "1001", "", ["", "", ""])).is_err());
        for below_zero in [form(0, true, "-500", "", ["", "", ""]), form(0, false, "", "-5", ["", "", ""]), form(3, true, "", "", ["-200", "", "700"])] {
            assert_eq!(pay(below_zero), Err("An amount cannot be below zero".into()));
        }
    }
}
