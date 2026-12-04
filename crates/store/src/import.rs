//! Basic CSV product import (PRD Phase 1): load an existing shop's items and opening
//! stock from a spreadsheet. Everything is checked first; if any row is wrong nothing is
//! imported and every problem is listed by row number.

use std::collections::BTreeMap;

use retail_domain::{Paise, Qty};

use crate::catalog::{ProductInput, ProductKind, VariantInput};
use crate::cuts::detail_key;
use crate::details::{Detail, add_value};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult};

/// The spreadsheet's columns (PRD §7.1, §20.1): every detail is a value on the shop's lists;
/// a column named like one of the shop's other details (fabric, weave, blouse piece) fills
/// that detail. Each row is one size and colour; rows with the same brand, item, and model
/// are one product.
pub const TEMPLATE: &str = "brand,item,sub-item,model,sold as,hsn,size,colour,price,mrp,barcode,stock,cost
Jockey,Vest,,8820,sizes,6109,85,White,350,350,,6,250
Jockey,Vest,,8820,sizes,6109,90,White,350,350,,6,250
Raymond,Shirt,Formal,R201,sizes,6205,40,Blue,1499,1599,,3,900
KSIC,Saree,Silk,Mysore silk,pieces,5007,,Maroon,7900,8500,,1,5600
Local,Dress material,,Printed,metres,5208,,Blue,180,,,25.5,95
";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub products_created: usize,
    pub variants_created: usize,
    pub stock_lines: usize,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
    /// Values the file added to the shop's lists, after the owner agreed: "brand Jockey".
    pub new_values: Vec<String>,
    /// Values the file uses that are not on the shop's lists yet: "size 4XL". Nothing is
    /// imported until the owner agrees to add them (`add_new`), so no value reaches a product
    /// without being on a list (PRD §7.1).
    pub to_add: Vec<String>,
}

/// RFC 4180-style CSV: commas, quoted fields, doubled quotes, newlines inside quotes.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
        } else {
            match c {
                '"' => quoted = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.into_iter().filter(|r| r.iter().any(|f| !f.trim().is_empty())).collect()
}

struct Row {
    line: usize,
    brand: String,
    item: String,
    sub_item: String,
    model: String,
    section: String,
    category: String,
    kind: ProductKind,
    hsn: String,
    size: String,
    colour: String,
    details: Vec<(String, String)>,
    price: Paise,
    mrp: Paise,
    barcode: String,
    stock: Qty,
    cost: Paise,
}

impl Row {
    /// "Jockey Vest 8820 85 White"
    fn label(&self) -> String {
        [&self.brand, &self.sub_item, &self.item, &self.model, &self.size, &self.colour].iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

fn col(header: &[String], names: &[&str]) -> Option<usize> {
    header.iter().position(|h| {
        let h = h.trim().to_ascii_lowercase().replace([' ', '_'], "");
        names.iter().any(|n| h == *n)
    })
}

impl Store {
    /// Imports products, sizes and colours, and opening stock from a spreadsheet saved as CSV.
    /// Owner only. Every row is checked first, and nothing is imported if any row is wrong.
    /// Values not on the shop's lists stop the import and are listed in
    /// [`ImportReport::to_add`] unless `add_new` is set, when they are added first (the owner
    /// saw and agreed to them); a value that looks like one already on a list is always an
    /// error.
    pub fn import_products_csv(&mut self, owner: &User, text: &str, add_new: bool) -> StoreResult<ImportReport> {
        require_owner(owner)?;
        let mut report = ImportReport::default();
        let rows = parse_csv(text);
        let Some((header, body)) = rows.split_first() else {
            report.errors.push("The file is empty".into());
            return Ok(report);
        };
        let idx = |names: &[&str]| col(header, names);
        let (Some(c_item), Some(c_price)) = (idx(&["item", "itemname"]), idx(&["price", "sellingprice", "saleprice", "rate"])) else {
            report.errors.push("The first row must have column names, including 'item' and 'price'. Save the template and fill it in.".into());
            return Ok(report);
        };
        let c = |names: &[&str]| idx(names);
        // Section and category were dropped on 2026-11-21: a file with them is told so.
        let known: [&[&str]; 13] = [
            &["brand"],
            &["model", "design", "modelordesign"],
            &["type", "kind", "soldas", "howitissold", "howsold"],
            &["hsn", "hsncode"],
            &["size"],
            &["colour", "color"],
            &["mrp"],
            &["barcode", "code"],
            &["stock", "qty", "quantity", "openingstock"],
            &["cost", "costprice", "purchaserate"],
            &["item", "itemname"],
            &["price", "sellingprice", "saleprice", "rate"],
            &["subitem", "sub-item"],
        ];
        let (c_brand, c_model, c_type, c_hsn, c_size, c_colour, c_mrp, c_barcode, c_stock, c_cost, c_sub) =
            (c(known[0]), c(known[1]), c(known[2]), c(known[3]), c(known[4]), c(known[5]), c(known[6]), c(known[7]), c(known[8]), c(known[9]), c(known[12]));
        // Any other column must be one of the shop's details (fabric, weave…); a column the
        // app would not read is an error rather than something quietly left out.
        let kinds = self.detail_kinds()?;
        let mut c_details: Vec<(usize, String)> = Vec::new();
        for (i, h) in header.iter().enumerate() {
            let flat = h.trim().to_ascii_lowercase().replace([' ', '_'], "");
            if h.trim().is_empty() || known.iter().any(|names| names.contains(&flat.as_str())) {
                continue;
            }
            match kinds.iter().find(|k| detail_key(k).replace(' ', "") == flat) {
                Some(k) => c_details.push((i, k.clone())),
                None if flat == "name" || flat == "product" => report.errors.push("This file has a 'name' column. Names are made from brand, item, and model now: save the template and use its columns".into()),
                None if ["section", "department", "category"].contains(&flat.as_str()) => {
                    report.errors.push(format!("Column '{}' is not used any more: products are a brand, an item, and a model. Take the column out, or save the template and use its columns", h.trim()))
                }
                None => report.errors.push(format!("Column '{}' is not one of the template's columns or your product details", h.trim())),
            }
        }
        if !report.errors.is_empty() {
            return Ok(report);
        }
        let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
        let mut parsed = Vec::new();
        for (n, r) in body.iter().enumerate() {
            let line = n + 2;
            let item = get(r, Some(c_item));
            // Brand, item, and model are filled on every product (the user, 2026-11-24).
            let names = crate::names::current();
            let mut empty = Vec::new();
            for (value, word) in [(get(r, c_brand), &names.brand), (item.clone(), &names.item), (get(r, c_model), &names.model)] {
                if value.is_empty() {
                    empty.push(word.to_lowercase());
                }
            }
            if !empty.is_empty() {
                report.errors.push(format!("Row {line}: the {} {} empty", empty.join(" and "), if empty.len() == 1 { "is" } else { "are" }));
                continue;
            }
            // An item the shop has set decides how it is sold (PRD §7.1a); the column is read
            // for an item not set yet: sizes, pieces, or metres (the older garment, saree,
            // and fabric too).
            let setting = self.item_setting(&item)?;
            let kind = if setting.set {
                setting.sold_as.kind()
            } else {
                match get(r, c_type).to_ascii_lowercase().as_str() {
                    "saree" | "sari" | "pieces" | "piece" | "one piece per colour" => ProductKind::Saree,
                    "fabric" | "dress material" | "cloth" | "metres" | "metre" | "meters" | "by the metre" => ProductKind::Fabric,
                    _ => ProductKind::Garment,
                }
            };
            let money = |s: String, what: &str, errors: &mut Vec<String>| -> Paise {
                if s.is_empty() {
                    return Paise::ZERO;
                }
                Paise::parse(&s).unwrap_or_else(|e| {
                    errors.push(format!("Row {line}: {what} '{s}' – {e}"));
                    Paise::ZERO
                })
            };
            let price = money(get(r, Some(c_price)), "price", &mut report.errors);
            if price.0 <= 0 {
                report.errors.push(format!("Row {line}: {item} needs a selling price"));
            }
            let mrp = money(get(r, c_mrp), "MRP", &mut report.errors);
            let cost = money(get(r, c_cost), "cost", &mut report.errors);
            let stock_text = get(r, c_stock);
            let stock = if stock_text.is_empty() {
                Qty::ZERO
            } else {
                Qty::parse(&stock_text).unwrap_or_else(|e| {
                    report.errors.push(format!("Row {line}: stock '{stock_text}' – {e}"));
                    Qty::ZERO
                })
            };
            if stock.is_positive() && cost.is_zero() {
                report.errors.push(format!("Row {line}: {item} has stock but no cost. Add the cost of one piece before GST"));
            }
            let hsn = {
                let h = get(r, c_hsn);
                if !h.is_empty() {
                    h
                } else if !setting.hsn.is_empty() {
                    setting.hsn.clone()
                } else {
                    kind.default_hsn().to_string()
                }
            };
            parsed.push(Row {
                line,
                brand: get(r, c_brand),
                item,
                sub_item: get(r, c_sub),
                model: get(r, c_model),
                section: String::new(),
                category: String::new(),
                kind,
                hsn,
                size: get(r, c_size),
                colour: get(r, c_colour),
                details: c_details.iter().map(|(i, k)| (k.clone(), get(r, Some(*i)))).filter(|(_, v)| !v.is_empty()).collect(),
                price,
                mrp,
                barcode: get(r, c_barcode),
                stock,
                cost,
            });
        }
        // Barcodes must be unique in the file and not already used.
        let mut seen = BTreeMap::new();
        for r in parsed.iter().filter(|r| !r.barcode.is_empty()) {
            if let Some(first) = seen.insert(r.barcode.clone(), r.line) {
                report.errors.push(format!("Rows {first} and {}: barcode {} is used twice", r.line, r.barcode));
            }
            if self.find_by_code(&r.barcode)?.is_some() {
                report.errors.push(format!("Row {}: barcode {} already belongs to an item in the shop", r.line, r.barcode));
            }
        }
        // Every value must be on its list. One that is not is listed for the owner to agree
        // to, unless it looks like one already there or one earlier in the file (PRD §7.1).
        let mut adding: Vec<(Detail, String)> = Vec::new();
        for r in &parsed {
            let mut values: Vec<(Detail, &String)> = vec![
                (Detail::Brand, &r.brand),
                (Detail::Item, &r.item),
                // Likewise the sub-item is on its item's list.
                (Detail::SubItem(self.listed_value(Detail::Item, &r.item)?.or_else(|| adding.iter().find(|(d, n)| *d == Detail::Item && detail_key(n) == detail_key(&r.item)).map(|(_, n)| n.clone())).unwrap_or_else(|| r.item.split_whitespace().collect::<Vec<_>>().join(" "))), &r.sub_item),
                // The row's model is on its brand's list, the brand spelled as the list (or the
                // first row) spells it so two spellings of one brand share one list.
                (Detail::Model(self.listed_value(Detail::Brand, &r.brand)?.or_else(|| adding.iter().find(|(d, n)| *d == Detail::Brand && detail_key(n) == detail_key(&r.brand)).map(|(_, n)| n.clone())).unwrap_or_else(|| r.brand.split_whitespace().collect::<Vec<_>>().join(" "))), &r.model),
                (Detail::Size, &r.size),
                (Detail::Colour, &r.colour),
            ];
            values.extend(r.details.iter().map(|(k, v)| (Detail::Other(k.clone()), v)));
            for (detail, value) in values {
                if value.trim().is_empty() || self.listed_value(detail.clone(), value)?.is_some() || adding.iter().any(|(d, n)| *d == detail && detail_key(n) == detail_key(value)) {
                    continue;
                }
                let mut alike = self.look_alikes(detail.clone(), value)?;
                alike.extend(adding.iter().filter(|(d, n)| *d == detail && crate::details::look_alike(n, value)).map(|(_, n)| n.clone()));
                if let Some(other) = alike.first() {
                    report.errors.push(format!(
                        "Row {}: {} '{}' looks like {other}. Use {other}, or add {} in Products → Lists first",
                        r.line,
                        detail.noun(),
                        value.trim(),
                        value.trim()
                    ));
                    continue;
                }
                adding.push((detail, value.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
        }
        if !report.errors.is_empty() {
            return Ok(report);
        }
        // "brand Jockey", "Biba model or design Palazzo": a model is named with its brand.
        let words = |adding: &[(Detail, String)]| {
            adding
                .iter()
                .map(|(d, n)| match d {
                    Detail::Model(b) if !b.trim().is_empty() => format!("{} {} {n}", b.trim(), d.noun()),
                    Detail::SubItem(i) => format!("{} {} {n}", i.trim(), d.noun()),
                    _ => format!("{} {n}", d.noun()),
                })
                .collect::<Vec<_>>()
        };
        if !adding.is_empty() {
            if !add_new {
                report.to_add = words(&adding);
                return Ok(report);
            }
            self.tx(|tx| {
                for (detail, name) in &adding {
                    add_value(tx, detail, name)?;
                }
                crate::posting::audit(tx, Some(owner.id), "import.lists", "detail_value", None, &format!("{} new values", adding.len()))
            })?;
            report.new_values = words(&adding);
        }

        // Group rows into products by brand, item, and model, whatever the capitals and spaces.
        let mut groups: BTreeMap<(String, String, String, String), Vec<Row>> = BTreeMap::new();
        for r in parsed {
            groups.entry((detail_key(&r.brand), detail_key(&r.item), detail_key(&r.model), detail_key(&r.sub_item))).or_default().push(r);
        }
        let existing = self.products("")?;
        for ((brand_key, item_key, model_key, sub_key), rows) in groups {
            let first = &rows[0];
            let found = existing.iter().find(|p| !p.item.is_empty() && detail_key(&p.brand) == brand_key && detail_key(&p.item) == item_key && detail_key(&p.model) == model_key && detail_key(&p.sub_item) == sub_key);
            let mut variant_ids: Vec<(i64, &Row)> = Vec::new();
            match found {
                Some(p) => {
                    let have = self.product_variants(p.id)?;
                    for r in &rows {
                        if have.iter().any(|v| detail_key(&v.size) == detail_key(&r.size) && detail_key(&v.color) == detail_key(&r.colour)) {
                            report.skipped.push(format!("Row {}: {} is already in the shop", r.line, r.label()));
                            continue;
                        }
                        let id = match self.add_variant(owner, p.id, &VariantInput { size: r.size.clone(), color: r.colour.clone(), sku: String::new(), barcode: r.barcode.clone(), mrp: r.mrp, price: r.price }) {
                            Ok(id) => id,
                            Err(e) => {
                                report.errors.push(format!("Row {}: {} – {e}", r.line, r.label()));
                                continue;
                            }
                        };
                        report.variants_created += 1;
                        variant_ids.push((id, r));
                    }
                }
                None => {
                    let input = ProductInput {
                        item: first.item.clone(),
                        sub_item: first.sub_item.clone(),
                        model: first.model.clone(),
                        brand: first.brand.clone(),
                        department: first.section.clone(),
                        category: first.category.clone(),
                        kind: first.kind,
                        hsn: first.hsn.clone(),
                        unit: if first.kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                        reorder_level: 0,
                        attributes: first.details.clone(),
                        variants: rows.iter().map(|r| VariantInput { size: r.size.clone(), color: r.colour.clone(), sku: String::new(), barcode: r.barcode.clone(), mrp: r.mrp, price: r.price }).collect(),
                    };
                    let pid = match self.create_product(owner, &input) {
                        Ok(pid) => pid,
                        Err(e) => {
                            report.errors.push(format!("Row {}: {} – {e}", first.line, first.label()));
                            continue;
                        }
                    };
                    report.products_created += 1;
                    let vs = self.product_variants(pid)?;
                    report.variants_created += vs.len();
                    for (v, r) in vs.iter().zip(rows.iter()) {
                        variant_ids.push((v.variant_id, r));
                    }
                }
            }
            for (vid, r) in variant_ids {
                if r.stock.is_positive() {
                    self.post_opening_stock(owner, vid, r.stock, r.cost)?;
                    report.stock_lines += 1;
                }
            }
        }
        // A new item decides how it is sold from now on, as its rows said.
        crate::items::seed_item_settings(self.conn())?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_and_newlines() {
        let rows = parse_csv("a,b\n\"x, y\",\"he said \"\"hi\"\"\"\r\n\"multi\nline\",2\n\n");
        assert_eq!(rows, vec![vec!["a", "b"], vec!["x, y", "he said \"hi\""], vec!["multi\nline", "2"]]);
    }
}
