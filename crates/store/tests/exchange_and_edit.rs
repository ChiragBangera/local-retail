//! Exchange credit kept with its credit note, undoing an exchange, and the owner editing a
//! bill (the owner, 2026-11-26): the credit is saved and shown on the new bill, what the bill
//! does not use stays as the customer's credit, a walk-in must take at least the credit, an
//! exchange bill takes no hand discount, an unused exchange can be undone, and an edited bill
//! keeps its number with only the difference paid or given back.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap(), "books balance");
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv, "stock reconciles");
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.set_return_policy(&owner, 0, 7).unwrap();
    (s, owner)
}

fn product(s: &mut Store, owner: &User, item: &str, price: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                item: item.into(),
                kind: ProductKind::Garment,
                hsn: "620520".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(owner, vid, Qty::units(5), rs(price / 2)).unwrap();
    vid
}

fn line(s: &Store, vid: i64, qty: i64, discount: CartDiscount) -> CartLine {
    let v = s.variant(vid).unwrap();
    CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount, rate_override_bps: None }
}

fn cash(amount: Paise) -> Checkout {
    Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: if amount.0 > 0 { vec![(PaymentMode::Cash, amount)] } else { vec![] }, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO }
}

fn customer() -> Option<CartCustomer> {
    Some(CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() })
}

/// Sells `vid` with a 10% line discount, then exchanges it: returns the credit's id.
fn exchanged(s: &mut Store, owner: &User, vid: i64, who: Option<CartCustomer>) -> (i64, i64) {
    let cart = Cart { lines: vec![line(s, vid, 1, CartDiscount::Percent(1_000))], customer: who, ..Default::default() };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let bill = s.finalize_sale(owner, &cart, &cash(total)).unwrap().invoice_id;
    let l = s.return_info(bill).unwrap().lines[0].line_id;
    let req = ReturnRequest {
        invoice_id: bill,
        lines: vec![(l, Qty::ONE)],
        reason: "Size does not fit".into(),
        destination: Destination::Available,
        settlement: Settlement::ExchangeCredit,
        client_key: new_client_key(),
        late_override: None,
        condition: String::new(),
        responsibility: String::new(),
        claim: String::new(),
    };
    let r = s.post_return(owner, &req).unwrap();
    let c = s.credit_by_number(&r.number).unwrap().expect("the exchange credit is saved");
    (c.id, bill)
}

#[test]
fn exchange_credit_is_saved_and_used_on_the_new_bill() {
    let (mut s, owner) = shop();
    let kurti = product(&mut s, &owner, "Kurti", 640);
    let saree = product(&mut s, &owner, "Saree", 1_200);
    let (credit, first) = exchanged(&mut s, &owner, kurti, None);

    // Saved, with what came back and the bill it came from; the discount is already in it.
    let open = s.open_credits(None).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].left(), open[0].from_bill.is_empty(), open[0].can_undo), (rs(576), false, true));
    assert!(open[0].items.contains("Kurti"), "{}", open[0].items);

    // No hand discount on an exchange bill.
    let mut cart = Cart { lines: vec![line(&s, saree, 1, CartDiscount::Percent(500))], credits: vec![credit], ..Default::default() };
    let err = s.finalize_sale(&owner, &cart, &cash(rs(624))).unwrap_err().to_string();
    assert!(err.contains("no hand discount"), "{err}");

    // The new bill: ₹1,200, credit ₹576, the customer pays ₹624.
    cart.lines = vec![line(&s, saree, 1, CartDiscount::None)];
    let sale = s.finalize_sale(&owner, &cart, &cash(rs(624))).unwrap();
    let inv = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((inv.total, inv.advance_applied, inv.paid, inv.due), (rs(1_200), rs(576), rs(624), Paise::ZERO));
    let used = s.credits_on_bill(sale.invoice_id).unwrap();
    assert_eq!((used.len(), used[0].used, used[0].from_bill.as_str()), (1, rs(576), s.invoice(first).unwrap().number.as_str()));
    assert!(s.open_credits(None).unwrap().is_empty(), "the credit is used up");
    // Used once only.
    assert!(s.finalize_sale(&owner, &Cart { lines: vec![line(&s, saree, 1, CartDiscount::None)], credits: vec![credit], ..Default::default() }, &cash(rs(624))).is_err());
    healthy(&s);

    // Listed on Returns & exchanges with where the credit went, and taken off Bills' total
    // (the user, 2026-11-27).
    let done = s.returns_done(None, 50).unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!((done[0].kind.as_str(), done[0].amount, done[0].outcome.as_str(), done[0].used_on.as_str()), ("Exchange", rs(576), "Credit used", inv.number.as_str()));
    assert_eq!((done[0].invoice_id, done[0].waiting, done[0].undone), (Some(first), false, false));
    assert_eq!(s.returns_between(None, None).unwrap(), rs(576));
    let bills = s.invoices("", None, None, 50).unwrap();
    let flags = |id: i64| bills.iter().find(|b| b.id == id).map(|b| (b.returned, b.exchange)).unwrap();
    assert_eq!((flags(first), flags(sale.invoice_id)), ((true, false), (false, true)));
}

#[test]
fn credit_left_over_stays_with_the_customer_or_a_walk_in_takes_more() {
    let (mut s, owner) = shop();
    let saree = product(&mut s, &owner, "Saree", 1_200);
    let vest = product(&mut s, &owner, "Vest", 400);
    let (credit, _) = exchanged(&mut s, &owner, saree, None);
    // ₹1,080 credit, ₹400 vest: a walk-in must take more.
    let cart = Cart { lines: vec![line(&s, vest, 1, CartDiscount::None)], credits: vec![credit], ..Default::default() };
    let err = s.finalize_sale(&owner, &cart, &cash(Paise::ZERO)).unwrap_err().to_string();
    assert!(err.contains("₹680") && err.contains("their credit"), "{err}");

    // With the customer's name and mobile, ₹680 stays as their credit.
    let sale = s.finalize_sale(&owner, &Cart { customer: customer(), ..cart }, &cash(Paise::ZERO)).unwrap();
    let inv = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((inv.total, inv.advance_applied, inv.paid), (rs(400), rs(400), Paise::ZERO));
    let cid = s.customer_by_phone("9845012345").unwrap().unwrap().id;
    let theirs = s.open_credits(Some(cid)).unwrap();
    assert_eq!((theirs.len(), theirs[0].left()), (1, rs(680)));

    // Their next bill uses the rest.
    let next = Cart { lines: vec![line(&s, vest, 2, CartDiscount::None)], credits: vec![credit], customer: Some(CartCustomer { id: Some(cid), ..Default::default() }), ..Default::default() };
    let sale = s.finalize_sale(&owner, &next, &cash(rs(120))).unwrap();
    assert_eq!(s.invoice(sale.invoice_id).unwrap().advance_applied, rs(680));
    assert!(s.open_credits(Some(cid)).unwrap().is_empty());
    healthy(&s);
}

#[test]
fn an_unused_exchange_can_be_undone() {
    let (mut s, owner) = shop();
    let kurti = product(&mut s, &owner, "Kurti", 640);
    let on_hand = |s: &Store| s.variant(kurti).unwrap().on_hand;
    let (credit, bill) = exchanged(&mut s, &owner, kurti, customer());
    assert_eq!(on_hand(&s), Qty::units(5), "the kurti came back");
    let number = s.undo_exchange(&owner, credit).unwrap();
    assert!(number.starts_with("CN/"));
    // As before the exchange: the kurti is the customer's again, the credit gone, and the
    // bill's item can be returned or exchanged again.
    assert_eq!(on_hand(&s), Qty::units(4));
    assert!(s.open_credits(None).unwrap().is_empty());
    assert_eq!(s.return_info(bill).unwrap().lines[0].remaining(), Qty::ONE);
    assert!(s.undo_exchange(&owner, credit).is_err(), "only once");
    // Still listed, as undone, and nothing comes off Bills' total.
    let done = s.returns_done(None, 50).unwrap();
    assert_eq!((done.len(), done[0].outcome.as_str(), done[0].undone, done[0].amount), (1, "Undone", true, rs(576)));
    assert_eq!(s.returns_between(None, None).unwrap(), Paise::ZERO);
    healthy(&s);

    // Once part of the credit is used, it cannot be undone.
    let (credit, _) = exchanged(&mut s, &owner, kurti, customer());
    let vest = product(&mut s, &owner, "Vest", 400);
    s.finalize_sale(&owner, &Cart { lines: vec![line(&s, vest, 1, CartDiscount::None)], credits: vec![credit], customer: customer(), ..Default::default() }, &cash(Paise::ZERO)).unwrap();
    assert!(s.undo_exchange(&owner, credit).unwrap_err().to_string().contains("already used"));
    healthy(&s);
}

#[test]
fn the_owner_edits_a_bill_and_it_keeps_its_number() {
    let (mut s, owner) = shop();
    let kurti = product(&mut s, &owner, "Kurti", 640);
    let vest = product(&mut s, &owner, "Vest", 400);
    let cart = Cart { lines: vec![line(&s, kurti, 1, CartDiscount::None)], ..Default::default() };
    let sale = s.finalize_sale(&owner, &cart, &cash(rs(640))).unwrap();
    let check = s.edit_check(sale.invoice_id).unwrap();
    assert_eq!((check.paid_before, check.blocked.clone()), (rs(640), None));

    // A vest added: only ₹400 more is paid.
    let mut edit = s.cart_for_edit(sale.invoice_id).unwrap();
    edit.lines.push(line(&s, vest, 1, CartDiscount::None));
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &cash(rs(400)), "Forgot the vest").unwrap();
    assert_eq!(r.sale.number, sale.number, "same number");
    let inv = s.invoice(r.sale.invoice_id).unwrap();
    assert_eq!((inv.total, inv.advance_applied, inv.paid, inv.due), (rs(1_040), rs(640), rs(400), Paise::ZERO));
    assert_eq!(s.variant(vest).unwrap().on_hand, Qty::units(4));
    assert_eq!(s.variant(kurti).unwrap().on_hand, Qty::units(4));
    let listed = s.invoices("", None, None, 50).unwrap();
    assert_eq!(listed.iter().filter(|b| b.number.starts_with(&sale.number)).count(), 1, "the old version is not in Bills");
    let edits = s.bill_edits(r.sale.invoice_id).unwrap();
    assert_eq!((edits.len(), edits[0].3, edits[0].4.as_str()), (1, rs(640), "Forgot the vest"));
    healthy(&s);

    // Then the kurti taken off: ₹640 goes back in cash, and it is still the same number.
    let mut edit = s.cart_for_edit(r.sale.invoice_id).unwrap();
    edit.lines.retain(|l| l.variant_id == Some(vest));
    let r2 = s.edit_bill(&owner, r.sale.invoice_id, &edit, &cash(Paise::ZERO), "").unwrap();
    assert_eq!((r2.sale.number.as_str(), r2.sale.total), (sale.number.as_str(), rs(400)));
    assert_eq!(r2.given_back, vec![(PaymentMode::Cash, rs(640))]);
    assert_eq!(s.variant(kurti).unwrap().on_hand, Qty::units(5));
    assert_eq!(s.bill_edits(r2.sale.invoice_id).unwrap().len(), 2);
    healthy(&s);

    // Only the owner edits; an old version cannot be edited.
    assert!(s.edit_check(sale.invoice_id).unwrap().blocked.is_some());
}

#[test]
fn an_exchanged_item_is_counted_once_everywhere() {
    // The shop's case (the user, 2026-11-27): a kurti sold, brought back the same day for a
    // saree. The kurti is not a sale any more; only the saree is.
    let (mut s, owner) = shop();
    let kurti = product(&mut s, &owner, "Kurti", 640);
    let saree = product(&mut s, &owner, "Saree", 1_200);
    let (credit, _) = exchanged(&mut s, &owner, kurti, None);
    let cart = Cart { lines: vec![line(&s, saree, 1, CartDiscount::None)], credits: vec![credit], ..Default::default() };
    s.finalize_sale(&owner, &cart, &cash(rs(624))).unwrap();
    let t = retail_store::clock::today();

    // Home and the Money page.
    let day = s.today_summary().unwrap();
    assert_eq!((day.sales_total, day.returns_total, day.net_sales()), (rs(1_776), rs(576), rs(1_200)));
    // Bills, and each person's own.
    assert_eq!(s.returns_between(Some(t), None).unwrap(), rs(576));
    assert_eq!(s.returns_between_by(Some(t), None, Some(owner.id)).unwrap(), rs(576));
    // The kurti's bill came back in full, so only the saree's bill counts.
    assert_eq!(s.my_bills_today(owner.id).unwrap(), (1, rs(1_200)));
    // Reports: by person, sales by day, by month, by year.
    let me = s.by_person(t, t).unwrap().into_iter().find(|p| p.user_id == owner.id).unwrap();
    assert_eq!((me.bills, me.total), (1, rs(1_200)));
    assert_eq!(s.sales_by_day(t, t).unwrap().iter().map(|d| (d.bills, d.total)).collect::<Vec<_>>(), vec![(1, rs(1_200))]);
    assert_eq!((s.sales_between(t, t).unwrap().bills, s.sales_between(t, t).unwrap().total), (1, rs(1_200)));
    // Slow stock: the kurti that came back was never really sold.
    let slow = s.slow_stock(t, 0).unwrap();
    let k = slow.iter().find(|x| x.name.contains("Kurti")).expect("the kurti is on the shelf");
    assert_eq!(k.last_sold, None);
    healthy(&s);
}
