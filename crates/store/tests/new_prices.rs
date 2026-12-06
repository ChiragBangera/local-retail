//! Older and newer pieces at different prices (PRD §28; the user, 2026-12-06: "old ones sell
//! at the old price, new ones at the new price", and the MRP moves with the price). A vendor
//! bill that changes a size's price while older pieces of it are in the shop puts the new
//! pieces on a row of their own, with their own code, stock, and cost; the older pieces keep
//! theirs and sell until they are gone. Every flow that names a size keeps to its row.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductEdit, ProductInput, ProductKind, SizeEdit, VariantInfo, VariantInput};
use retail_store::clock::today;
use retail_store::full_count::CountScope;
use retail_store::ownuse::OwnUseReason;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::Duration;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

struct Shop {
    s: Store,
    owner: User,
    vendor: i64,
    pid: i64,
    m: i64,
    l: i64,
}

/// A shop selling briefs at ₹359 with the MRP the same, as this shop does.
fn shop(price: i64, mrp: i64) -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                item: "Brief".into(),
                kind: ProductKind::Garment,
                hsn: "6107".into(),
                unit: "PCS".into(),
                reorder_level: 12,
                variants: ["M", "L"].iter().map(|z| VariantInput { size: (*z).into(), price: rs(price), mrp: rs(mrp), ..Default::default() }).collect(),
                ..Default::default()
            },
        )
        .unwrap();
    let v = s.product_variants(pid).unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Comfort Wear Traders".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    Shop { s, owner, vendor, pid, m: v[0].variant_id, l: v[1].variant_id }
}

/// One line of a vendor bill: the size, pieces, cost price, the new selling price (0: keep),
/// and the maker's code on every piece ("" for our tag).
fn line(vid: i64, qty: i64, rate: i64, sell: i64, code: &str) -> PurchaseLineDraft {
    PurchaseLineDraft {
        variant_id: vid,
        qty: Qty::units(qty),
        rate: rs(rate),
        gst_rate_bps: 500,
        sell_price: rs(sell),
        no_tags: !code.is_empty(),
        barcodes: if code.is_empty() { vec![] } else { vec![code.to_string(); qty as usize] },
        ..Default::default()
    }
}

impl Shop {
    fn bill(&mut self, no: &str, lines: Vec<PurchaseLineDraft>) -> Result<i64, String> {
        let d = PurchaseDraft { vendor_id: self.vendor, supplier_bill_no: no.into(), bill_date: today(), received_date: today(), bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
        let id = self.s.save_purchase_draft(&self.owner, None, &d).map_err(|e| e.to_string())?;
        self.s.post_purchase(&self.owner, id, &[]).map_err(|e| e.to_string())?;
        Ok(id)
    }

    fn rows(&self) -> Vec<VariantInfo> {
        self.s.product_variants(self.pid).unwrap()
    }

    /// The size's current row: the one with no newer price.
    fn current(&self, size: &str) -> VariantInfo {
        self.rows().into_iter().find(|v| v.size == size && !v.older()).unwrap()
    }

    fn sell(&mut self, vid: i64, qty: i64) -> i64 {
        let v = self.s.variant(vid).unwrap();
        let cart = Cart {
            lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
            ..Default::default()
        };
        let total = self.s.preview_sale(&cart).unwrap().totals.grand_total;
        let co = Checkout {
            upi_id: None,
            upi_waiting: Paise::ZERO,
            payments: vec![(PaymentMode::Cash, total)],
            client_key: new_client_key(),
            stock_override: Some(OwnerOverride { owner: self.owner.clone(), reason: "Test".into() }),
            tailoring_order_id: None,
            advance_applied: Paise::ZERO,
        };
        self.s.finalize_sale(&self.owner, &cart, &co).unwrap().invoice_id
    }

    fn healthy(&self) {
        assert!(self.s.books_balance().unwrap(), "the books balance");
        let (stock, inv) = self.s.stock_reconciles().unwrap();
        assert_eq!(stock, inv, "the stock's value is the books' inventory");
    }
}

#[test]
fn a_new_price_with_older_pieces_in_the_shop_puts_the_new_pieces_apart() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    let old = t.s.variant(t.m).unwrap();
    let bill2 = t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();

    // The older pieces keep their price, MRP, code, and stock.
    let new = t.current("M");
    let old_now = t.s.variant(t.m).unwrap();
    assert_ne!(new.variant_id, t.m, "the new pieces are on a row of their own");
    assert_eq!((old_now.price, old_now.mrp, old_now.on_hand, old_now.barcode.as_str()), (rs(359), rs(359), Qty::units(4), old.barcode.as_str()));
    assert_eq!(old_now.newer_id, Some(new.variant_id));
    // The new pieces: the new price, the MRP with it, a new code, their own cost.
    assert_eq!((new.price, new.mrp, new.on_hand, new.unit_cost), (rs(399), rs(399), Qty::units(6), rs(230)));
    assert_ne!(new.barcode, old.barcode, "a new code of the shop's for the new price");
    assert!(new.sku.ends_with("-P2"), "{}", new.sku);
    assert_eq!(t.s.purchase_bill_view(bill2).unwrap().lines.len(), 1);
    assert!(old_now.other_prices && new.other_prices);
    assert_eq!((old_now.priced_name(), new.priced_name()), ("Brief · M · ₹359".to_string(), "Brief · M · ₹399".to_string()));
    // Their tags carry the new code; the size L is untouched.
    let tags = t.s.tags_to_print().unwrap();
    assert!(tags.iter().any(|x| x.variant_id == new.variant_id && x.qty == Qty::units(6)), "{tags:?}");
    assert_eq!(t.s.variant(t.l).unwrap().price, rs(359));

    // A scan finds each exactly; a search lists both, the current price first.
    assert_eq!(t.s.find_by_code(&old.barcode).unwrap().map(|v| v.variant_id), Some(t.m));
    assert_eq!(t.s.find_by_code(&new.barcode).unwrap().map(|v| v.variant_id), Some(new.variant_id));
    let found: Vec<i64> = t.s.search_variants("brief m", 10).unwrap().into_iter().filter(|v| v.size == "M").map(|v| v.variant_id).collect();
    assert_eq!(found, vec![new.variant_id, t.m]);

    // Each sells at its own price.
    t.sell(t.m, 1);
    t.sell(new.variant_id, 1);
    // Reorder sees one size, with the pieces at both prices: 3 + 5 under the level of 12.
    let r = t.s.reorder_suggestions().unwrap();
    assert!(r.iter().all(|x| x.variant_id != t.m), "the older row is not a size of its own for reorder");
    assert_eq!(r.iter().find(|x| x.variant_id == new.variant_id).map(|x| x.on_hand), Some(Qty::units(8)));

    // Own use and a return to the vendor, each from its row, at its cost.
    t.s.post_own_use(&t.owner, &[(t.m, Qty::ONE)], OwnUseReason::Gift, "").unwrap();
    t.s.post_purchase_return(&t.owner, t.vendor, &[PurchaseReturnLine { variant_id: new.variant_id, qty: Qty::ONE, rate: rs(230), gst_rate_bps: 500 }], "Torn", None).unwrap();
    assert_eq!((t.s.variant(t.m).unwrap().on_hand, t.s.variant(new.variant_id).unwrap().on_hand), (Qty::units(2), Qty::units(4)));

    // The older pieces sold out: the row leaves the lists; its tag still scans for a return,
    // and a piece brought back shows it again.
    let last = t.sell(t.m, 2);
    let listed = |t: &Shop| t.s.search_variants("brief m", 10).unwrap().iter().filter(|v| v.size == "M").count();
    assert_eq!(listed(&t), 1, "an emptied older price is history");
    assert_eq!(t.s.find_by_code(&old.barcode).unwrap().map(|v| v.variant_id), Some(t.m));
    let back = t.s.return_info(last).unwrap().lines[0].line_id;
    t.s.post_return(
        &t.owner,
        &ReturnRequest {
            invoice_id: last,
            lines: vec![(back, Qty::ONE)],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None,
            condition: String::new(),
            responsibility: String::new(),
            claim: String::new(),
        },
    )
    .unwrap();
    assert_eq!(t.s.variant(t.m).unwrap().on_hand, Qty::ONE, "it goes back to the row it was sold from");
    assert_eq!(listed(&t), 2);

    // The count lists each price, named with it.
    let count = t.s.start_full_count(&t.owner, &CountScope::Shop).unwrap();
    let names: Vec<String> = count.items.iter().filter(|i| i.size == "M").map(|i| i.display_name()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"Brief · M · ₹359".to_string()) && names.contains(&"Brief · M · ₹399".to_string()), "{names:?}");
    t.healthy();
}

#[test]
fn without_older_pieces_the_price_and_mrp_change_on_the_same_row() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let m = t.s.variant(t.m).unwrap();
    assert_eq!((m.price, m.mrp, m.on_hand, m.older(), m.other_prices), (rs(399), rs(399), Qty::units(6), false, false));
    assert_eq!(t.rows().len(), 2, "no new row without older pieces");
    t.healthy();
}

#[test]
fn an_mrp_above_the_price_stays_unless_the_new_price_passes_it() {
    let mut t = shop(949, 1_199);
    t.bill("CW-1", vec![line(t.m, 2, 500, 0, "")]).unwrap();
    // Older pieces in the shop: the new row keeps the MRP above its price.
    t.bill("CW-2", vec![line(t.m, 2, 520, 999, "")]).unwrap();
    assert_eq!((t.current("M").price, t.current("M").mrp), (rs(999), rs(1_199)));
    // A price above the MRP is not refused: the MRP rises to it (none of L in the shop).
    t.bill("CW-3", vec![line(t.l, 2, 600, 1_299, "")]).unwrap();
    assert_eq!((t.s.variant(t.l).unwrap().price, t.s.variant(t.l).unwrap().mrp), (rs(1_299), rs(1_299)));
    t.healthy();
}

#[test]
fn the_makers_same_barcode_on_old_and_new_pieces_is_refused_and_a_new_one_is_kept() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "8906000000011")]).unwrap();
    let err = t.bill("CW-2", vec![line(t.m, 6, 230, 399, "8906000000011")]).unwrap_err();
    assert!(err.contains("same on the older pieces at ₹359"), "{err}");
    assert_eq!(t.rows().len(), 2, "nothing changed");
    // The maker's new barcode on the new packets goes with the new price.
    t.bill("CW-3", vec![line(t.m, 6, 230, 399, "8906000000028")]).unwrap();
    let new = t.current("M");
    assert_eq!(t.s.find_by_code("8906000000028").unwrap().map(|v| v.variant_id), Some(new.variant_id));
    assert_eq!(t.s.find_by_code("8906000000011").unwrap().map(|v| (v.variant_id, v.price)), Some((t.m, rs(359))));
    t.healthy();
}

#[test]
fn a_price_that_an_older_row_has_goes_on_it_and_a_line_can_choose_the_older_row() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let new = t.current("M").variant_id;
    // More packets still at the old MRP: put on the older row, they join its pieces.
    t.bill("CW-3", vec![line(t.m, 2, 200, 0, "")]).unwrap();
    // Typed as the old price on the current row: they go on the older row too, no third row.
    t.bill("CW-4", vec![line(new, 3, 200, 359, "")]).unwrap();
    assert_eq!(t.rows().len(), 3);
    assert_eq!((t.s.variant(t.m).unwrap().on_hand, t.s.variant(new).unwrap().on_hand), (Qty::units(9), Qty::units(6)));
    assert_eq!(t.s.variant(new).unwrap().price, rs(399), "the current price is unchanged");
    // A third price: a new current row, and every older row points at it.
    t.bill("CW-5", vec![line(new, 2, 250, 429, "")]).unwrap();
    let third = t.current("M").variant_id;
    assert_eq!((t.s.variant(t.m).unwrap().newer_id, t.s.variant(new).unwrap().newer_id), (Some(third), Some(third)));
    t.healthy();
}

#[test]
fn reopening_the_bill_keeps_the_new_row_and_its_code_and_posting_it_again_refills_it() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    let bill = t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let new = t.current("M");
    t.s.reopen_purchase(&t.owner, bill).unwrap();
    assert_eq!(t.s.variant(new.variant_id).unwrap().on_hand, Qty::ZERO);
    let draft = t.s.purchase_draft(bill).unwrap();
    assert_eq!(draft.lines[0].variant_id, new.variant_id, "the draft's line is on the new row");
    // Corrected (5, not 6) and added again: back on the same row, with the same code.
    let fixed = PurchaseDraft { lines: vec![PurchaseLineDraft { qty: Qty::units(5), ..draft.lines[0].clone() }], ..draft };
    t.s.save_purchase_draft(&t.owner, Some(bill), &fixed).unwrap();
    t.s.post_purchase(&t.owner, bill, &[]).unwrap();
    let again = t.current("M");
    assert_eq!((again.variant_id, again.on_hand, again.barcode), (new.variant_id, Qty::units(5), new.barcode));
    assert_eq!(t.rows().len(), 3);
    t.healthy();
}

#[test]
fn edit_product_keeps_older_prices_and_a_size_stopped_stops_them_too() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let new = t.current("M").variant_id;
    let edit = ProductEdit { item: "Brief".into(), hsn: "6107".into(), reorder_level: 12, ..Default::default() };
    let older = vec![SizeEdit { variant_id: t.m, mrp: rs(379), price: rs(379), barcode: String::new() }];
    let err = t.s.save_product_edit(&t.owner, t.pid, &edit, &older, &[], &[]).unwrap_err().to_string();
    assert!(err.contains("older price"), "{err}");
    // The current price is a correction for its own pieces only.
    let current = vec![SizeEdit { variant_id: new, mrp: rs(389), price: rs(389), barcode: String::new() }];
    t.s.save_product_edit(&t.owner, t.pid, &edit, &current, &[], &[]).unwrap();
    assert_eq!((t.s.variant(new).unwrap().price, t.s.variant(t.m).unwrap().price), (rs(389), rs(359)));
    t.s.set_variant_active(&t.owner, new, false).unwrap();
    assert!(!t.s.variant(t.m).unwrap().active, "stopping the size stops its older pieces too");
}

/// Each row says since when it has its price (Edit product, the user, 2026-12-06): a new price
/// starts a new date, an MRP alone does not, and the older pieces keep their date.
#[test]
fn each_price_knows_since_when() {
    let mut t = shop(359, 359);
    t.s.conn().execute("UPDATE variants SET created_at = '2026-06-12 10:00:00'", []).unwrap();
    let since = |t: &Shop, vid: i64| t.s.prices_since(t.pid).unwrap()[&vid].clone();
    assert_eq!(since(&t, t.m), "2026-06-12", "since it was made");
    let edit = ProductEdit { item: "Brief".into(), hsn: "6107".into(), reorder_level: 12, ..Default::default() };
    let mrp_only = vec![SizeEdit { variant_id: t.l, mrp: rs(399), price: rs(359), barcode: String::new() }];
    t.s.save_product_edit(&t.owner, t.pid, &edit, &mrp_only, &[], &[]).unwrap();
    assert_eq!(since(&t, t.l), "2026-06-12", "an MRP alone keeps the date");
    t.s.update_variant_price(&t.owner, t.l, rs(399), rs(399)).unwrap();
    let now = retail_store::clock::fmt_date(today());
    assert_eq!(since(&t, t.l), now, "a new price starts today");
    // New pieces at a new price: their row is from today, the older pieces keep their date.
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let new = t.current("M").variant_id;
    assert_eq!((since(&t, new), since(&t, t.m)), (now.clone(), "2026-06-12".to_string()));
    // Without older pieces, a vendor bill's new price on the same row starts today too.
    t.s.conn().execute("UPDATE variants SET price_since = '2026-07-01 09:00:00' WHERE id = ?1", [t.l]).unwrap();
    t.bill("CW-3", vec![line(t.l, 2, 240, 449, "")]).unwrap();
    assert_eq!(since(&t, t.l), now);
    t.healthy();
}

#[test]
fn a_sale_by_item_or_for_the_whole_shop_takes_in_the_new_pieces() {
    let mut t = shop(359, 359);
    t.bill("CW-1", vec![line(t.m, 4, 200, 0, "")]).unwrap();
    let terms = SaleTerms {
        name: "Week".into(),
        starts: today(),
        ends: today() + Duration::days(5),
        off: SaleOff::Percent(1_000),
        scope: SaleScope::All,
        stack: false,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    };
    t.s.approve_sale(&t.owner, &terms).unwrap();
    t.bill("CW-2", vec![line(t.m, 6, 230, 399, "")]).unwrap();
    let new = t.current("M").variant_id;
    let bill = t.sell(new, 1);
    let off: i64 = t.s.conn().query_row("SELECT campaign_discount FROM sales_lines WHERE invoice_id = ?1", [bill], |r| r.get(0)).unwrap();
    assert!(off > 0, "the sale for the whole shop covers the new pieces");
    t.healthy();
}
