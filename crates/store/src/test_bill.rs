//! The test bill (Promotion PRD §6 step 9, §16 "cashier test flow"): before approving a sale,
//! the owner puts a few items on a bill that is never saved and sees what the counter would
//! give each line once the sale is on: the planned sale, another sale that gives more, or why
//! the sale is left off a line (below its safe price, no cost known, too few pieces, a bill
//! under the amount). The counter's own rules work it out, so the test cannot disagree with
//! the counter.

use retail_domain::{Paise, Qty};
use time::Date;

use crate::campaigns::{SaleTerms, with_planned};
use crate::clock::today;
use crate::posting::load_position;
use crate::sales::{Cart, CartDiscount, CartLine, sale_input};
use crate::setup::{load_company, load_rules};
use crate::{Store, StoreResult, invalid};

/// One line of the test bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestLine {
    pub variant_id: i64,
    pub name: String,
    pub qty: Qty,
    /// At the listed price.
    pub listed: Paise,
    /// What a sale takes off the line, and whether it is the sale being planned.
    pub off: Paise,
    pub planned: bool,
    /// What the customer pays for the line, GST included.
    pub pays: Paise,
    /// What the shop keeps over the cost: the sale before GST less what the pieces cost.
    pub margin: Paise,
    /// The counter's words for the line: "Diwali sale: 20% off", or why it is left off.
    pub note: String,
}

/// A bill made with the planned sale on, never saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestBill {
    /// The day it is worked out for: the sale's first day, or today once it has started.
    pub day: Date,
    pub lines: Vec<TestLine>,
    pub listed: Paise,
    pub off: Paise,
    /// The planned sale's part of `off`.
    pub planned_off: Paise,
    pub total: Paise,
    pub margin: Paise,
}

impl Store {
    /// The bill the counter would make for `items` (size or colour, and how many) once the sale
    /// planned in `t` is on, with today's prices, costs, and the other sales on that day;
    /// `change` is the sale being changed, which the plan replaces. Nothing is saved.
    pub fn test_bill(&self, t: &SaleTerms, change: Option<i64>, items: &[(i64, Qty)]) -> StoreResult<TestBill> {
        self.check_terms(t)?;
        if items.is_empty() {
            return invalid("Add an item to try the sale on");
        }
        let c = self.conn();
        let mut lines = Vec::new();
        for (vid, qty) in items {
            if !qty.is_positive() {
                return invalid("Each item on the test bill needs a quantity");
            }
            let v = self.variant(*vid)?;
            lines.push(CartLine { variant_id: Some(*vid), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None });
        }
        let cart = Cart { lines, ..Default::default() };
        let day = t.starts.max(today());
        let (priced, notes) = with_planned(c, &cart, day, t, change)?;
        let result = retail_domain::sale::compute_sale(&sale_input(&load_company(c)?, &priced, day), &load_rules(c)?)?;
        let mut bill = TestBill { day, lines: Vec::new(), listed: Paise::ZERO, off: Paise::ZERO, planned_off: Paise::ZERO, total: result.totals.grand_total, margin: Paise::ZERO };
        for ((line, r), note) in cart.lines.iter().zip(&result.lines).zip(notes) {
            let qty = Qty(line.qty);
            let cost = qty.times(load_position(c, line.variant_id.unwrap_or_default())?.unit_cost());
            let off = note.applied.as_ref().map(|a| a.amount).unwrap_or(Paise::ZERO);
            let planned = note.applied.as_ref().is_some_and(|a| a.campaign_id == 0);
            let margin = r.taxable - cost;
            bill.listed += r.gross;
            bill.off += off;
            if planned {
                bill.planned_off += off;
            }
            bill.margin += margin;
            bill.lines.push(TestLine { variant_id: line.variant_id.unwrap_or_default(), name: line.description.clone(), qty, listed: r.gross, off, planned, pays: r.net, margin, note: note.note });
        }
        Ok(bill)
    }
}
