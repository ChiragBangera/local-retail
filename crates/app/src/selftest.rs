//! `--selftest`: drives the real screens' callbacks end to end on a temporary database and
//! checks the results, so the UI wiring is tested the same way a person would use it.

use std::time::Duration;

use retail_domain::accounting::acct;
use retail_domain::{Paise, Qty};
use slint::{ComponentHandle, Model};

use crate::ctx::go;
use crate::products::open_detail;
use crate::{App, Bill, fmt, Onboard, People, Products, Returns, Shared, SignIn, Stock, Tailor};

/// Signs in as a person does at the sign-in screen: their name, then their PIN.
fn sign_in_as(c: &Shared, name: &str, pin: &str) {
    choose(c, name);
    c.ui().global::<SignIn>().invoke_submit(pin.into());
}

/// Picks a person's name on the sign-in screen.
fn choose(c: &Shared, name: &str) {
    let ui = c.ui();
    let si = ui.global::<SignIn>();
    let people = si.get_people();
    if let Some(i) = (0..people.row_count()).find(|&i| people.row_data(i).is_some_and(|p| p.name == name)) {
        si.set_chosen(i as i32);
    }
}

fn check(ok: bool, what: &str, failures: &mut Vec<String>) {
    if ok {
        eprintln!("  ok   {what}");
    } else {
        eprintln!("  FAIL {what}");
        failures.push(what.to_string());
    }
}

/// Sets the Reports → Sales switches for `sub`: 0 by day, 1 by item, 2 returns and
/// cancellations, 3 bought against sold (each item), 4 by day with By month, 5 Sales by
/// brand, 6 Bought against sold by size and colour.
fn sales_switch(a: &crate::Admin, sub: i32) {
    a.set_r_span(if sub == 4 { crate::admin::SPAN_MONTH } else { crate::admin::SPAN_DAY });
    a.set_r_sales(match sub {
        4 => crate::admin::S_DAYS,
        5 => crate::admin::S_ITEMS,
        6 => crate::admin::S_BOUGHT,
        s => s,
    });
    a.set_r_cut(match sub {
        5 => 2,
        6 => 1,
        _ => 0,
    });
    crate::admin::show_all(&a);
}

/// Sets report `report`'s own switch to `sub`: Sales (see [`sales_switch`]), Discount Watch
/// by reason, cashier, or each item, or Highest discounts (3), Stock, Accounts, Books, and
/// Purchases' three views.
fn report_switch(a: &crate::Admin, report: i32, sub: i32) {
    match report {
        0 => sales_switch(a, sub),
        1 => {
            a.set_r_tops(sub == 3);
            a.set_r_outcomes(false);
            if sub < 3 {
                a.set_r_group(sub);
            }
        }
        4 => a.set_r_stock(sub),
        7 => a.set_r_acct(sub),
        8 => a.set_r_book(sub),
        crate::admin::R_PURCHASES => a.set_r_purch(sub),
        _ => {}
    }
}

/// Sales → By item by brand (PRD §19.5): the brands add up to the items, the kurti's brand
/// opens to its items with the brand beside each name, and the way back lists every brand
/// again.
fn group_by(c: &Shared, a: &crate::Admin, f: &mut Vec<String>) {
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> {
        let r = a.get_r_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    // "…, best sellers first: sales before GST ₹…, gross profit ₹…."
    let totals = |a: &crate::Admin| a.get_r_summary().split_once("first: ").and_then(|(_, t)| t.split_once(". ").map(|(t, _)| t.to_string())).unwrap_or_default();
    a.set_r_sales(crate::admin::S_ITEMS);
    a.set_r_cut(0);
    crate::admin::show_all(&a);
    a.invoke_report_changed();
    let items = totals(a);
    let kurti = rows(a).into_iter().find(|r| r.title.contains("urti"));
    a.set_r_cut(2);
    a.invoke_report_changed();
    let brands = rows(a);
    let biba = brands.iter().find(|r| r.title == "Biba").cloned();
    check(
        kurti.is_some_and(|k| k.title == "Biba Kurti COTTON")
            && a.get_r_h_title() == "Brand"
            && a.get_r_drill()
            && totals(a) == items
            && !items.is_empty()
            && a.get_r_summary().starts_with("Sales by brand ")
            && a.get_r_summary().ends_with(" Click a brand to see its items.")
            && crate::admin::report_file_name(c).starts_with("sales-by-brand-"),
        "sales by brand adds up to sales by item, and the kurti shows its brand",
        f,
    );
    let Some(biba) = biba else { return check(false, "sales by brand lists Biba", f) };
    a.invoke_r_open(biba.id);
    let in_biba = rows(a);
    let csv = crate::admin::report_csv(&crate::admin::build_report(&c.store.borrow(), &{
        let t = retail_store::clock::today();
        let (from, to, label) = crate::admin::period_range(a.get_period(), t, time::Month::April);
        let mut spec = crate::admin::ReportSpec::new(0, from, to, &label, "");
        spec.sales = crate::admin::S_ITEMS;
        spec.kept = crate::admin::screen_spec(c).kept;
        spec
    }));
    check(
        a.get_r_back() == "All brands"
            && a.get_r_h_title() == "Item"
            && !a.get_r_drill()
            && !in_biba.is_empty()
            && in_biba.iter().all(|r| r.title.starts_with("Biba "))
            && a.get_r_summary().starts_with("Brand Biba ")
            && crate::admin::report_file_name(c).starts_with("sales-by-item-brand-biba-")
            && csv.starts_with("Brand,Item,Unit,Sold on bills,")
            && csv.lines().skip(1).all(|l| l.starts_with("Biba,")),
        "a brand opens to its items, and its spreadsheet has the brand in its own column",
        f,
    );
    a.invoke_r_go_back();
    check(a.get_r_back().is_empty() && rows(a).len() == brands.len() && a.get_r_h_title() == "Brand", "All brands goes back to every brand", f);
    any_mix(c, a, f);
}

/// Any mix of details (the user, 2026-11-27): Show only Biba, then one of its sizes, grouped
/// by colour, with discount and margin; the rows add up to the store's, and the chips come
/// off one at a time or all at once.
fn any_mix(c: &Shared, a: &crate::Admin, f: &mut Vec<String>) {
    use retail_store::cuts::ItemCut;
    let pick = |a: &crate::Admin, cut: &ItemCut, name: Option<&str>| -> bool {
        a.invoke_rf_show();
        a.set_rf_cut(cut.index(&[]) - 2);
        a.invoke_rf_cut_changed();
        let values: Vec<String> = a.get_rf_values().iter().map(|v| v.to_string()).collect();
        let at = match name {
            Some(n) => values.iter().position(|v| v == n),
            None => (!values.is_empty()).then_some(0),
        };
        let Some(at) = at else {
            a.set_rf_open(false);
            return false;
        };
        a.set_rf_value(at as i32);
        a.invoke_rf_add();
        !a.get_rf_open()
    };
    a.set_r_sales(crate::admin::S_ITEMS);
    a.set_r_cut(2);
    crate::admin::show_all(a);
    a.invoke_report_changed();
    let biba = pick(a, &ItemCut::Brand, Some("Biba"));
    let size = pick(a, &ItemCut::Size, None);
    a.set_r_cut(ItemCut::Colour.index(&[]));
    a.invoke_report_changed();
    let r = a.get_r_rows();
    let rows: Vec<crate::ListRow> = (0..r.row_count()).filter_map(|i| r.row_data(i)).collect();
    let spec = crate::admin::screen_spec(c);
    let store_rows = c.store.borrow().item_sales(spec.from, spec.to, ItemCut::Item, spec.only()).unwrap_or_default();
    let on_screen: i64 = rows.iter().map(|r| r.b.replace(['₹', ',', '.'], "").parse::<i64>().unwrap_or(0)).sum();
    let in_store: i64 = store_rows.iter().map(|r| r.sales.0).sum();
    check(
        biba && size
            && a.get_r_kept().row_count() == 2
            && a.get_r_h_title() == "Colour"
            && a.get_r_h_d() == "Discount"
            && a.get_r_h_e() == "Margin"
            && !rows.is_empty()
            && rows.iter().all(|r| r.e.ends_with('%'))
            && on_screen == in_store
            && store_rows.iter().all(|r| r.brand == "Biba")
            && a.get_r_summary().starts_with("Brand Biba, size ")
            && crate::admin::report_file_name(c).starts_with("sales-by-colour-brand-biba-size-"),
        &format!("Show only Biba and one size, by colour, with discount and margin ({} | {})", a.get_r_summary(), crate::admin::report_file_name(c)),
        f,
    );
    a.invoke_r_unkeep(0);
    let one = a.get_r_kept().row_count() == 1 && a.get_r_kept().row_data(0).is_some_and(|k| k.label.starts_with("Size: "));
    a.invoke_r_unkeep_all();
    check(one && a.get_r_kept().row_count() == 0 && a.get_r_summary().starts_with("Sales by colour "), "each detail's x takes it off, and Show everything takes them all", f);
    a.set_r_cut(2);
    a.invoke_report_changed();
}

/// Discount Watch and Stock on hand by brand (PRD §19.5): the brands add up to the report
/// without grouping, Biba opens to its items, and All brands goes back.
fn group_by_more(c: &Shared, a: &crate::Admin, f: &mut Vec<String>) {
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> {
        let r = a.get_r_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    // The summary after the report's name, without the click hint.
    let tail = |a: &crate::Admin| a.get_r_summary().split_once(": ").map(|(_, t)| t.split(" Biggest").next().unwrap_or_default().split(" Click").next().unwrap_or_default().to_string()).unwrap_or_default();
    let open_biba = |a: &crate::Admin| {
        let biba = rows(a).into_iter().find(|r| r.title == "Biba");
        if let Some(b) = &biba {
            a.invoke_r_open(b.id);
        }
        biba.is_some()
    };

    a.set_report(1);
    a.set_r_tops(false);
    a.set_r_group(0);
    crate::admin::show_all(&a);
    a.invoke_report_changed();
    let by_reason = tail(a);
    a.set_r_group(4);
    a.invoke_report_changed();
    check(
        a.get_r_h_title() == "Brand"
            && a.get_r_drill()
            && !by_reason.is_empty()
            && tail(a) == by_reason
            && a.get_r_summary().starts_with("Discount Watch by brand ")
            && crate::admin::report_file_name(c).starts_with("discount-watch-by-brand-"),
        "Discount Watch by brand adds up to Discount Watch by reason",
        f,
    );
    check(
        open_biba(a) && a.get_r_back() == "All brands" && a.get_r_h_title() == "Item" && rows(a).iter().all(|r| r.title.starts_with("Biba ")) && a.get_r_summary().starts_with("Brand Biba ") && crate::admin::report_file_name(c).starts_with("discount-watch-brand-biba-"),
        "Discount Watch: Biba opens to its items",
        f,
    );
    a.invoke_r_go_back();
    check(a.get_r_group() == 4 && a.get_r_kept().row_count() == 0, "Discount Watch: All brands goes back to Group by brand", f);
    a.set_r_group(0);

    a.set_report(4);
    a.set_r_stock(0);
    a.set_r_stock_cut(crate::admin::CUT_VARIANT);
    a.invoke_report_changed();
    let each = tail(a);
    let sizes = rows(a).len();
    check(a.get_r_h_b() == "Price" && a.get_r_summary().starts_with("Stock on hand: ") && crate::admin::report_file_name(c).starts_with(&format!("stock-{}", retail_store::clock::fmt_date(retail_store::clock::today()))), "stock on hand starts with each size and colour", f);
    a.set_r_stock_cut(2);
    a.invoke_report_changed();
    let brands = rows(a).len();
    check(
        a.get_r_h_title() == "Brand" && a.get_r_h_b() == "At selling price" && a.get_r_drill() && tail(a) == each && brands < sizes && crate::admin::report_file_name(c).starts_with("stock-by-brand-") && crate::admin::report_doc(c).is_ok_and(|d| d.title == "Stock on hand by brand"),
        "stock on hand by brand adds up to every size and colour",
        f,
    );
    check(
        open_biba(a) && a.get_r_back() == "All brands" && rows(a).iter().all(|r| r.title.starts_with("Biba ")) && a.get_r_summary().starts_with("Brand Biba: ") && crate::admin::report_csv(&crate::admin::build_report(&c.store.borrow(), &{
            let mut spec = crate::admin::ReportSpec::new(4, retail_store::clock::today(), retail_store::clock::today(), "", "");
            spec.stock_cut = 0;
            spec.kept = crate::admin::screen_spec(c).kept;
            spec
        })).starts_with("Brand,Item,Unit,In stock,Value at cost,At selling price\nBiba,"),
        "stock on hand: Biba opens to its items, and its spreadsheet has the brand in its own column",
        f,
    );
    a.invoke_r_go_back();
    check(a.get_r_back().is_empty() && rows(a).len() == brands, "All brands goes back to every brand", f);
    a.set_r_stock_cut(crate::admin::CUT_VARIANT);
    a.set_report(0);
}

/// Reports for the owner (the user, 2026-12-03): the days are always on screen and typing
/// one makes them Chosen dates; Discount Watch opens on Highest discounts with its figures,
/// the top brand opens to its items and back, and Sort by share off works; Purchases adds up
/// to its vendors, What you bought by brand adds up to it, and a vendor bill opens.
fn owner_reports(c: &Shared, a: &crate::Admin, f: &mut Vec<String>) {
    use crate::admin::{P_ALL, P_DATES, P_MONTH, R_PURCHASES, headline};
    use retail_store::clock::display_date;
    use retail_store::cuts::{ItemCut, Only};
    eprintln!("selftest: reports for the owner");
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> {
        let r = a.get_r_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    let kpi = |a: &crate::Admin, label: &str| -> Option<crate::Kpi> {
        let k = a.get_r_kpis();
        (0..k.row_count()).filter_map(|i| k.row_data(i)).find(|k| k.label.starts_with(label))
    };
    // The B column's amounts on screen, in paise.
    let column_b = |a: &crate::Admin| -> i64 { rows(a).iter().map(|r| r.b.replace(['₹', ',', '.'], "").parse::<i64>().unwrap_or(0)).sum() };
    crate::admin::show_all(a);
    a.set_period(P_MONTH);
    a.set_report(1);
    a.set_r_tops(true);
    a.set_r_outcomes(false);
    a.set_r_sort(0);
    a.invoke_report_changed();
    let spec = crate::admin::screen_spec(c);
    check(
        a.get_r_tab() == 2 && a.get_r_dw_view() == 0 && a.get_r_h_title() == "Most discounted" && a.get_r_h_d() == "% off" && a.get_r_from() == display_date(spec.from) && a.get_r_to() == display_date(spec.to),
        "Discount Watch opens on Highest discounts, with the month's days on screen",
        f,
    );
    let fig = c.store.borrow().discount_figures(spec.from, spec.to, Only::default()).unwrap_or_default();
    check(
        fig.discount.0 > 0
            && fig.counter + fig.sale + fig.price_list == fig.discount
            && kpi(a, "Discount given").is_some_and(|k| k.value == headline(fig.discount))
            && kpi(a, "Bills with a discount").is_some_and(|k| k.value == format!("{} of {}", fig.discounted_bills, fig.bills)),
        "Discount Watch's figures: the discount given and the bills that had one",
        f,
    );
    let top_brand = c
        .store
        .borrow()
        .discount_watch(spec.from, spec.to, retail_store::reports::DiscountGroup::Cut(ItemCut::Brand), Only::default())
        .ok()
        .and_then(|v| v.into_iter().find(|x| x.discount.0 > 0 && x.items > 0 && !x.key.ends_with(':')))
        .map(|x| x.label);
    let r = rows(a);
    let head = r.iter().position(|x| x.kind == "group" && x.title.as_str() == ItemCut::Brand.label());
    let first = head.and_then(|i| r.get(i + 1)).cloned();
    check(top_brand.is_some() && first.as_ref().map(|x| x.title.to_string()) == top_brand, "Highest discounts names the brand with the most discount first", f);
    if let Some(x) = &first {
        a.invoke_r_open(x.id);
    }
    check(a.get_r_back() == "Highest discounts" && a.get_r_kept().row_count() == 1 && a.get_r_dw_view() == 1 && a.get_r_h_title() == "Item", "a brand under Highest discounts opens to its items", f);
    a.invoke_r_go_back();
    check(a.get_r_tops() && a.get_r_kept().row_count() == 0 && a.get_r_h_title() == "Most discounted", "the way back shows Highest discounts again", f);
    if let Some(i) = head {
        a.invoke_r_open(rows(a)[i].id);
    }
    check(!a.get_r_tops() && a.get_r_dw_view() == 1 && a.get_r_h_title() == "Brand", "the Brand heading shows every brand", f);
    a.set_r_sort(1);
    a.invoke_report_changed();
    let shares: Vec<f64> = rows(a).iter().map(|r| r.d.trim_end_matches('%').parse::<f64>().unwrap_or(-1.0)).collect();
    check(!shares.is_empty() && shares.iter().all(|x| *x >= 0.0) && shares.windows(2).all(|w| w[0] >= w[1]), "Sort by share off puts the highest share first", f);
    a.set_r_sort(0);
    a.set_r_tops(true);

    // Typing a day makes the period Chosen dates; picking a period fills its days in.
    let day = spec.from.previous_day().unwrap_or(spec.from);
    a.set_r_from(display_date(day).into());
    a.invoke_r_dates_edited();
    check(a.get_period() == P_DATES && crate::admin::screen_spec(c).from == day, "typing a day makes the period Chosen dates", f);
    a.set_period(P_MONTH);
    a.invoke_report_changed();
    check(a.get_r_from() == display_date(spec.from), "picking a period fills in its days", f);

    // Purchases over all time: by vendor, what you bought by brand, every vendor bill.
    a.set_report(R_PURCHASES);
    a.set_period(P_ALL);
    a.set_r_purch(0);
    a.invoke_report_changed();
    let spec = crate::admin::screen_spec(c);
    let t = c.store.borrow().purchase_totals(spec.from, spec.to, Only::default()).unwrap_or_default();
    let vendors: retail_domain::Paise = c.store.borrow().purchases_by_vendor(spec.from, spec.to).unwrap_or_default().iter().map(|r| r.taxable).sum();
    check(
        a.get_r_tab() == 1 && t.taxable.0 > 0 && t.taxable == vendors && kpi(a, "Bought, before GST").is_some_and(|k| k.value == headline(t.taxable)) && kpi(a, "You owe vendors").is_some(),
        "Purchases: what was bought adds up to its vendors",
        f,
    );
    a.set_r_purch(1);
    a.set_r_purch_cut(ItemCut::Brand.index(&[]));
    a.invoke_report_changed();
    check(
        a.get_r_h_title() == "Brand" && column_b(a) == t.taxable.0 && crate::admin::report_file_name(c).starts_with("what-you-bought-by-brand-"),
        &format!("What you bought by brand adds up to what was bought ({} | {})", column_b(a), t.taxable.0),
        f,
    );
    a.set_r_purch(2);
    a.invoke_report_changed();
    let bill = rows(a).into_iter().find(|r| r.id >= 0);
    if let Some(b) = &bill {
        a.invoke_r_open(b.id);
    }
    let ui = c.ui();
    let stock = ui.global::<crate::Stock>();
    check(bill.is_some() && a.get_r_drill() && stock.get_vb_open(), "Every vendor bill opens a bill in its window", f);
    stock.set_vb_open(false);
    a.set_r_purch(0);
    a.set_period(P_MONTH);
    a.set_report(0);
}

/// The shop's lists (PRD §7.1, §19.5): Add product starts from the last product, a picked
/// brand fills in from its last product, a look-alike is caught, the owner adds a section and
/// a model while adding a product, sizes and colours are chips from their lists, a detail
/// such as fabric is picked too, Save and add another keeps the details, the same product
/// twice and a value not on a list are refused, Edit product picks from the lists, and in
/// Lists the owner adds, removes, renames, and merges values and adds a detail.
fn brands_and_sections(c: &Shared, f: &mut Vec<String>) {
    use crate::lists::{BRAND, COLOURS, ITEM, MODEL, ROWS, SIZES};
    use retail_store::details::Detail;
    let ui = c.ui();
    let p = ui.global::<Products>();
    let values = |m: slint::ModelRc<crate::Suggestion>| -> Vec<String> { (0..m.row_count()).filter_map(|i| m.row_data(i)).map(|s| s.value.to_string()).collect() };
    let strings = |m: slint::ModelRc<slint::SharedString>| -> Vec<String> { (0..m.row_count()).filter_map(|i| m.row_data(i)).map(|s| s.to_string()).collect() };
    let slot = |m: slint::ModelRc<slint::SharedString>, i: i32| m.row_data(i as usize).map(|s| s.to_string()).unwrap_or_default();
    let last = c.store.borrow().last_product(None).ok().flatten().map(|t| t.name).unwrap_or_default();
    go(c, "product-new");
    check(p.get_carried().starts_with(&format!("Filled in from the last product you added, {last}:")) && p.get_item().is_empty() && p.get_price().is_empty(), "Add product starts from the last product's details, not its item or price", f);
    p.invoke_detail_typed(BRAND, "bi".into());
    check(values(p.get_sug()) == ["Biba"] && p.get_sug_slot() == BRAND && p.get_sug().row_data(0).is_some_and(|s| s.note == "1 product"), "typing a brand offers the one on the list", f);
    p.invoke_detail_typed(BRAND, "Bibba".into());
    check(values(p.get_sug()) == ["Biba"] && p.get_sug_note().ends_with("Did you mean Biba?") && p.get_sug_add() == "Add Bibba anyway", "a look-alike brand is caught before it is added", f);
    p.set_brand("Biba".into());
    p.invoke_detail_picked(BRAND, "Biba".into());
    check(strings(p.get_size_chips()) == ["M", "L"] && p.get_carried().starts_with("Filled in from Biba's last product, Biba Kurti COTTON:"), "picking a brand fills in from its last product", f);
    p.set_item("Palazzo".into());
    p.invoke_detail_typed(ITEM, "Palazzo".into());
    check(p.get_sug_add() == "Add Palazzo as a new item", "an item not on the list offers the owner to add it", f);
    p.invoke_detail_add(ITEM, "Palazzo".into());
    check(p.get_item() == "Palazzo" && c.store.borrow().listed_value(Detail::Item, "PALAZZO").ok().flatten().is_some(), "the owner adds an item while adding a product", f);
    // The drop-down shows the whole list without typing, whatever the box holds.
    p.invoke_detail_open(ITEM);
    let all_items = c.store.borrow().detail_values(Detail::Item).map(|v| v.len()).unwrap_or(0);
    check(p.get_sug().row_count() == all_items && all_items >= 2 && p.get_sug_slot() == ITEM, &format!("opening the item box lists every item ({} of {all_items})", p.get_sug().row_count()), f);
    p.set_item("Kurti".into());
    p.invoke_detail_picked(ITEM, "Kurti".into());
    p.set_model("Straight".into());
    p.invoke_detail_typed(MODEL, "Straight".into());
    check(p.get_sug_add() == "Add Straight as a new model or design", "a model not on the list offers the owner to add it", f);
    p.invoke_detail_add(MODEL, "Straight".into());
    p.invoke_remove_chip(SIZES, 1);
    p.invoke_detail_accepted(COLOURS, "teal".into());
    check(strings(p.get_size_chips()) == ["M"] && strings(p.get_colour_chips()) == ["TEAL"], "sizes and colours are chips picked from the lists", f);
    p.invoke_detail_accepted(COLOURS, "Sea foam".into());
    check(strings(p.get_colour_chips()) == ["TEAL"] && p.get_sug_note().starts_with("Sea foam is not on your list of colours"), "a colour not on the list is not kept", f);
    let fabric = (0..p.get_details().row_count()).find(|i| p.get_details().row_data(*i).is_some_and(|d| d.name == "Fabric"));
    check(fabric.is_some(), "Add product offers the fabric from the shop's details", f);
    if let Some(i) = fabric {
        p.invoke_detail_picked(ROWS + i as i32, "Cotton".into());
    }
    p.set_price("899".into());
    let tick = p.get_focus_name();
    p.invoke_save_and_next();
    let saved = c.store.borrow().products("biba kurti straight").ok().and_then(|v| v.into_iter().next());
    if !p.get_error().is_empty() {
        eprintln!("       add product says: {}", p.get_error());
    }
    check(
        saved.as_ref().is_some_and(|x| x.name == "Biba Kurti STRAIGHT" && x.brand == "Biba" && x.section.is_empty() && x.category.is_empty())
            && saved.as_ref().is_some_and(|x| c.store.borrow().product_attributes(x.id).unwrap_or_default() == [("Fabric".to_string(), "Cotton".to_string())])
            && p.get_item().is_empty()
            && p.get_brand() == "Biba"
            && p.get_focus_name() == tick + 1
            && p.get_carried().contains("Biba Kurti STRAIGHT"),
        "the name is made from brand, item, and model, and Save and add another keeps the details",
        f,
    );
    let Some(saved) = saved else { return };

    // Models belong to their brand: Biba's are not offered for another brand, and changing the
    // brand marks a model that is not the new brand's at once.
    let _ = c.store.borrow_mut().add_detail_value(&c.actor(), Detail::Brand, "Rangriti");
    let (brand0, item0) = (p.get_brand(), p.get_item());
    p.set_brand("Rangriti".into());
    p.invoke_detail_picked(BRAND, "Rangriti".into());
    p.invoke_detail_open(MODEL);
    check(values(p.get_sug()).is_empty() && p.get_sug_note().starts_with("No Rangriti models and designs on your list yet"), &format!("another brand is not offered Biba's models ({})", p.get_sug_note()), f);
    p.set_brand("Biba".into());
    p.invoke_detail_picked(BRAND, "Biba".into());
    p.invoke_detail_open(MODEL);
    check(values(p.get_sug()).contains(&"STRAIGHT".to_string()), "Biba's models are offered for Biba", f);
    p.set_model("Straight".into());
    p.invoke_detail_picked(MODEL, "Straight".into());
    p.set_brand("Rangriti".into());
    p.invoke_detail_picked(BRAND, "Rangriti".into());
    check(slot(p.get_field_errors(), MODEL).starts_with("Straight is not on your list of Rangriti models and designs"), "changing the brand marks a model that is not the new brand's", f);
    p.set_brand(brand0);
    p.set_item(item0);
    p.set_model("".into());

    p.set_item("Kurti".into());
    p.set_model("Straight".into());
    p.invoke_detail_picked(COLOURS, "Red".into());
    p.set_price("899".into());
    p.invoke_save();
    check(p.get_error().contains("Biba Kurti STRAIGHT is already a product"), "the same brand, item, and model twice is refused", f);
    p.invoke_start_empty();
    p.set_item("Shirt".into());
    p.set_brand("Zara".into());
    p.set_price("1299".into());
    p.invoke_save();
    check(!p.get_error().is_empty() && !slot(p.get_field_errors(), BRAND).is_empty() && c.store.borrow().products("zara").ok().is_some_and(|v| v.is_empty()), "a brand not on the list is refused", f);
    p.set_brand("".into());
    p.set_item("Banian".into());
    p.invoke_save();
    check(slot(p.get_field_errors(), ITEM).starts_with("Not on your list of items") && c.store.borrow().products("banian").ok().is_some_and(|v| v.is_empty()), "an item not on the list is refused", f);
    p.invoke_start_empty();
    check(p.get_brand().is_empty() && p.get_department().is_empty() && p.get_carried().is_empty() && p.get_size_chips().row_count() == 0, "Start empty clears what was filled in", f);

    // Edit product (the Add product page, filled in) picks from the lists too.
    let window = c.ui();
    let app = window.global::<crate::App>();
    open_detail(c, saved.id);
    p.invoke_edit_product();
    check(
        app.get_page() == "product-new" && p.get_editing() == saved.id as i32 && p.get_item() == "Kurti" && p.get_model() == "STRAIGHT" && p.get_details().row_count() == 1 && p.get_drafts().row_count() > 0,
        "Edit opens the product's page filled in: item, model, details, and its sizes",
        f,
    );
    p.set_model("Straight cut".into());
    p.invoke_save();
    check(app.get_page() == "product-new" && !p.get_error().is_empty(), "Edit refuses a model not on the brand's list", f);
    p.invoke_detail_add(crate::lists::MODEL, "Straight cut".into());
    let added = p.get_model() == "STRAIGHT CUT" && c.store.borrow().listed_value(Detail::Model("Biba".into()), "straight CUT").ok().flatten().is_some();
    // Kept as it was for the later steps; a new price on the first size saves with it.
    p.set_model("Straight".into());
    p.invoke_edit_draft(0, "price".into(), "1099".into());
    p.invoke_save();
    let first = c.store.borrow().product_variants(saved.id).unwrap_or_default().into_iter().next();
    check(added && app.get_page() == "product-detail" && first.is_some_and(|v| v.price == retail_domain::Paise::from_rupees(1099)), "the owner adds a model to Biba's list on Edit, and a size's new price saves", f);

    // Lists: add a look-alike brand, remove it, refuse removing a used brand, rename Biba
    // everywhere (the names follow), then merge it back into Biba; add a detail.
    go(c, "products");
    p.invoke_open_details();
    let row = |name: &str| {
        let rows = p.get_details_rows();
        (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == name)
    };
    let lists = strings(p.get_details_lists());
    check(
        p.get_details_open() && lists.starts_with(&["Brands".to_string(), "Items".to_string(), "Sub-items".to_string(), "Models and designs".to_string()]) && lists.contains(&"Fabric".to_string()) && row("Biba").is_some_and(|r| r.a == "2") && p.get_add_button() == "Add a brand",
        "Lists shows every list, and each brand with its products",
        f,
    );
    // Models are kept brand by brand.
    p.set_details_view(3);
    p.invoke_details_view_changed(3);
    let brands = strings(p.get_details_brands());
    if let Some(at) = brands.iter().position(|b| b == "Biba") {
        p.set_details_brand(at as i32);
        p.invoke_details_brand_changed(at as i32);
    }
    check(
        p.get_details_model() && brands.first().is_some_and(|b| b == "No brand") && row("STRAIGHT").is_some() && p.get_add_button() == "Add a model or design" && p.get_details_summary().contains("offered only for Biba products"),
        "Lists keeps models brand by brand",
        f,
    );
    p.set_details_view(0);
    p.invoke_details_view_changed(0);
    p.invoke_add_detail();
    p.set_rename_to("Bibba".into());
    p.invoke_rename_typed("Bibba".into());
    check(p.get_rename_action() == "Add anyway" && values(p.get_sug_rename()) == ["Biba"], "adding a look-alike asks for a second look", f);
    p.invoke_rename_typed("biba".into());
    check(p.get_sug_rename().row_count() == 0 && p.get_rename_effect().contains("already on your list"), "a name typed in full closes the list, so the note shows", f);
    p.invoke_rename_typed("Bibba".into());
    p.invoke_save_rename();
    let bibba = row("Bibba");
    check(!p.get_rename_open() && bibba.as_ref().is_some_and(|r| r.a == "0" && r.sub == "Not used yet"), "the owner adds a brand in Lists", f);
    if let Some(r) = bibba {
        p.invoke_remove_detail(r.id);
    }
    check(row("Bibba").is_none(), "a brand no product uses is removed", f);
    if let Some(r) = row("Biba") {
        p.invoke_remove_detail(r.id);
    }
    check(row("Biba").is_some() && p.get_dialog_error().starts_with("2 products use Biba"), "a brand products use is not removed", f);
    let Some(biba) = row("Biba") else { return };
    p.invoke_rename_detail(biba.id);
    p.set_rename_to("Biba Apparel".into());
    p.invoke_rename_typed("Biba Apparel".into());
    check(p.get_rename_open() && p.get_rename_action() == "Rename" && p.get_rename_effect().contains("2 products"), "renaming says what will change", f);
    p.invoke_save_rename();
    check(
        !p.get_rename_open() && row("Biba Apparel").is_some() && row("Biba").is_none() && c.store.borrow().products("").ok().is_some_and(|v| v.iter().any(|x| x.name == "Biba Apparel Kurti STRAIGHT")),
        "a brand is renamed on every product, and their names follow",
        f,
    );
    p.invoke_add_detail();
    p.set_rename_to("Biba".into());
    p.invoke_save_rename();
    if let Some(apparel) = row("Biba Apparel") {
        p.invoke_rename_detail(apparel.id);
        p.set_rename_to("biba".into());
        p.invoke_rename_typed("biba".into());
        let merging = p.get_rename_action() == "Merge" && p.get_rename_effect().contains("become one brand");
        p.invoke_save_rename();
        check(merging && row("Biba").is_some_and(|r| r.a == "2") && row("Biba Apparel").is_none(), "renaming to another brand's name merges the two in its spelling", f);
    } else {
        check(false, "Biba Apparel listed after the rename", f);
    }
    // A new detail, with a value on its list, then taken off again while no product uses it.
    p.invoke_add_kind();
    p.set_rename_to("Sleeve".into());
    p.invoke_save_rename();
    check(p.get_details_other() && p.get_details_name() == "Sleeve" && strings(p.get_details_lists()).contains(&"Sleeve".to_string()), "the owner adds a detail, Sleeve", f);
    p.invoke_add_detail();
    p.set_rename_to("Elbow".into());
    p.invoke_save_rename();
    check(row("Elbow").is_some(), "the new detail gets its values", f);
    p.invoke_remove_kind();
    check(!strings(p.get_details_lists()).contains(&"Sleeve".to_string()) && c.store.borrow().detail_kinds().ok().is_some_and(|k| !k.contains(&"Sleeve".to_string())), "a detail no product uses is removed", f);
    p.set_details_open(false);
}

/// Bank accounts and UPI (UPI QR PRD §11): the owner names the bank account, adds a second
/// one and a UPI ID on each, tests the QR, moves old UPI money, and takes UPI at the counter
/// on screen and printed with a QR that waits until it is marked received or not paid.
fn upi_qr(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use crate::Upi;
    let ui = c.ui();
    let u = ui.global::<Upi>();
    let rows = |u: &Upi| -> Vec<crate::BankUpiRow> {
        let r = u.get_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    let bal = |code: &str| c.store.borrow().account_balance(code).unwrap_or_default();
    // Ten more kurtis, so the bills below need no owner approval.
    {
        let owner = c.actor();
        let mut st = c.store.borrow_mut();
        let vendor = st.vendors("").ok().and_then(|v| v.first().map(|v| v.id)).unwrap_or(0);
        let draft = retail_store::purchase::PurchaseDraft {
            vendor_id: vendor,
            supplier_bill_no: "M-UPI".into(),
            bill_date: retail_store::clock::today(),
            received_date: retail_store::clock::today(),
            bill_discount: Default::default(),
            round_off: Paise::ZERO,
            notes: String::new(),
            lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: m.variant_id, qty: Qty::units(10), rate: Paise::from_rupees(520), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
        };
        let posted = st.save_purchase_draft(&owner, None, &draft).and_then(|id| st.post_purchase(&owner, id, &[]));
        check(posted.is_ok(), "ten more kurtis for the UPI bills", f);
    }
    go(c, "settings");
    let first = rows(&u);
    check(first.len() == 1 && first[0].is_bank && first[0].title == "Bank account", "Settings lists the shop's bank account, with no UPI ID yet", f);
    let Some(sbi) = first.first().map(|r| r.id) else { return };
    u.invoke_edit_bank(sbi);
    u.set_b_name("SBI current account".into());
    u.set_b_bank("State Bank of India".into());
    u.set_b_last4("4321".into());
    u.set_b_ifsc("SBIN0001234".into());
    u.invoke_save_bank();
    u.invoke_add_bank();
    u.set_b_name("HDFC savings".into());
    u.set_b_ifsc("HDFC1000123".into());
    u.invoke_save_bank();
    check(u.get_bank_open() && u.get_b_error().contains("IFSC"), "a wrong IFSC is explained", f);
    u.set_b_ifsc("".into());
    u.invoke_save_bank();
    let banks = rows(&u);
    check(
        !u.get_bank_open() && banks.len() == 2 && banks[0].title == "SBI current account" && banks[0].sub.contains("account ending 4321") && banks[1].title == "HDFC savings",
        "the owner names the bank account and adds a second one",
        f,
    );
    let Some(hdfc) = banks.get(1).map(|r| r.id) else { return };
    u.invoke_add_id(sbi);
    u.set_id_upi("selftest".into());
    u.invoke_save_id();
    check(u.get_id_open() && u.get_id_error().contains("@"), "a UPI ID without @ is refused", f);
    u.set_id_upi("SelfTest@SBI".into());
    u.invoke_save_id();
    check(
        !u.get_id_open() && u.get_qr_open() && u.get_qr_mode() == "test" && u.get_qr_amount() == "₹1.00" && u.get_qr_payee().contains("selftest@sbi"),
        "a new UPI ID opens its ₹1 test QR straight away",
        f,
    );
    u.invoke_mark_tested();
    let ids: Vec<crate::BankUpiRow> = rows(&u).into_iter().filter(|r| !r.is_bank).collect();
    check(!u.get_qr_open() && ids.len() == 1 && ids[0].is_default && ids[0].tested && ids[0].test_note.starts_with("Tested on"), "the first UPI ID is the counter default, marked tested", f);
    u.invoke_add_id(hdfc);
    u.set_id_upi("selftest@hdfcbank".into());
    u.set_id_cashier(false);
    u.invoke_save_id();
    u.set_qr_open(false);
    let old = bal(acct::UPI_CLEARING);
    if old.0 > 0 {
        check(u.get_old_upi().contains(&old.format_inr()), "UPI money from before is shown, to be moved", f);
        u.invoke_open_move();
        u.set_move_bank(0);
        u.invoke_confirm_move();
        check(bal(acct::UPI_CLEARING).is_zero() && u.get_old_upi().is_empty(), "old UPI money moved to the bank account in one entry", f);
    }

    // UPI on screen at the counter: the customer scans, the cashier sees it on the phone.
    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(1);
    b.invoke_payment_changed();
    check(b.get_upi_ready() && b.get_upi_part() && b.get_upi_choices().row_count() == 2, "UPI at the counter offers the owner both UPI IDs", f);
    let bank_before = bal(acct::BANK);
    b.invoke_show_qr();
    let total = Paise::parse(&u.get_qr_amount()).unwrap_or_default();
    check(u.get_qr_open() && u.get_qr_mode() == "counter" && total.0 > 0, "Show QR puts the exact amount on screen", f);
    u.invoke_qr_finish();
    check(b.get_finished() && !u.get_qr_open() && bal(acct::BANK) - bank_before == total, "UPI received on screen goes straight to the SBI book", f);
    b.invoke_new_bill();

    // Split: cash ₹500 and the rest printed as a QR that waits.
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(3);
    b.set_split_cash("500".into());
    b.set_split_upi((total - Paise::from_rupees(500)).to_plain().into());
    b.invoke_payment_changed();
    b.invoke_print_with_qr();
    let rest = total - Paise::from_rupees(500);
    check(
        b.get_finished() && b.get_done_waiting() == format!("Waiting for {} by UPI", rest.format_inr()).as_str() && b.get_waiting_count() == 1 && bal(acct::UPI_WAITING) == rest,
        "Print with QR finishes the bill and keeps the UPI part waiting",
        f,
    );
    let invoice = c.store.borrow().upi_waiting().ok().and_then(|w| w.first().map(|w| w.invoice_id)).unwrap_or(0);
    let number = c.store.borrow().invoice(invoice).map(|i| i.number).unwrap_or_default();
    let data = crate::print::invoice_data(&c.store.borrow(), invoice, "58", false);
    check(
        data.as_ref().is_ok_and(|d| d.upi.as_ref().is_some_and(|q| q.caption == format!("Scan to pay {} by UPI", rest.format_inr()) && q.note == format!("Bill {number}") && q.link.is_empty())
            && d.payments.iter().any(|p| p == &format!("To pay by UPI {}", rest.format_inr()))),
        "the receipt has one QR for the UPI part, with the bill number",
        f,
    );
    check(crate::print::invoice_data(&c.store.borrow(), invoice, "80", true).is_ok_and(|d| d.upi.is_some_and(|q| q.link.starts_with("upi://pay?pa=selftest@sbi"))), "the shared PDF also has the tappable UPI link", f);
    go(c, "money");
    let a = ui.global::<crate::Admin>();
    check(!number.is_empty() && a.get_cl_waiting().contains(&number), "the day's closing names the bill still waiting for UPI", f);
    let refused = {
        let owner = c.actor();
        c.store.borrow_mut().close_day(&owner, Paise::ZERO, Paise::ZERO, retail_store::closing::CashOut::Owner, "").err().map(|e| e.to_string()).unwrap_or_default()
    };
    check(!number.is_empty() && refused.contains(&number), "the day cannot be closed while a bill waits for UPI", f);

    // Part arrives; the rest is kept as a walk-in's dues with the owner's say.
    u.invoke_received(b.get_done_wait_id());
    u.set_recv_amount((rest - Paise::from_rupees(100)).to_plain().into());
    u.set_recv_utr("1234".into());
    u.invoke_confirm_received();
    check(u.get_recv_open() && u.get_recv_error().contains("12 digits"), "a short UPI reference is explained", f);
    u.set_recv_utr("432109876543".into());
    let sbi_before = bal(acct::BANK);
    u.invoke_confirm_received();
    check(!u.get_recv_open() && bal(acct::BANK) - sbi_before == rest - Paise::from_rupees(100) && bal(acct::UPI_WAITING) == Paise::from_rupees(100), "money received goes to the bank; the rest keeps waiting", f);
    let wait = c.store.borrow().upi_waiting().ok().and_then(|w| w.first().map(|w| w.id)).unwrap_or(0);
    u.invoke_not_paid(wait as i32);
    u.set_np_how(3);
    u.set_np_phone("9123456780".into());
    u.set_np_name("Selftest Walk-in".into());
    u.invoke_confirm_not_paid();
    let customer = c.store.borrow().customers("Selftest Walk-in").ok().and_then(|v| v.into_iter().next());
    check(
        !u.get_np_open() && customer.as_ref().is_some_and(|x| x.dues == Paise::from_rupees(100)) && bal(acct::UPI_WAITING).is_zero() && b.get_waiting_count() == 0 && b.get_done_waiting().is_empty(),
        "the rest becomes the walk-in customer's dues, and nothing waits",
        f,
    );
    if let Some(cust) = customer {
        let st = crate::people::statement_data(c, "customer", cust.id);
        check(st.upi.as_ref().is_some_and(|q| q.caption == "Scan to pay ₹100.00 by UPI" && q.note.starts_with("Statement ")), "the customer's statement has one QR for what they owe", f);
        check(crate::print::invoice_data(&c.store.borrow(), invoice, "58", false).is_ok_and(|d| d.upi.is_some_and(|q| q.caption.contains("₹100.00"))), "a reprint of the bill asks only for what is still owed", f);
    }

    // Another printed with a QR, then paid in cash instead.
    go(c, "bill");
    b.invoke_new_bill();
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(1);
    b.invoke_payment_changed();
    b.invoke_print_with_qr();
    let cash_before = bal(acct::CASH);
    u.invoke_not_paid(b.get_done_wait_id());
    u.set_np_how(0);
    u.invoke_confirm_not_paid();
    check(bal(acct::CASH) - cash_before == total && bal(acct::UPI_WAITING).is_zero(), "not paid, paid in cash instead", f);
    b.invoke_new_bill();

    // UPI marked received by mistake (UPI QR PRD §5.4): finished as "UPI received", then the
    // owner takes it back from the bill window; the bill waits again and its copy has the QR.
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(1);
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let paid = c.store.borrow().invoices("", Some(retail_store::clock::today()), None, 1).ok().and_then(|v| v.into_iter().next());
    if let Some(paid) = paid {
        let p = ui.global::<crate::People>();
        go(c, "bills");
        let listed = slint::Model::iter(&p.get_bills()).find(|r| r.id as i64 == paid.id).map(|r| r.note.to_string()).unwrap_or_default();
        check(listed == "UPI", "the bills list says how each bill was paid", f);
        p.invoke_open_bill(paid.id as i32);
        let says = slint::Model::iter(&p.get_bd_pays()).any(|l| l.starts_with("Paid by UPI to SBI"));
        check(says && slint::Model::row_count(&p.get_bd_upi_parts()) == 1, "a bill paid by UPI says where it went and offers UPI money did not come", f);
        // A copy prints the bill as it was paid: its UPI QR, boxed as paid, never a link.
        let paid_qr = |shared: bool| crate::print::invoice_data(&c.store.borrow(), paid.id, "80", shared).ok().and_then(|d| d.payments.iter().any(|l| l.starts_with("Paid by UPI")).then_some(d.upi).flatten());
        check(
            paid_qr(false).is_some_and(|q| q.caption == format!("Paid {} by UPI", total.format_inr()) && q.mark.starts_with("PAID")) && paid_qr(true).is_some_and(|q| q.link.is_empty()),
            "a copy of a paid UPI bill says Paid by UPI and prints its QR marked paid",
            f,
        );
        let bank_before = bal(acct::BANK);
        p.set_bd_na_index(0);
        p.set_bd_na_reason("  ".into());
        p.set_bd_na_open(true);
        p.invoke_upi_not_arrived();
        check(p.get_bd_na_open() && !p.get_dialog_error().is_empty() && bal(acct::BANK) == bank_before, "taking UPI back needs a reason", f);
        p.set_bd_na_reason("Selftest: the customer's app showed failed".into());
        p.invoke_upi_not_arrived();
        let waits = c.store.borrow().upi_waiting().unwrap_or_default();
        let wait = waits.iter().find(|w| w.invoice_id == paid.id).map(|w| w.id);
        check(
            wait.is_some() && bank_before - bal(acct::BANK) == total && bal(acct::UPI_WAITING) == total && !p.get_bd_na_open(),
            "UPI that did not come leaves the bank book and waits again",
            f,
        );
        let to_pay = crate::print::invoice_data(&c.store.borrow(), paid.id, "80", false).ok().and_then(|d| d.upi);
        check(to_pay.as_ref().is_some_and(|q| q.caption == format!("Scan to pay {} by UPI", total.format_inr()) && q.mark.is_empty()), "its copy now prints the QR for it", f);
        if let Some(w) = wait {
            u.invoke_print_again(w as i32);
            u.invoke_received(w as i32);
            u.set_recv_utr("".into());
            u.invoke_confirm_received();
        }
        check(bal(acct::UPI_WAITING).is_zero() && bal(acct::BANK) == bank_before, "when it comes, Money received puts it back in the bank", f);
        check(
            paid_qr(false).is_some_and(|q| !q.mark.is_empty() && to_pay.as_ref().is_some_and(|t| t.svg == q.svg)),
            "once paid, its copy prints the same QR it was printed with, marked paid",
            f,
        );
        // The owner takes ₹30 off and prints it again: the QR is still there, marked paid with
        // what is left of the UPI (dad's report, 2026-12-25).
        let bars = |id: i64| crate::print::invoice_data(&c.store.borrow(), id, "80", false).map(|d| d.bill_bars).unwrap_or_default();
        let bars_before = bars(paid.id);
        p.invoke_open_bill(paid.id as i32);
        p.invoke_edit_bill();
        check(b.get_pay_mode() == 1, "a UPI bill opens for editing with UPI chosen", f);
        b.set_discount_open(true);
        b.set_bill_discount("30".into());
        b.invoke_apply_discount();
        b.invoke_finish();
        let edited = c.store.borrow().invoices("", None, None, 50).unwrap_or_default().into_iter().find(|x| x.number == paid.number);
        let left = total - Paise::from_rupees(30);
        for width in ["58", "80"] {
            let d = edited.as_ref().and_then(|e| crate::print::invoice_data(&c.store.borrow(), e.id, width, false).ok());
            check(
                d.as_ref().is_some_and(|d| d.upi.as_ref().is_some_and(|q| q.mark.starts_with("PAID") && q.caption == format!("Paid {} by UPI", left.format_inr())) && d.payments.iter().any(|l| *l == format!("Paid earlier by UPI {}", left.format_inr()))),
                "an edited UPI bill still prints its QR, marked paid",
                f,
            );
        }
        check(!bars_before.is_empty() && edited.as_ref().is_some_and(|e| bars(e.id) == bars_before), "an edited bill prints the same bill barcode", f);
        b.invoke_new_bill();
        p.set_bd_open(false);
        go(c, "bill");
    }

    // Reports split UPI by bank account.
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(8);
    a.set_r_book(4);
    a.set_period(0);
    a.invoke_report_changed();
    let r = a.get_r_rows();
    let upi_row = (0..r.row_count()).filter_map(|i| r.row_data(i)).find(|x| x.title == "UPI · SBI current account");
    check(upi_row.is_some(), "payments by mode names the bank account UPI went to", f);
    a.set_r_book(2);
    a.invoke_report_changed();
    check(a.get_r_summary().starts_with("Bank accounts today: SBI current account started at") && a.get_r_summary().contains("HDFC savings"), "the bank book has a book for each bank account", f);
    a.set_r_book(0);
    a.set_report(0);
}

/// Part paid on New bill, and the rest collected on the bill: the tick is never on by itself,
/// Finish asks who pays the rest, a held bill keeps it, the copy says what is left, and a bill
/// still waiting for its QR is edited and printed with a new one.
fn part_paid(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use retail_domain::accounting::acct;
    eprintln!("selftest: part paid");
    let ui = c.ui();
    let b = ui.global::<Bill>();
    let p = ui.global::<People>();
    let u = ui.global::<crate::Upi>();
    let rs = Paise::from_rupees;
    let Some(st) = c.bill_state.borrow().clone() else { return check(false, "New bill is ready", f) };
    let bal = |code| c.store.borrow().account_balance(code).unwrap_or_default();
    let newest = || c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next();
    let start = || {
        go(c, "bill");
        b.invoke_new_bill();
        b.invoke_scan(m.barcode.clone().into());
    };
    let total = || Paise::parse(&b.get_total()).unwrap_or_default();
    let in_stock = || c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    let m_stock = in_stock();

    // Cash below the total: how much is left and to tick Part paid; ticking keeps what was typed.
    start();
    let bill = total();
    let rest = bill - rs(200);
    b.set_cash_given("200".into());
    b.invoke_cash_changed();
    check(!b.get_part_paid() && !b.get_can_finish() && b.get_left_to_pay().is_empty() && b.get_message() == format!("{} is left to pay. Tick Part paid if they pay it later.", rest.format_inr()).as_str(), &format!("cash below the total says what is left and never ticks Part paid ({})", b.get_message()), f);
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    check(b.get_paid_now() == "200" && b.get_cash_given().is_empty() && b.get_can_finish() && b.get_left_to_pay() == fmt::money_short(rest), "ticking Part paid keeps the cash typed and says what is left", f);
    b.set_part_paid(false);
    b.invoke_part_paid_changed();
    check(b.get_cash_given() == "200" && b.get_paid_now().is_empty() && b.get_left_to_pay().is_empty(), "taking the tick off puts the cash back", f);
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    b.set_paid_now((bill + rs(1)).to_plain().into());
    b.invoke_payment_changed();
    check(!b.get_can_finish() && b.get_message().starts_with("Paid now is more than"), "Paid now is never more than the bill", f);
    // Split adds up to the bill, unless Part paid is ticked.
    b.set_part_paid(false);
    b.invoke_part_paid_changed();
    b.set_pay_mode(3);
    b.set_split_cash("100".into());
    b.set_split_card("100".into());
    b.invoke_payment_changed();
    check(!b.get_can_finish() && b.get_message().contains("Tick Part paid"), "a split below the total asks for Part paid", f);
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    check(b.get_can_finish() && b.get_left_to_pay() == fmt::money_short(rest), "a split with Part paid leaves the rest", f);
    b.set_split_cash("".into());
    b.set_split_card("".into());
    b.set_pay_mode(0);
    b.set_paid_now("200".into());
    b.invoke_payment_changed();

    // A held bill keeps it, and the next one starts without it.
    b.invoke_hold();
    check(!b.get_part_paid() && b.get_paid_now().is_empty(), "the next bill starts without Part paid", f);
    let held = c.store.borrow().held_bills().unwrap_or_default().iter().map(|h| h.id).max().unwrap_or(0);
    b.invoke_resume(held as i32);
    check(b.get_part_paid() && b.get_paid_now() == "200" && b.get_left_to_pay() == fmt::money_short(rest), "a held bill keeps Part paid and what was paid", f);

    // Finish asks who pays the rest: nobody chosen, then a name without a mobile.
    b.set_walk_in(true);
    b.invoke_payment_changed();
    let before = newest().map_or(0, |x| x.id);
    check(b.get_payer_missing() == 1 && b.get_can_finish(), "a walk-in bill with money left asks who will pay the rest", f);
    b.set_cust_phone("".into());
    b.set_cust_name("Selftest Meena".into());
    b.invoke_customer_save();
    check(b.get_payer_missing() == 2, "a name without a mobile is not enough", f);
    b.invoke_open_customer();
    check(b.get_customer_open() && b.get_cust_error().contains("mobile number is needed"), "the customer window says a mobile is needed", f);
    check(newest().map_or(0, |x| x.id) == before, "nothing is saved before that", f);
    b.set_customer_open(false);
    // A saved customer without a mobile is still that customer.
    let who = {
        let owner = c.actor();
        c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Selftest Meena".into(), ..Default::default() }).unwrap_or(0)
    };
    st.borrow_mut().cart.customer = Some(retail_store::sales::CartCustomer { id: Some(who), name: "Selftest Meena".into(), ..Default::default() });
    crate::bill::refresh(c, &st);
    b.invoke_open_customer();
    b.invoke_customer_save();
    check(b.get_payer_missing() == 0 && st.borrow().cart.customer.as_ref().and_then(|x| x.id) == Some(who), "a saved customer without a mobile stays on the bill", f);
    let cash = bal(acct::CASH);
    b.invoke_finish();
    check(b.get_finished() && b.get_done_due() == format!("{} left to pay", rest.format_inr()).as_str() && bal(acct::CASH) - cash == rs(200), "the bill is saved with ₹200 paid and the rest left", f);
    let Some(sale) = newest() else { return check(false, "the part-paid bill is saved", f) };
    check(c.store.borrow().customer(who).is_ok_and(|x| x.dues == rest), "the rest is on that customer's account", f);
    b.invoke_new_bill();

    // The bill window and the copy say what is left; Collect there takes it on this bill.
    go(c, "bills");
    let copy = || crate::print::invoice_data(&c.store.borrow(), sale.id, "80", false).ok();
    p.invoke_open_bill(sale.id as i32);
    check(p.get_bd_left() == fmt::money_short(rest) && p.get_bd_paid() == "₹200" && p.get_bd_can_collect(), "the bill window says what is paid and what is left", f);
    check(copy().is_some_and(|d| d.payments.is_empty() && d.money.as_ref().is_some_and(|x| x.left == fmt::money_short(rest).as_str() && x.paid.len() == 1) && d.upi.is_some_and(|q| q.caption == format!("Scan to pay {} by UPI", rest.format_inr()))), "its copy has the money box and a QR for what is left", f);
    p.invoke_reprint(sale.id as i32, "thermal".into());
    p.invoke_bd_collect();
    check(p.get_collect_open() && p.get_collect_amount() == rest.to_plain().as_str() && p.get_collect_title().contains(&sale.number), "Collect opens on this bill with what is left filled in", f);
    p.set_collect_amount((rest + rs(1)).to_plain().into());
    p.invoke_save_collect();
    check(p.get_collect_open() && p.get_dialog_error().contains("left to pay"), "more than what is left is refused", f);
    p.set_collect_amount("50".into());
    p.set_collect_mode(2);
    p.invoke_save_collect();
    let after = rest - rs(50);
    check(!p.get_collect_open() && p.get_bd_open() && p.get_bd_left() == fmt::money_short(after) && p.get_bd_paid() == "₹250", "the bill window stays open with the new amount left", f);
    check(slint::Model::iter(&p.get_bills()).any(|r| r.id as i64 == sale.id && r.b == after.format_inr().as_str() && r.note == "Cash + Card"), "the bills list says what is left now", f);
    p.invoke_edit_bill();
    check(b.get_editing().is_empty(), "a bill collected on is not edited", f);
    p.invoke_open_bill(sale.id as i32);
    p.invoke_bd_collect();
    p.invoke_save_collect();
    check(p.get_bd_left().is_empty() && p.get_bd_settled() == "Paid in full" && !p.get_bd_can_collect() && c.store.borrow().customer(who).is_ok_and(|x| x.dues.is_zero()), "once the rest is in, the bill is paid in full", f);
    check(copy().is_some_and(|d| d.upi.is_none() && d.money.is_some_and(|x| x.left.is_empty() && x.paid.len() == 3)), "its copy says paid in full, with each payment", f);
    p.set_bd_open(false);

    // Nothing paid when it was made, then all of it on the customer's account: the list says so.
    start();
    st.borrow_mut().cart.customer = Some(retail_store::sales::CartCustomer { id: Some(who), name: "Selftest Meena".into(), ..Default::default() });
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let Some(later) = newest() else { return };
    let words = || newest().map(|x| crate::people::paid_words(&x)).unwrap_or_default();
    check(later.id != sale.id && words() == "Not paid", "a bill with nothing paid says Not paid", f);
    go(c, "customers");
    p.invoke_collect(who as i32);
    check(p.get_collect_title() == "Collect from Selftest Meena" && p.get_collect_amount() == later.total.to_plain().as_str(), "Collect on the account is for all they owe", f);
    p.invoke_save_collect();
    check(words() == "On account" && newest().is_some_and(|x| x.due.is_zero()), "paid on the account, the list says On account", f);
    // Never paid and all of it brought back: nothing is left, and it does not say paid in full.
    start();
    st.borrow_mut().cart.customer = Some(retail_store::sales::CartCustomer { id: Some(who), name: "Selftest Meena".into(), ..Default::default() });
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let Some(gone) = newest() else { return };
    let owner = c.actor();
    let line = c.store.borrow().return_info(gone.id).ok().map(|i| i.lines[0].line_id).unwrap_or(0);
    let back = retail_store::returns::ReturnRequest {
        invoice_id: gone.id, lines: vec![(line, retail_domain::Qty::ONE)], reason: "Size does not fit".into(), destination: retail_store::returns::Destination::Available,
        settlement: retail_store::returns::Settlement::Refund(retail_domain::accounting::PaymentMode::Cash), client_key: retail_store::sales::new_client_key(), late_override: None,
        condition: String::new(), responsibility: String::new(), claim: String::new(),
    };
    check(c.store.borrow_mut().post_return(&owner, &back).is_ok(), "the unpaid piece comes back", f);
    go(c, "bills");
    p.invoke_open_bill(gone.id as i32);
    check(p.get_bd_left().is_empty() && p.get_bd_settled() == "Nothing left", &format!("a returned bill never paid does not say paid in full ({})", p.get_bd_settled()), f);
    p.set_bd_open(false);

    // Printed with a QR and not paid yet: ₹30 comes off, and a new QR asks for the new total.
    start();
    b.set_walk_in(true);
    b.set_pay_mode(1);
    b.invoke_payment_changed();
    b.invoke_print_with_qr();
    let Some(qr) = newest() else { return };
    let waiting = bal(acct::UPI_WAITING);
    b.invoke_new_bill();
    p.invoke_open_bill(qr.id as i32);
    p.invoke_edit_bill();
    check(b.get_editing() != "" && b.get_pay_mode() == 1 && !b.get_part_paid() && b.get_editing_waiting() == fmt::money_short(qr.total), "a bill waiting for its QR opens for editing with UPI chosen, and says to take the old paper back", f);
    b.set_discount_open(true);
    b.set_bill_discount("30".into());
    b.invoke_apply_discount();
    b.invoke_print_with_qr();
    let edited = c.store.borrow().invoices(&qr.number, None, None, 1).unwrap_or_default().into_iter().next();
    check(
        edited.is_some_and(|e| e.id != qr.id && crate::print::invoice_data(&c.store.borrow(), e.id, "80", false).is_ok_and(|d| d.upi.is_some_and(|q| q.caption == format!("Scan to pay {} by UPI", (qr.total - rs(30)).format_inr()))))
            && waiting - bal(acct::UPI_WAITING) == rs(30),
        "the edited bill waits for its new total, with a new QR",
        f,
    );
    b.invoke_new_bill();
    let wait = c.store.borrow().upi_waiting().unwrap_or_default().iter().find(|w| w.number == qr.number).map(|w| w.id);
    if let Some(w) = wait {
        u.invoke_received(w as i32);
        u.set_recv_utr("".into());
        u.invoke_confirm_received();
    }

    // Open on New bill to be edited, its customer is changed and its QR is paid: the edit goes
    // on from there. It stays with the new customer, and that UPI is not counted again.
    start();
    st.borrow_mut().cart.customer = Some(retail_store::sales::CartCustomer { id: Some(who), name: "Selftest Meena".into(), ..Default::default() });
    b.set_part_paid(true);
    b.invoke_part_paid_changed();
    b.set_pay_mode(1);
    b.set_paid_now("200".into());
    b.invoke_payment_changed();
    b.invoke_print_with_qr();
    b.invoke_new_bill();
    let Some(open) = newest() else { return };
    p.invoke_open_bill(open.id as i32);
    p.invoke_edit_bill();
    go(c, "bills");
    p.invoke_open_bill(open.id as i32);
    p.invoke_bd_change_customer();
    let w = ui.global::<crate::Whose>();
    w.set_choice(1);
    w.set_find("9876500017".into());
    w.invoke_find_edited("9876500017".into());
    w.set_new_name("Selftest Rekha".into());
    w.invoke_save(false);
    p.set_bd_open(false);
    let now = st.borrow().cart.customer.as_ref().map(|x| x.name.clone()).unwrap_or_default();
    check(!w.get_open() && now == "Selftest Rekha", &format!("a bill being edited takes its new customer ({now})"), f);
    let wait = c.store.borrow().upi_waiting().unwrap_or_default().iter().find(|w| w.number == open.number).map(|w| w.id);
    u.invoke_received(wait.unwrap_or(0) as i32);
    u.set_recv_utr("".into());
    u.invoke_confirm_received();
    go(c, "bill");
    check(b.get_editing().contains("₹200") && b.get_editing_waiting().is_empty() && b.get_paid_now().is_empty(), &format!("and knows its QR is paid ({}, {})", b.get_editing(), b.get_paid_now()), f);
    let owed = |id| c.store.borrow().customer(id).map(|x| x.dues).unwrap_or_default();
    let meena = owed(who);
    b.invoke_finish();
    b.invoke_new_bill();
    let Some(done) = c.store.borrow().invoices(&open.number, None, None, 1).unwrap_or_default().into_iter().next() else { return };
    check(done.id != open.id && done.customer_name == "Selftest Rekha" && done.due == open.total - rs(200) && owed(who) == meena, &format!("the edited bill is theirs, with the ₹200 counted once ({}, {})", done.customer_name, done.due.format_inr()), f);

    // Collected on its bill, a due to remind today leaves the menu's number at once.
    let _ = c.store.borrow().conn().execute("UPDATE sales_invoices SET date = date(date, '-21 day') WHERE id = ?1", [done.id]);
    go(c, "bills");
    let app = ui.global::<crate::App>();
    let asked = app.get_dues_attention();
    p.invoke_open_bill(done.id as i32);
    p.invoke_bd_collect();
    p.invoke_save_collect();
    p.set_bd_open(false);
    check(app.get_dues_attention() == asked - 1, "a due collected on its bill leaves the menu's number", f);
    // The pieces sold here come back in, so the later checks find the stock they expect.
    let owner = c.actor();
    let sold = m_stock - in_stock();
    let _ = c.store.borrow_mut().post_opening_stock(&owner, m.variant_id, sold, rs(200));
    check(in_stock() == m_stock, "the pieces sold are back in stock", f);
    let store = c.store.borrow();
    let (stock, inv) = store.stock_reconciles().unwrap_or_default();
    check(store.books_balance().unwrap_or(false) && stock == inv, "the books balance after part-paid bills", f);
}

/// Money still to come on the owner's phone: who owes, one customer, and the reminder to send,
/// with the words `said` on the computer.
fn phone_dues(c: &Shared, asha: i64, said: &str, f: &mut Vec<String>) {
    use retail_link::books::{Found, Question};
    let ask = |q| crate::counter::books::answer(&c.store.borrow(), q).ok();
    let key = asha.to_string();
    let owed = c.store.borrow().customer(asha).map(|x| x.dues).unwrap_or_default();
    let Some(Found::Dues(all)) = ask(Question::Dues { skip: 0 }) else { return check(false, "the phone lists who owes", f) };
    let total = c.store.borrow().account_balance(retail_domain::accounting::acct::RECEIVABLES).unwrap_or_default();
    let row = all.rows.iter().find(|r| r.key == key);
    check(all.total == total.format_inr_short() && all.count as usize == all.rows.len(), "the phone's total to come is what customers owe the shop", f);
    check(row.is_some_and(|r| r.amount == owed.format_inr_short() && r.since == "21 days" && r.late && r.reminded.is_empty()), "the phone says how much and for how long", f);
    let Some(Found::Owes(page)) = ask(Question::Owes { key: key.clone() }) else { return check(false, "the phone opens a customer who owes", f) };
    let unpaid = c.store.borrow().unpaid_charges(asha).unwrap_or_default();
    check(page.bills.len() == unpaid.len() && page.bills[0].key == format!("bill/{}", unpaid[0].number) && page.can_message && !page.reminded_today, "a customer on the phone has each unpaid bill", f);
    let opened = crate::counter::today::read(&c.store.borrow(), Some(&page.bills[0].key)).ok().and_then(|t| t.bill);
    check(opened.is_some(), "an unpaid bill opens on the phone", f);
    check(!format!("{all:?}{page:?}").contains("9811122233"), "no mobile number is in a list or a page", f);
    let Some(Found::Reminder(r)) = ask(Question::Reminder { key: key.clone() }) else { return check(false, "the phone gets the reminder to send", f) };
    check(r.phone == "919811122233" && r.words == said, "the reminder on the phone has the computer's words", f);
    let block = |on: bool| { let _ = c.store.borrow().conn().execute("UPDATE customers SET no_messages = ?1 WHERE id = ?2", (on, asha)); };
    block(true);
    let quiet = ask(Question::Owes { key: key.clone() });
    check(matches!(quiet, Some(Found::Owes(o)) if !o.can_message && o.why_not == "Call only") && ask(Question::Reminder { key: key.clone() }) == Some(Found::Nothing),
        "no reminder and no number for a customer who asked for no messages", f);
    block(false);
    check(ask(Question::Owes { key: "0".into() }) == Some(Found::Nothing) && ask(Question::Reminder { key: "x".into() }) == Some(Found::Nothing), "nobody there, nothing owed", f);

    // Sent, said twice, on the phone: one reminder, by the owner. Taken back for what follows.
    let owner = c.actor();
    let paired = { let made = c.store.borrow_mut().pair_phone(&owner, "Demo phone", 3219, &[9; 64], false); made.is_ok() };
    let phone = c.store.borrow().paired_phones().unwrap_or_default().into_iter().next();
    let count = || c.store.borrow().conn().query_row("SELECT COUNT(*) FROM reminders WHERE customer_id = ?1", [asha], |r| r.get::<_, i64>(0)).unwrap_or(-1);
    let before = count();
    // The first time with nobody signed in on the PC: the owner may be at home.
    let ui = c.ui();
    let app = ui.global::<App>();
    let (who, page) = (c.user.borrow_mut().take(), app.get_page());
    app.set_page("signin".into());
    let alone = phone.as_ref().is_some_and(|p| crate::counter::reminded(c, p, &key));
    *c.user.borrow_mut() = who;
    app.set_page(page);
    check(alone, "the owner's phone needs nobody signed in on the PC", f);
    let both = phone.is_some_and(|p| crate::counter::reminded(c, &p, &key) && !crate::counter::reminded(c, &p, "x"));
    check(both && count() == before + 1, "a reminder sent from the phone is recorded once", f);
    let _ = c.store.borrow().conn().execute("DELETE FROM reminders WHERE customer_id = ?1", [asha]);
    if paired {
        let _ = c.store.borrow_mut().remove_phone(&owner, owner.id);
    }
}

/// Tailoring on the owner's phone (UI/UX foundation §18.24): its orders, measuring a customer
/// while their order is typed here, correcting an order, and his own measurements.
fn phone_tailoring(c: &Shared, f: &mut Vec<String>) {
    use retail_link::books::{Found, OrderList, Question};
    use retail_link::stitching::{Change, Saved};
    eprintln!("selftest: tailoring on the phone");
    let ui = c.ui();
    let (t, app) = (ui.global::<Tailor>(), ui.global::<App>());
    let ask = |q| crate::counter::books::answer(&c.store.borrow(), q).ok();
    let owner = c.actor();
    let paired = c.store.borrow_mut().pair_phone(&owner, "Demo phone", 3219, &[9; 64], false).is_ok();
    let Some(phone) = c.store.borrow().paired_phones().unwrap_or_default().into_iter().next().filter(|_| paired) else { return check(false, "a phone is paired", f) };
    let say = |change| crate::counter::stitching::save(c, &phone, change);
    let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    let boxes = || t.get_jobs().row_data(0).map(|j| j.measures.iter().map(|m| (m.name.to_string(), m.value.to_string())).collect::<Vec<_>>()).unwrap_or_default();

    // His own garment, made on the phone, is on the computer's list.
    let made = say(Change::Garment { garment: String::new(), was: String::new(), points_were: vec![], name: "sherwani".into(), points: pairs(&[("", "length"), ("", "seam length"), ("", "chest")]) });
    go(c, "tailoring");
    t.set_view(2);
    t.invoke_view_changed();
    let listed = t.get_kinds().iter().any(|k| k.name == "Sherwani" && k.fields == "Length, Seam Length, Chest");
    check(made.ok && listed, &format!("a garment made on the phone is on the computer ({})", made.why), f);

    // The order is being typed here when the phone measures its customer, a new one.
    go(c, "tailoring-new");
    let at = t.get_job_types().iter().position(|n| n == "Sherwani").unwrap_or(0) as i32;
    t.invoke_job_type_changed(0, at);
    t.set_phone("9845000077".into());
    t.invoke_phone_changed("9845000077".into());
    t.invoke_edit_measure(0, 2, "41".into());
    t.invoke_edit_job(0, "charge".into(), "900".into());
    let measured = say(Change::Measure { customer: String::new(), name: "Phone Meena".into(), phone: "9845000077".into(), garment: made.key.clone(), shown: vec![], taken: pairs(&[("Length", "42½"), ("Chest", "40")]) });
    check(measured.ok && boxes() == pairs(&[("Length", "42½"), ("Seam Length", ""), ("Chest", "41")]) && t.get_name() == "Phone Meena",
        &format!("numbers from the phone fill in, and what was typed here stays ({}, {:?})", measured.why, boxes()), f);

    // He takes one measurement off and renames another while it is still being typed.
    let points = pairs(&[("Length", "full length"), ("Chest", "Chest")]);
    let changed = say(Change::Garment { garment: made.key.clone(), was: "Sherwani".into(), points_were: vec!["Length".into(), "Seam Length".into(), "Chest".into()], name: "Sherwani".into(), points });
    let job = t.get_jobs().row_data(0);
    check(changed.ok && boxes() == pairs(&[("Full Length", "42½"), ("Chest", "41")]) && job.is_some_and(|j| j.charge == "900"),
        &format!("the order follows his new measurements and keeps its numbers ({}, {:?})", changed.why, boxes()), f);
    t.invoke_save(false);
    let order = t.get_d_id() as i64;
    check(app.get_page() == "tailoring-detail", &format!("the order is saved ({})", t.get_error()), f);

    let Some(Found::Stitching(all)) = ask(Question::Stitching { list: OrderList::ToStitch, search: String::new(), down_to: 0 }) else { return check(false, "the phone lists orders", f) };
    let n = c.store.borrow().tailoring_counts().unwrap_or_default();
    let row = all.rows.iter().find(|r| r.key == order.to_string());
    check((all.to_stitch, all.ready, all.money_left) == (n.to_stitch, n.ready, n.owed) && row.is_some_and(|r| r.customer == "Phone Meena" && r.garments == "Sherwani" && r.left == "₹900"),
        &format!("the phone's orders are the computer's ({row:?})"), f);
    let sheet = |key: i64| match ask(Question::Order { key: key.to_string() }) { Some(Found::Order(o)) => Some(o), _ => None };
    let Some(open) = sheet(order) else { return check(false, "the phone opens an order", f) };
    let who = ask(Question::People { search: "meena".into() });
    check(open.bill.is_empty() && !format!("{all:?}{open:?}{who:?}").contains("9845000077") && matches!(&who, Some(Found::People(p)) if p.people.iter().any(|p| p.ending == "0077")),
        "no mobile number is in tailoring's lists, only how it ends", f);
    let found = ask(Question::Garments { customer: measured.key.clone() });
    check(matches!(&found, Some(Found::Garments(g)) if g.garments.iter().any(|g| g.name == "Sherwani" && g.last == pairs(&[("Full Length", "42½"), ("Chest", "41")]) && g.last_day == "Today")),
        "the phone has the numbers the order was saved with", f);

    // Corrected on the phone while Edit order is open here: that form may not put the old ones back.
    let fix = |taken: &[(&str, &str)], shown: &retail_link::books::OrderSheet| Change::MeasureJob { order: order.to_string(), job: shown.jobs[0].key.clone(), shown: shown.jobs[0].measured.clone(), taken: pairs(taken) };
    let fixed = say(fix(&[("Full Length", "43"), ("Chest", "41")], &open));
    check(fixed.ok && t.get_d_jobs().row_data(0).is_some_and(|j| j.measures.iter().any(|m| m.name == "Full Length" && m.value == "43")), "a correction on the phone shows on the open order", f);
    t.invoke_edit_order();
    let now = sheet(order).unwrap_or_default();
    // With nobody signed in, as when the owner is at home.
    let (user, page) = (c.user.borrow_mut().take(), app.get_page());
    app.set_page("signin".into());
    let alone = say(fix(&[("Full Length", "44"), ("Chest", "41")], &now));
    *c.user.borrow_mut() = user;
    app.set_page(page);
    let stale = say(fix(&[("Full Length", "45")], &open));
    check(alone.ok && !stale.ok && stale.why == retail_store::tailoring_phone::CHANGED_ON_PC, "it needs nobody signed in, and an old page on the phone changes nothing", f);
    t.invoke_edit_measure(0, 1, "39".into());
    t.invoke_save(false);
    let kept = sheet(order).map(|o| o.jobs[0].measured.clone()).unwrap_or_default();
    check(t.get_error().contains("changed on the phone") && kept == pairs(&[("Full Length", "44"), ("Chest", "41")]), &format!("Edit order does not undo the phone's correction ({}, {kept:?})", t.get_error()), f);

    // Handed over, its bill can go on WhatsApp from the phone.
    let (user, id) = (c.actor(), order);
    let handed = c.store.borrow_mut().set_tailoring_status(&user, id, "ready", "").is_ok() && {
        t.invoke_open(order as i32);
        t.invoke_pay(crate::tailoring::HAND_OVER);
        t.invoke_save_pay();
        t.get_dialog_error().is_empty()
    };
    let done = sheet(order).unwrap_or_default();
    let shared = ask(Question::Share { key: done.bill.clone() });
    check(handed && done.row.left == "Paid" && matches!(&shared, Some(Found::Share(b)) if b.phone == "919845000077" && b.pdf.starts_with(b"%PDF")), &format!("a stitching bill goes out from the phone ({handed}, {}, {})", done.bill, done.row.left), f);

    // The window for a job is open here when the phone changes the same job, then removes it.
    go(c, "tailoring");
    t.set_view(2);
    t.invoke_view_changed();
    t.invoke_kind_open(made.key.parse().unwrap_or(0));
    let again = say(Change::Garment { garment: made.key.clone(), was: "Sherwani".into(), points_were: vec!["Full Length".into(), "Chest".into()], name: "Sherwani".into(), points: pairs(&[("Chest", "Chest"), ("Full Length", "Full Length")]) });
    t.invoke_kw_save();
    check(again.ok && t.get_kw_error().contains("on the phone"), &format!("a job changed on the phone is not saved over ({})", t.get_kw_error()), f);
    t.set_kw_open(false);
    let gone = say(Change::RemoveGarment { garment: made.key.clone(), name: "Sherwani".into() });
    check(gone.ok && !t.get_kinds().iter().any(|k| k.name == "Sherwani"), "a garment removed on the phone leaves the computer's list", f);
    let _ = c.store.borrow_mut().remove_phone(&owner, owner.id);
    check(!say(Change::RemoveGarment { garment: "1".into(), name: "Blouse".into() }).ok && Saved::default() != gone, "a removed phone changes nothing", f);
}

/// Dues on the computer (UI/UX foundation §5.4), for a customer who has owed for three weeks:
/// the list and its total, her bills, the message with WhatsApp, Sent and Called, Collect, and
/// what is being typed while the phone sends a reminder.
fn dues_page(c: &Shared, asha: i64, number: &str, f: &mut Vec<String>) {
    use crate::{App, Crm, Dues, Home};
    eprintln!("selftest: dues");
    let ui = c.ui();
    let (d, p, app, home) = (ui.global::<Dues>(), ui.global::<People>(), ui.global::<App>(), ui.global::<Home>());
    let owed = || c.store.borrow().customer(asha).map(|x| x.dues).unwrap_or_default();
    let to_come = || c.store.borrow().account_balance(acct::RECEIVABLES).unwrap_or_default().format_inr_short();
    let row = || d.get_rows().iter().find(|r| r.id == asha as i32);
    let remind = || c.store.borrow().customers_owing().unwrap_or_default().iter().filter(|o| o.remind).count() as i32;

    // Home says how many to ask, never how much, and leads here; Reminders is for the rest.
    go(c, "home");
    let work = home.get_work().iter().find(|w| w.target == "dues");
    check(remind() > 0 && work.is_some_and(|w| w.title == format!("Dues to remind today: {}", remind()).as_str() && !w.detail.contains('₹')), "Home says how many dues to remind today", f);
    home.invoke_open("dues".into());
    check(app.get_page() == "dues" && app.get_dues_attention() == remind(), "it opens Dues, whose menu item has the same number", f);
    let count = d.get_rows().row_count();
    check(d.get_total() == format!("{} to come · {}", to_come(), fmt::plural(count as i64, "customer", "customers")).as_str(), &format!("Dues says what is to come, from how many ({})", d.get_total()), f);
    check(row().is_some_and(|r| r.title == "Selftest Asha" && r.a == "21 days" && r.kind == "late" && r.c == owed().format_inr_short().as_str() && r.sub.is_empty()), "a customer owing for three weeks is late on the list", f);
    check(d.get_chosen() == d.get_rows().row_data(0).map_or(-1, |r| r.id) && d.get_at() == 0, "the one who has waited longest is chosen first", f);

    // The arrows go along the list, and stop at its ends.
    d.invoke_step(-1);
    check(d.get_at() == 0, "up from the first stays there", f);
    d.invoke_step(1);
    check(count < 2 || d.get_at() == 1, "down goes to the next", f);

    // Found by mobile: the one on the right is always one of those found, so a reminder never
    // goes to a customer who is no longer on the list.
    d.invoke_choose(d.get_rows().iter().find(|r| r.id != asha as i32).map_or(0, |r| r.id));
    d.set_search("98111222".into());
    d.invoke_searched();
    check(count < 2 || (d.get_chosen() == asha as i32 && d.get_at() == 0), "searching shows the customer found, not the one open before", f);
    d.invoke_enter();
    let bill = d.get_bills().row_data(0);
    check(d.get_rows().row_count() == 1 && d.get_chosen() == asha as i32 && d.get_name() == "Selftest Asha" && d.get_phone() == "9811122233", "she is found by her mobile, and Enter opens her", f);
    check(d.get_bills().row_count() == 1 && bill.as_ref().is_some_and(|b| b.title == number && b.c == owed().format_inr_short().as_str() && b.a.starts_with("of ₹")), "her unpaid bill says what is left of its total", f);
    let msg = d.get_message().to_string();
    check(
        d.get_can_message() && msg.contains(&owed().format_inr()) && msg.contains(number) && msg.contains("pay by UPI to selftest@sbi") && !msg.contains("upi://"),
        "the dues message has the amount, the bill, and the shop's UPI ID as plain text",
        f,
    );
    d.set_search("nobody like that".into());
    d.invoke_searched();
    d.invoke_enter();
    check(d.get_rows().row_count() == 0 && d.get_chosen() == 0 && d.get_name().is_empty(), "a search that finds nobody shows nobody", f);
    d.set_search("".into());
    d.invoke_searched();
    check(d.get_at() == 0, "the search cleared, the first is chosen again", f);
    d.invoke_choose(asha as i32);
    // Unless something is being typed for her.
    d.set_note("Will pay".into());
    d.set_search("nobody like that".into());
    d.invoke_searched();
    check(d.get_chosen() == asha as i32 && d.get_note() == "Will pay", "a note being typed is not lost to a search", f);
    d.set_note("".into());
    d.set_search("".into());
    d.invoke_searched();

    // A reminder sent from the phone meanwhile shows here, and keeps what is being typed.
    d.set_message("Namaste Asha, a reminder".into());
    d.set_note("Will pay Sat".into());
    phone_dues(c, asha, &msg, f);
    check(d.get_today() && row().is_some_and(|r| r.sub == "Reminded today") && app.get_dues_attention() == remind() - 1, "a reminder from the phone shows on Dues", f);
    check(d.get_message() == "Namaste Asha, a reminder" && d.get_note() == "Will pay Sat", "and keeps the message and the note being typed", f);
    crate::dues::refresh_if_open(c);
    check(!d.get_today() && app.get_dues_attention() == remind(), "taken back, she is due one again", f);

    // No messages, or no mobile: call only.
    let set = |sql: &str| { let _ = c.store.borrow().conn().execute(sql, [asha]); };
    set("UPDATE customers SET no_messages = 1 WHERE id = ?1");
    crate::dues::refresh_if_open(c);
    check(!d.get_can_message() && d.get_why_not().contains("no messages"), "a customer who asked for no messages is called", f);
    set("UPDATE customers SET no_messages = 0, phone = NULL WHERE id = ?1");
    crate::dues::refresh_if_open(c);
    check(!d.get_can_message() && d.get_phone().is_empty() && d.get_why_not().contains("No mobile"), "without a mobile Dues says so", f);
    set("UPDATE customers SET phone = '9811122233' WHERE id = ?1");
    crate::dues::refresh_if_open(c);

    // Her bill opens here, also when Bills was left on the old program, and Collect on it
    // changes the list. What she owes is different now, so the message is written again.
    p.set_bill_range(4);
    p.invoke_open_bill(bill.map_or(0, |b| b.id));
    check(p.get_bd_open() && p.get_bd_number() == number && !ui.global::<crate::OldRecordsUi>().get_ob_open(), "a bill on Dues opens its window", f);
    p.set_bill_range(0);
    let before = owed();
    p.invoke_bd_collect();
    p.set_collect_amount("10".into());
    p.set_collect_mode(0);
    p.invoke_save_collect();
    check(before - owed() == Paise::from_rupees(10) && d.get_amount() == owed().format_inr_short().as_str() && p.get_bd_open(), "₹10 collected on the bill comes off Dues", f);
    check(d.get_message().contains(&owed().format_inr()) && d.get_note() == "Will pay Sat", "the message has what is left now", f);
    go(c, "bills");
    check(!p.get_bd_open(), "the bill does not follow to another page", f);
    app.invoke_navigate("dues".into());
    p.invoke_collect(asha as i32);
    p.set_collect_amount("10".into());
    p.invoke_save_collect();
    check(!p.get_collect_open() && before - owed() == Paise::from_rupees(20) && row().is_some_and(|r| r.c == owed().format_inr_short().as_str()) && d.get_total().starts_with(&to_come()), "Collect money takes it off the whole account", f);

    // WhatsApp, then Sent: on her history, with the note, and not asked again today.
    let asked = remind();
    d.invoke_whatsapp();
    check(d.get_opened(), "Send on WhatsApp opens WhatsApp with the message", f);
    d.invoke_sent();
    check(!d.get_opened() && d.get_note().is_empty() && d.get_today() && d.get_chosen() == asha as i32, "Sent is recorded, and she stays open", f);
    check(app.get_dues_attention() == asked - 1 && remind() == asked - 1, "she is not due another today", f);
    check(
        c.store.borrow().customer_history(asha).is_ok_and(|h| h.iter().any(|e| e.what == "WhatsApp sent: dues reminder" && e.detail.contains("Will pay Sat"))),
        "the customer's history records the reminder, its note, and who sent it",
        f,
    );
    d.set_note("Not at home".into());
    d.invoke_called();
    check(c.store.borrow().customer_history(asha).is_ok_and(|h| h.iter().any(|e| e.what == "Called: dues reminder" && e.detail.contains("Not at home"))), "a call is recorded with its note", f);
    let crm = ui.global::<Crm>();
    go(c, "customers");
    crm.set_tab(1);
    crm.invoke_refresh();
    check(crm.get_reminders().iter().all(|r| r.title != "Selftest Asha"), "dues are not on Reminders", f);
    crm.set_tab(0);

    // The list on paper or in a spreadsheet is noted, and the days open on the dues message.
    go(c, "dues");
    d.invoke_csv();
    let noted: bool = c.store.borrow().conn().query_row("SELECT EXISTS(SELECT 1 FROM audit_events WHERE action = 'customers.export' AND detail LIKE 'Dues: %')", [], |r| r.get(0)).unwrap_or(false);
    check(noted, "saving the list of who owes is recorded in the activity log", f);
    crm.set_msg_kind(0);
    crm.invoke_open_messages();
    check(crm.get_msg_open() && crm.get_msg_note().contains("{bill}"), "Messages and days opens from Dues on the dues message", f);
    // Reminded today, she is not due one whatever the days.
    crm.set_d_after("30".into());
    crm.invoke_save_messages();
    check(row().is_some_and(|r| r.kind.is_empty()), "the days the owner allows decide who is late", f);
    crm.set_d_after("15".into());
    crm.invoke_save_messages();
    crm.set_msg_open(false);
}

/// Customers and reminders (Customers PRD §11): a customer who owes on Dues; details, offers, the counter card, merging, removing, and the messages.
fn customers_and_reminders(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use crate::Crm;
    let ui = c.ui();
    let crm = ui.global::<Crm>();
    let p = ui.global::<People>();
    let b = ui.global::<Bill>();
    // A bill for a new customer, ₹500 paid and the rest due, three weeks ago.
    go(c, "bill");
    b.invoke_new_bill();
    b.invoke_scan(m.barcode.clone().into());
    b.set_cust_phone("9811122233".into());
    b.set_cust_name("Selftest Asha".into());
    b.invoke_customer_save();
    b.set_part_paid(true);
    b.set_paid_now("500".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    // The owner takes ₹30 off it: what is left to pay stays left to pay, and no cash is
    // taken as received (dad's report, 2026-12-25).
    let owed = || c.store.borrow().customer_by_phone("9811122233").ok().flatten().map(|x| x.dues).unwrap_or_default();
    let cash = || c.store.borrow().account_balance(retail_domain::accounting::acct::CASH).unwrap_or_default();
    let latest = || c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next().map_or(0, |x| x.id as i32);
    let (owed_before, cash_before) = (owed(), cash());
    p.invoke_open_bill(latest());
    p.invoke_edit_bill();
    check(b.get_part_paid() && b.get_paid_now().is_empty() && b.get_left_to_pay() == fmt::money_short(owed_before), "a part-paid bill opens for editing with the rest still to pay", f);
    b.set_discount_open(true);
    b.set_bill_discount("30".into());
    b.invoke_apply_discount();
    b.invoke_finish();
    check(owed_before - owed() == Paise::from_rupees(30) && cash() == cash_before, "₹30 off a part-paid bill comes off what is left, not into the cash drawer", f);
    b.invoke_new_bill();
    // Opened again, it shows the discount it has, so another is added knowingly.
    p.invoke_open_bill(latest());
    p.invoke_edit_bill();
    check(b.get_discount_open() && b.get_bill_discount() == "₹30", "editing a bill shows the discount it already has", f);
    b.invoke_stop_editing();
    check(b.get_pay_mode() == 0 && !b.get_part_paid() && !b.get_discount_open(), "leaving the edit leaves nothing of it on the next bill", f);
    let asha = c.store.borrow().customer_by_phone("9811122233").ok().flatten();
    let Some(asha) = asha else { return check(false, "a customer is saved from the bill", f) };
    let number = c.store.borrow().customer_bills(asha.id).ok().and_then(|v| v.first().map(|x| x.1.clone())).unwrap_or_default();
    let _ = c.store.borrow().conn().execute("UPDATE sales_invoices SET date = date(date, '-21 day') WHERE customer_id = ?1", [asha.id]);
    b.invoke_new_bill();

    dues_page(c, asha.id, &number, f);
    let Ok(asha) = c.store.borrow().customer(asha.id) else { return check(false, "the customer is still there", f) };

    let owed = crate::counter::books::answer(&c.store.borrow(), retail_link::books::Question::Owes { key: asha.id.to_string() });
    check(matches!(owed, Ok(retail_link::books::Found::Owes(o)) if o.reminded_today && o.row.reminded == "Today" && o.can_message), "the phone says she was reminded today", f);

    // The customer page: details, offers, and history.
    p.invoke_open_customer(asha.id as i32);
    let facts = crm.get_cd_facts();
    check(facts.row_data(0).is_some_and(|x| x.title == "Owes" && x.a == asha.dues.format_inr().as_str()), "the customer page shows what they owe", f);
    // New bill from the customer's page starts a bill with them on it.
    p.invoke_cd_new_bill();
    let on_bill = c.bill_state.borrow().as_ref().and_then(|st| st.borrow().cart.customer.as_ref().and_then(|x| x.id));
    check(c.ui().global::<crate::App>().get_page() == "bill" && on_bill == Some(asha.id), "New bill on a customer's page puts them on the bill", f);
    c.ui().global::<crate::Bill>().invoke_customer_walkin();
    p.invoke_open_customer(asha.id as i32);
    crm.invoke_edit_details();
    crm.set_ed_birthday("31 Feb".into());
    crm.invoke_save_details();
    check(crm.get_ed_open() && !crm.get_ed_error().is_empty(), "a wrong birthday is explained and nothing is saved", f);
    crm.set_ed_birthday("12 Mar".into());
    crm.set_ed_area("Gokulam".into());
    crm.set_ed_language(2);
    crm.invoke_save_details();
    let details = p.get_cd_details();
    let has = |label: &str, value: &str| (0..details.row_count()).filter_map(|i| details.row_data(i)).any(|d| d.title == label && d.a == value);
    check(!crm.get_ed_open() && has("Area", "Gokulam") && has("Birthday", "12 Mar") && has("Messages in", "Hindi"), "details are saved and shown", f);
    crm.invoke_set_offers(true);
    check(crm.get_cd_offers_state() == "yes" && crm.get_cd_offers().starts_with("Agreed on"), "offers consent is recorded with the day and who asked", f);
    crm.set_cd_tab(1);
    check(crm.get_cd_history().row_count() >= 2, "History lists the bill and the reminder", f);
    crm.set_cd_tab(0);

    // The counter card.
    go(c, "bill");
    b.set_cust_phone("9811122233".into());
    b.invoke_customer_phone_changed("9811122233".into());
    b.invoke_customer_save();
    let card = b.get_card_lines();
    check((0..card.row_count()).filter_map(|i| card.row_data(i)).any(|l| l.title.starts_with("Owes ") && l.kind == "warning") && !b.get_card_ask(), "the counter card shows the dues, without asking again about offers", f);
    b.invoke_customer_walkin();

    // Merge a second record of the same person.
    {
        let owner = c.actor();
        let _ = c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Asha S".into(), phone: "9811122299".into(), ..Default::default() });
        let other = c.store.borrow().customer_by_phone("9811122299").ok().flatten().map(|x| x.id).unwrap_or(0);
        let _ = c.store.borrow_mut().add_opening_balance(&owner, "customer", other, Paise::from_rupees(200), "khata");
    }
    let dues_before = c.store.borrow().account_balance(acct::RECEIVABLES).unwrap_or_default();
    let both = c.store.borrow().customer(asha.id).map(|x| x.dues).unwrap_or_default() + Paise::from_rupees(200);
    p.invoke_open_customer(asha.id as i32);
    crm.invoke_open_more();
    crm.set_merge_search("Asha S".into());
    crm.invoke_merge_search_changed("Asha S".into());
    let pick = crm.get_merge_results().row_data(0);
    check(pick.as_ref().is_some_and(|r| r.title == "Asha S"), "merge finds the other record", f);
    if let Some(r) = pick {
        crm.invoke_pick_merge(r.id);
        crm.invoke_confirm_merge();
    }
    let merged = c.store.borrow().customer(asha.id).map(|x| x.dues).unwrap_or_default();
    check(
        !crm.get_merge_confirm() && merged == both && c.store.borrow().account_balance(acct::RECEIVABLES).unwrap_or_default() == dues_before && c.store.borrow().customer_by_phone("9811122299").ok().flatten().is_none(),
        "merging moves the other record's dues to this customer; the dues account is unchanged",
        f,
    );

    // Remove a customer who never bought anything.
    {
        let owner = c.actor();
        let _ = c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Selftest Gone".into(), phone: "9811122277".into(), ..Default::default() });
    }
    let gone = c.store.borrow().customer_by_phone("9811122277").ok().flatten().map(|x| x.id).unwrap_or(0);
    p.invoke_open_customer(gone as i32);
    crm.invoke_ask_remove();
    check(crm.get_remove_text().contains("deleted"), "removing a customer with no bills says the record is deleted", f);
    crm.invoke_confirm_remove();
    check(c.store.borrow().customer(gone).is_err(), "the customer is removed", f);

    // Lists: who bought from a section, and an offer for those who agreed.
    go(c, "customers");
    crm.set_tab(2);
    crm.invoke_refresh();
    let names = |crm: &Crm| -> Vec<String> {
        let r = crm.get_ls_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).map(|x| x.title.to_string()).collect()
    };
    crm.set_ls_kind(5);
    crm.set_ls_detail(1);
    crm.invoke_ls_detail_changed();
    let values = crm.get_ls_values();
    let womens = (0..values.row_count()).find(|i| values.row_data(*i).is_some_and(|v| v == "Biba"));
    if let Some(i) = womens {
        crm.set_ls_value(i as i32);
        crm.invoke_ls_changed();
    }
    if womens.is_none() || !names(&crm).contains(&"Selftest Asha".to_string()) {
        let v: Vec<String> = (0..values.row_count()).filter_map(|i| values.row_data(i)).map(|x| x.to_string()).collect();
        eprintln!("       sections: {v:?}; list: {:?}; {}", names(&crm), crm.get_ls_summary());
    }
    check(womens.is_some() && names(&crm).contains(&"Selftest Asha".to_string()), "Bought from the brand Biba lists who bought its kurtis", f);
    crm.invoke_ls_offer();
    check(crm.get_offer_open() && crm.get_offer_note().starts_with("1 of the"), "an offer goes only to those who agreed", f);
    crm.invoke_confirm_offer();
    // She already had a reminder today, so the offer waits for tomorrow's list.
    let queued: i64 = c.store.borrow().conn().query_row("SELECT COUNT(*) FROM offer_list_customers", [], |r| r.get(0)).unwrap_or(0);
    check(!crm.get_offer_open() && queued == 1, "the offer is queued for Reminders", f);
    crm.invoke_ls_csv();
    let exported: bool = c.store.borrow().conn().query_row("SELECT EXISTS(SELECT 1 FROM audit_events WHERE action = 'customers.export')", [], |r| r.get(0)).unwrap_or(false);
    check(exported, "saving a customer list is recorded in the activity log", f);

    // Reports → Sales → Customers.
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(0);
    a.set_r_span(crate::admin::SPAN_DAY);
    a.set_r_sales(crate::admin::S_CUSTOMERS);
    a.set_period(4);
    for (i, title) in [(0, "Customers financial year"), (1, "Top customers financial year"), (2, "Reminders financial year")] {
        a.set_r_cust(i);
        a.invoke_report_changed();
        if !a.get_r_summary().starts_with(title) {
            eprintln!("       summary: {}", a.get_r_summary());
        }
        check(a.get_r_summary().starts_with(title), &format!("Sales → Customers: {title}"), f);
    }
    a.set_r_cust(1);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    check((0..rows.row_count()).filter_map(|i| rows.row_data(i)).any(|r| r.title == "Selftest Asha"), "Top customers lists the customer", f);
    check(crate::admin::report_file_name(c).starts_with("top-customers-"), "the top customers spreadsheet has its own name", f);
    a.set_r_cust(0);
    a.set_r_sales(0);

    // The owner's messages.
    go(c, "customers");
    crm.set_tab(1);
    crm.invoke_open_messages();
    crm.set_msg_kind(1);
    crm.set_msg_lang(1);
    crm.invoke_msg_pick();
    check(crm.get_msg_note().contains("Kannada starts from the English message"), "Kannada starts from English until the owner writes it", f);
    crm.set_msg_text("Namaskara {name}, {order} ready at {shop}.".into());
    crm.invoke_save_messages();
    check(c.store.borrow().reminder_message("ready", "kn") == "Namaskara {name}, {order} ready at {shop}.", "the owner's Kannada message is saved", f);
    crm.set_msg_open(false);
    crm.set_tab(0);
}

pub fn schedule(ctx: &Shared) {
    let c = ctx.clone();
    slint::Timer::single_shot(Duration::from_millis(300), move || {
        let failures = run(&c);
        if failures.is_empty() {
            eprintln!("selftest passed");
        } else {
            eprintln!("selftest FAILED: {}", failures.join("; "));
        }
        let _ = slint::quit_event_loop();
        if !failures.is_empty() {
            std::process::exit(1);
        }
    });
}

/// The yearly discount budget (PRD §12): Discount Watch says none is set, the owner sets
/// one in Settings, Discount Watch shows how much is used, Home warns once at 90%, the
/// warning opens Discount Watch for the year, and the printed report carries the line.
fn discount_budget(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: discount budget");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(1);
    a.set_r_group(0);
    a.invoke_report_changed();
    let budget = |a: &crate::Admin| a.get_r_kpis().iter().find(|k| k.label.starts_with("Discount budget "));
    check(budget(&a).is_some_and(|k| k.value == "Not set" && k.action == "Set a budget"), "Discount Watch tells the owner no budget is set", f);

    // A budget the discount so far fills to about 95%.
    let used = c.store.borrow().discount_budget_status(retail_store::clock::today()).map(|s| s.used()).unwrap_or_default();
    check(used > Paise::ZERO, "the bills so far gave a discount", f);
    let amount = (used.0 * 100 / 95 + 99) / 100;
    go(c, "settings");
    check(a.get_db_title().starts_with("Yearly discount budget, ") && a.get_db_amount().is_empty() && a.get_db_warn_75() && a.get_db_warn_90() && a.get_db_warn_100(), "Settings starts with no budget and every warning ticked", f);
    a.set_db_pct("60".into());
    a.invoke_save_budget();
    check(a.get_s_message_kind() == "danger" && a.get_s_message().contains("between 0 and 50%"), "a share over half of sales is refused", f);
    a.set_db_pct("".into());
    a.set_db_amount(amount.to_string().into());
    a.invoke_save_budget();
    check(a.get_s_message_kind() == "success" && a.get_s_message().contains("Home warns at 75%, 90%, and 100% of it"), "the owner saves a discount budget", f);

    go(c, "reports");
    a.set_report(1);
    a.invoke_report_changed();
    check(budget(&a).is_some_and(|k| k.value.ends_with(" left") && k.note.contains("% used of ") && k.kind == "warning"), "Discount Watch shows the budget nearly used, as a warning", f);
    match crate::admin::report_doc(c) {
        Ok(doc) => check(doc.note.starts_with("As of ") && doc.note.contains(", discount budget ") && doc.note.contains(" used of "), "the printed Discount Watch carries the budget line", f),
        Err(e) => check(false, &format!("Discount Watch prints: {e}"), f),
    }
    let kpis = a.get_r_kpis();
    let budget = (0..kpis.row_count()).filter_map(|i| kpis.row_data(i)).find(|k| k.label.starts_with("Discount budget "));
    check(budget.is_some_and(|k| k.kind == "warning" && k.value.ends_with(" left") && k.action == "Change budget"), "Discount Watch's budget figure warns, with what is left and Change budget", f);
    crate::admin::show_explain(c);
    let terms = a.get_ex_terms();
    check((0..terms.row_count()).any(|i| terms.row_data(i).is_some_and(|t| t.title.starts_with("Discount budget ") && t.sub.contains("Within pace"))), "What do these numbers mean? explains the budget figure", f);
    a.set_ex_open(false);

    let warning = |c: &Shared| {
        go(c, "home");
        let work = c.ui().global::<crate::Home>().get_work();
        (0..work.row_count()).filter_map(|i| work.row_data(i)).find(|w| w.target == "discount-budget")
    };
    let w = warning(c);
    check(w.as_ref().is_some_and(|w| w.title.starts_with("Discount budget 9") && w.kind == "warning"), "Home warns that the budget is 90% used", f);
    ui.global::<crate::Home>().invoke_open("discount-budget".into());
    check(ui.global::<crate::App>().get_page() == "reports" && a.get_report() == 1 && a.get_period() == crate::admin::P_YEAR, "the warning opens Discount Watch for the year", f);
    check(warning(c).is_none(), "Home shows the 90% warning once", f);

    // An item's own budget (PRD §12; per category until 2026-11-21): set in Settings for
    // Kurti, shown on Discount Watch by item name, warned about on Home, and removed.
    go(c, "settings");
    let cats = a.get_cb_categories();
    let kurti_at = (0..cats.row_count()).find(|i| cats.row_data(*i).is_some_and(|x| x == "Kurti"));
    a.set_cb_category(kurti_at.unwrap_or(0) as i32);
    a.set_cb_amount("".into());
    a.set_cb_pct("".into());
    a.invoke_save_cat_budget();
    check(kurti_at.is_some() && a.get_s_message_kind() == "danger" && a.get_s_message().starts_with("Type an amount"), "an item budget needs an amount or a share", f);
    let kurti_used = c.store.borrow().category_budgets(retail_store::clock::today()).ok().map(|_| ()).is_some();
    a.set_cb_amount(((used.0 * 100 / 95 + 99) / 100).to_string().into());
    a.invoke_save_cat_budget();
    check(kurti_used && a.get_s_message_kind() == "success" && a.get_cb_rows().row_count() == 1 && a.get_cb_rows().row_data(0).is_some_and(|r| r.title == "Kurti" && r.sub.contains("% used this year")), "the owner sets a budget for Kurti in Settings", f);
    go(c, "reports");
    a.set_report(1);
    a.set_r_tops(false);
    a.set_r_group(2 + retail_store::cuts::ItemCut::Name.index(&[]));
    a.set_period(crate::admin::P_YEAR);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    check((0..rows.row_count()).filter_map(|i| rows.row_data(i)).any(|r| r.title == "Kurti" && r.sub.contains("Budget ") && r.sub.contains("% used this year")), "Discount Watch by item name shows how much of the Kurti budget is used", f);
    go(c, "home");
    let work = ui.global::<crate::Home>().get_work();
    let item = (0..work.row_count()).filter_map(|i| work.row_data(i)).find(|w| w.target.starts_with("discount-category:"));
    check(item.as_ref().is_some_and(|w| w.title.starts_with("Kurti discount budget 9")), "Home warns that the Kurti budget is nearly used", f);
    if let Some(w) = item {
        ui.global::<crate::Home>().invoke_open(w.target.clone());
        go(c, "home");
        let work = ui.global::<crate::Home>().get_work();
        check(!(0..work.row_count()).filter_map(|i| work.row_data(i)).any(|w| w.target.starts_with("discount-category:")), "the item budget warning is shown once", f);
    }
    go(c, "settings");
    a.invoke_remove_cat_budget(0);
    check(a.get_cb_rows().row_count() == 0, "removing the item budget leaves none", f);
    a.set_r_group(0);

    // No budget again, so later steps' discounts do not warn.
    go(c, "settings");
    a.set_db_amount("".into());
    a.invoke_save_budget();
    check(a.get_s_message().starts_with("No discount budget for "), "clearing both fields leaves no budget", f);
}

fn run(c: &Shared) -> Vec<String> {
    let mut f = Vec::new();
    let ui = c.ui();
    eprintln!("selftest: onboarding");
    let ob = ui.global::<Onboard>();
    ob.set_shop_name("Selftest Silks".into());
    ob.invoke_next();
    ob.set_gst_registered(true);
    ob.set_gstin("29AAAAA0000A1ZY".into());
    // A new shop starts on Composition (the shop this was built for); the self-test's shop is
    // Regular, so its bills carry GST for the GST checks.
    check(ob.get_gst_scheme() == 0, "shop setup starts on the Composition Scheme", &mut f);
    ob.set_gst_scheme(1);
    ob.invoke_next();
    ob.set_owner_name("Owner".into());
    ob.set_pin("4826".into());
    ob.set_pin2("4826".into());
    ob.invoke_next();
    ob.set_backup_dir(std::env::temp_dir().join("lr-selftest-backups").display().to_string().into());
    ob.invoke_create();
    check(c.store.borrow().is_setup().unwrap_or(false), "company created from onboarding", &mut f);
    check(c.store.borrow().last_verified_backup().ok().flatten().is_some(), "first backup verified", &mut f);

    eprintln!("selftest: sign in");
    ui.global::<crate::App>().invoke_sign_out();
    sign_in_as(c, "Owner", "0000");
    check(c.user().is_none(), "wrong PIN refused", &mut f);
    sign_in_as(c, "Owner", "4826");
    check(c.is_owner(), "owner signed in", &mut f);
    // The app opens on New bill, never Home (the user, 2026-12-12).
    check(ui.global::<crate::App>().get_page() == "bill", "signing in opens New bill", &mut f);

    // A new shop takes no returns for a refund, only exchanges (Returns PRD §2). The rest of
    // the self-test sells with refunds within 7 days, chosen in Settings.
    go(c, "settings");
    let a = ui.global::<crate::Admin>();
    check(!c.store.borrow().refund_returns().unwrap_or(true) && a.get_refunds() == 0, "a new shop takes no returns, exchange only", &mut f);
    // The shop's own days (the user, 2026-11-26): a refund longer than the exchange is
    // explained and not saved; 2 and 7 days are saved; then back to 7 and 30 for the rest.
    a.set_refunds(1);
    a.set_refund_days("10".into());
    a.set_exchange_days("7".into());
    a.invoke_save_refunds();
    check(!c.store.borrow().refund_returns().unwrap_or(true) && a.get_s_message().contains("more than the exchange days"), &format!("a refund longer than the exchange is refused ({})", a.get_s_message()), &mut f);
    a.set_refund_days("2".into());
    a.invoke_save_refunds();
    check(c.store.borrow().return_policy().ok() == Some((2, 7)) && a.get_policy_note().contains("refund within 2 days, exchange within 7 days"), &format!("refund within 2 days and exchange within 7 are saved ({})", a.get_policy_note()), &mut f);
    a.set_refund_days("7".into());
    a.set_exchange_days("30".into());
    a.invoke_save_refunds();
    check(c.store.borrow().return_policy().ok() == Some((7, 30)), "the owner allows refunds within 7 days", &mut f);

    eprintln!("selftest: add product");
    go(c, "product-new");
    let p = ui.global::<Products>();
    check(p.get_carried().is_empty(), "the first product starts empty", &mut f);
    // A new shop's lists are empty (the user, 2026-11-21): the drop-down says so and the
    // owner adds the shop's own item, sizes, and colour from its Add row.
    p.invoke_detail_open(crate::lists::ITEM);
    check(p.get_sug().row_count() == 0 && p.get_sug_note().starts_with("No items on your list yet. Type a name to add one"), &format!("a new shop's item list is empty ({})", p.get_sug_note()), &mut f);
    p.set_item("Kurti".into());
    p.invoke_detail_typed(crate::lists::ITEM, "Kurti".into());
    check(p.get_sug_add() == "Add Kurti as a new item", "typing a new item offers the owner to add it", &mut f);
    p.invoke_detail_add(crate::lists::ITEM, "Kurti".into());
    for (slot, v) in [(crate::lists::SIZES, "M"), (crate::lists::SIZES, "L"), (crate::lists::COLOURS, "Teal")] {
        p.invoke_detail_add(slot, v.into());
    }
    let chosen = |m: slint::ModelRc<slint::SharedString>| (0..m.row_count()).filter_map(|i| m.row_data(i)).map(|s| s.to_string()).collect::<Vec<_>>();
    check(p.get_item() == "Kurti" && chosen(p.get_size_chips()) == ["M", "L"] && chosen(p.get_colour_chips()) == ["TEAL"], "the owner adds the item, sizes, and colour from the drop-downs", &mut f);
    // The rest of the self-test's items, sizes, and colours, as the owner would add them.
    {
        let owner = c.actor();
        let mut st = c.store.borrow_mut();
        for item in ["Jacket", "Shirt", "Vest", "Saree", "T-shirt", "Pant", "Full sleeve shirt", "Blouse", "Dupatta", "Kurta", "Shawl"] {
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Item, item);
        }
        for size in ["S", "XL", "XXL", "28", "30", "32", "34", "36", "38", "40", "42", "44", "85", "90", "95", "100", "Free size"] {
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Size, size);
        }
        for colour in ["White", "Black", "Blue", "Red", "Green", "Navy", "Grey", "Maroon", "Mustard", "Pink", "Yellow", "Ivory", "Rani pink"] {
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Colour, colour);
        }
        // A detail of the owner's own, with its values.
        let _ = st.add_detail_kind(&owner, "Fabric");
        for fabric in ["Cotton", "Silk", "Linen"] {
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Other("Fabric".into()), fabric);
        }
    }
    p.set_brand("Biba".into());
    p.invoke_detail_typed(crate::lists::BRAND, "Biba".into());
    check(p.get_sug_add() == "Add Biba as a new brand", "a brand not on the list offers the owner to add it", &mut f);
    p.invoke_detail_add(crate::lists::BRAND, "Biba".into());
    check(p.get_brand() == "Biba" && c.store.borrow().listed_value(retail_store::details::Detail::Brand, "biba").ok().flatten().is_some(), "the owner adds a brand while adding a product", &mut f);
    p.set_model("Cotton".into());
    p.invoke_detail_add(crate::lists::MODEL, "Cotton".into());
    p.set_price("949".into());
    p.set_mrp("1199".into());
    p.invoke_build_matrix();
    p.invoke_save();
    let variants = c.store.borrow().search_variants("kurti", 10).unwrap_or_default();
    check(variants.len() == 2, "matrix created 2 variants", &mut f);
    let Some(m) = variants.iter().find(|v| v.size == "M").cloned() else { return f };

    eprintln!("selftest: vendor bill");
    let user = c.actor();
    let _ = c.store.borrow_mut().save_vendor(&user, None, &retail_store::parties::VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() });
    let s = ui.global::<Stock>();
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan(m.barcode.clone().into());
    s.invoke_edit_line(0, "qty".into(), "5".into());
    s.invoke_edit_line(0, "rate".into(), "520".into());
    // No bill number: stopped at the field, before the review.
    s.invoke_review();
    check(!s.get_review_open() && s.get_supplier_no_missing() && s.get_error().contains("bill number"), "a vendor bill needs their bill number before adding to stock", &mut f);
    s.set_supplier_no("M-1".into());
    s.invoke_review();
    check(!s.get_review_open() && s.get_error().contains("choose how"), &format!("a line with no tag choice is not added to stock: nothing is chosen at first ({})", s.get_error()), &mut f);
    our_tags(&s);
    s.invoke_review();
    s.invoke_post();
    if !s.get_error().is_empty() {
        eprintln!("       stock screen says: {}", s.get_error());
    }
    eprintln!("       lines on bill: {}", s.get_lines().row_count());
    check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(Qty::units(5)), "vendor bill added 5 to stock", &mut f);

    eprintln!("selftest: bill by scanning");
    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_scan(m.barcode.clone().into());
    b.invoke_scan(m.barcode.clone().into());
    check(b.get_rows().row_count() == 1 && b.get_rows().row_data(0).map(|r| r.qty.to_string()) == Some("2".into()), "re-scan increments one line", &mut f);
    b.invoke_set_discount(0, "10%".into());
    b.set_pay_mode(0);
    b.set_cash_given("2000".into());
    b.invoke_payment_changed();
    {
        let cart = c.bill_state.borrow().as_ref().unwrap().borrow().cart.clone();
        let sale = c.store.borrow().preview_sale(&cart).unwrap();
        let policy = c.store.borrow().sale_pricing().unwrap();
        let cost = c.store.borrow().variant(m.variant_id).unwrap().unit_cost;
        let price = policy.line(&cart.lines[0], &sale.lines[0], cost).unwrap();
        let live = crate::counter::snapshot(c.actor().name, &b, Some(&sale), &[Some(price)]);
        check(live.lines[0].selling == "₹854.10" && live.lines[0].floor == price.floor.format_inr()
            && !live.margin.is_empty() && live.margin == live.lines[0].margin,
            "the owner sees the per-piece price and margin after discount", &mut f);
        check(live.state == "Live" && live.total == b.get_total().as_str()
            && live.lines.len() == 1 && live.lines[0].qty == "2"
            && live.lines[0].discount == sale.totals.discount.format_inr()
            && live.lines[0].amount == sale.lines[0].net.format_inr(),
            "the phone sees the same two pieces, discount and amount as the till", &mut f);
        let held_id = c.store.borrow_mut().hold_bill(&c.actor(), "", &cart).unwrap();
        let index = crate::counter::today::read(&c.store.borrow(), None).unwrap();
        let ticket = index.tickets.iter().find(|t| t.held).unwrap();
        let held = crate::counter::today::read(&c.store.borrow(), Some(&ticket.key)).unwrap().bill.unwrap();
        check(held.total == live.total && held.lines[0].amount == live.lines[0].amount && held.lines[0].qty == "2"
            && held.lines[0].discount == live.lines[0].discount && b.get_total().as_str() == live.total,
            "Today opens a held sale without touching the live bill", &mut f);
        let resumed = c.store.borrow_mut().resume_bill(held_id).unwrap();
        check(resumed == cart && crate::counter::today::read(&c.store.borrow(), Some(&ticket.key)).unwrap().bill.is_none(),
            "Today drops a resumed hold and refuses the stale selection", &mut f);
        let invalid = crate::counter::snapshot(c.actor().name, &b, None, &[]);
        check(invalid.total.is_empty() && invalid.lines.is_empty(), "an invalid preview never sends the previous total", &mut f);
    }
    {
        use crate::bill::review::{answer, pending_version};
        use retail_link::ReviewAction::{Approve, Discount, Reject};
        let state = c.bill_state.borrow().as_ref().unwrap().clone();
        let owner = c.actor();
        c.store.borrow_mut().pair_phone(&owner, "Demo phone", 4102, &[3; 64], false).unwrap();
        let phone = c.store.borrow().paired_phones().unwrap().remove(0);
        let phones = ui.global::<crate::Phones>();
        check(phones.get_remote(), "a phone links from anywhere until the owner turns it off", &mut f);
        let qr = phones.invoke_download_qr();
        phones.invoke_download_app();
        check(qr.size().width > 0 && qr.size().width == qr.size().height
            && phones.get_invite().is_empty() && phones.get_mode().is_empty(),
            "Android download works without starting pairing", &mut f);
        phones.invoke_set_remote_access(false);
        phones.invoke_set_remote_access(true);
        check(phones.get_remote() && c.store.borrow().remote_connection().unwrap(), "owner enables remote connections", &mut f);
        phones.set_editing_relay(true);
        phones.invoke_save_relay("http://relay.example.org".into());
        check(!phones.get_relay_error().is_empty() && phones.get_relay_check() == 0
            && c.store.borrow().phone_relay().unwrap().is_none(), "invalid relay leaves automatic routing in place", &mut f);
        phones.invoke_set_remote_access(false);
        check(!phones.get_editing_relay() && phones.get_relay_error().is_empty(), "local mode closes the relay editor", &mut f);
        check(!phones.get_remote() && !c.store.borrow().remote_connection().unwrap()
            && c.store.borrow().paired_phones().unwrap().len() == 1, "turning remote access off keeps the pairing", &mut f);
        phones.set_reviewers(1);
        b.invoke_set_discount(0, "".into());
        let original = b.get_total();
        let preview = || {
            b.invoke_review("ask".into());
            let initial = pending_version(&state).unwrap();
            let result = answer(c, &phone, initial.clone(), Discount { line: 0, value: "10%".into() });
            result.is_empty() && b.get_total() == original && pending_version(&state) != Some(initial)
        };
        let decide = |action| answer(c, &phone, pending_version(&state).unwrap(), action);
        check(preview() && decide(Reject { reason: "Reduce discount".into() }).is_empty()
            && b.get_total() == original && !b.get_approved(), "rejecting a phone preview keeps the original bill", &mut f);
        {
            let store = c.store.borrow();
            let page = crate::counter::today::read_phone(&store, &phone, Some("approvals")).unwrap();
            let row = &page.tickets[0];
            let detail = crate::counter::today::read_phone(&store, &phone, Some(&row.key)).unwrap();
            let receipt = detail.bill.unwrap();
            check(page.history && row.title == "Declined" && detail.reason == "Reduce discount"
                && receipt.total == row.total && !receipt.lines.is_empty() && !receipt.lines[0].discount.is_empty()
                && receipt.review.is_none() && receipt.lines.iter().all(|line| line.floor.is_empty()),
                "phone history opens the declined item prices without approval controls", &mut f);
        }
        b.set_walk_in(true);
        phones.set_reviewers(0);
        b.invoke_review("ask".into());
        check(pending_version(&state).is_none(), "no remote request without an available pairing", &mut f);
        phones.set_can_queue(true);
        b.invoke_review("ask".into());
        let first = pending_version(&state).unwrap();
        b.invoke_review("hold".into());
        let newest = || c.store.borrow().held_bills().unwrap()[0].id as i32;
        let a = newest();
        check(b.get_rows().row_count() == 0 && b.get_review_stage().is_empty() && b.get_cash_given().is_empty()
            && pending_version(&state).as_ref() == Some(&first), "holding a request frees the counter and keeps the phone review", &mut f);
        b.invoke_scan(m.barcode.clone().into());
        b.set_pay_mode(2);
        b.invoke_payment_changed();
        b.invoke_review("ask".into());
        b.invoke_review("hold".into());
        let second = newest();
        b.invoke_scan(m.barcode.clone().into());
        b.set_cash_given("1000".into());
        b.invoke_cash_changed();
        let current = state.borrow().cart.clone();
        b.invoke_open_held();
        let badge = |id| b.get_held().iter().find(|h| h.id == id).unwrap().tag;
        check(badge(a) == "Pending" && badge(second) == "Pending"
            && pending_version(&state).as_ref() == Some(&first), "multiple pending bills stay in request order", &mut f);
        phones.set_can_queue(false);
        phones.set_reviewers(1);
        let approve = || Approve { reason: "Price match".into() };
        check(decide(Discount { line: 0, value: "10%".into() }).is_empty()
            && !answer(c, &phone, first, approve()).is_empty()
            && decide(approve()).is_empty() && badge(a) == "Approved" && badge(second) == "Pending"
            && !b.get_approved() && state.borrow().cart == current && b.get_cash_given() == "1000",
            "a revised held bill needs its latest version and never changes the next customer's checkout", &mut f);
        check(decide(Reject { reason: "Check payment".into() }).is_empty() && badge(second) == "Declined"
            && pending_version(&state).is_none() && state.borrow().cart == current,
            "declining the next queued request leaves the counter alone", &mut f);
        b.invoke_resume(second);
        let third = newest();
        check(b.get_pay_mode() == 2 && !b.get_approved() && b.get_cash_given().is_empty(),
            "opening a declined bill restores its own payment and holds the other cart", &mut f);
        b.invoke_clear();
        b.invoke_open_held();
        b.invoke_resume(third);
        b.invoke_review("ask".into());
        b.invoke_review("hold".into());
        let cancelled = newest();
        b.invoke_open_held();
        b.invoke_cancel_request(cancelled);
        check(pending_version(&state).is_none() && badge(cancelled).is_empty(),
            "cancelling a held request keeps its draft", &mut f);
        b.invoke_resume(cancelled);
        b.invoke_clear();
        b.invoke_open_held();
        b.invoke_resume(a);
        check(b.get_approved() && !b.get_finished() && b.get_total() != original && b.get_cash_given() == "2000"
            && b.get_walk_in() && b.get_held_count() == 0,
            "the approved item discount and original cash return only when the bill is opened", &mut f);
        b.set_cash_given("20".into());
        b.invoke_cash_changed();
        check(!b.get_can_finish() && b.get_message().contains("is left to pay. Tick Part paid"), "short cash still blocks an approved bill", &mut f);
        b.set_cash_given("2000".into());
        b.invoke_cash_changed();
        check(b.get_can_finish() && b.get_approved(), "calculating change keeps approval for the same net cash", &mut f);
        phones.set_reviewers(0);
    }
    check(b.get_change_text().contains("₹292"), "change shown for cash given (₹2000 − ₹1,708)", &mut f);
    b.invoke_finish();
    check(b.get_finished(), "bill finished", &mut f);
    c.store.borrow_mut().remove_phone(&user, user.id).unwrap();
    let saved = crate::counter::snapshot(c.actor().name, &b, None, &[]);
    check(saved.state == "Saved" && saved.total == b.get_done_total().as_str() && saved.lines.is_empty(),
        "the saved bill replaces the live draft on the phone", &mut f);
    let index = crate::counter::today::read(&c.store.borrow(), None).unwrap();
    let ticket = index.tickets.iter().find(|t| format!("Bill number {}", t.title) == b.get_done_number().as_str()).unwrap();
    let receipt = crate::counter::today::read(&c.store.borrow(), Some(&ticket.key)).unwrap().bill.unwrap();
    check(!ticket.held && receipt.total == saved.total && receipt.lines.len() == 1 && receipt.lines[0].qty == "2"
        && receipt.lines[0].amount == "₹1,708.20" && receipt.summary.contains(&("Cash".into(), "₹1,708.00".into())),
        "Today opens the posted bill with its exact line and payment", &mut f);
    {
        use retail_link::books::{Days, Facet, Found, Pick, Question};
        let ask = |q| crate::counter::books::answer(&c.store.borrow(), q).ok();
        let today = Question::Bills { days: Days::Today, search: String::new(), older: None };
        let Some(Found::Bills(page)) = ask(today) else { panic!("the phone's bills") };
        let row = page.bills.iter().find(|r| r.number == ticket.title).unwrap();
        let opened = crate::counter::today::read(&c.store.borrow(), Some(&row.key)).unwrap();
        check(row.day == "Today" && row.total == saved.total && page.count >= 1 && opened.share
            && opened.bill.is_some_and(|b| b.total == saved.total), "the phone lists the bill and opens it by its number", &mut f);
        let Some(Found::Share(sent)) = ask(Question::Share { key: row.key.clone() }) else { panic!("the bill's PDF") };
        check(sent.pdf.starts_with(b"%PDF") && sent.file.ends_with(".pdf") && !sent.file.contains('/') && sent.words.contains(&row.number),
            "the phone gets the bill's PDF to send", &mut f);
        check(ask(Question::Share { key: "bill/none".into() }) == Some(Found::Nothing), "a bill that is not there has no PDF", &mut f);
        let info = c.store.borrow().product_summary(m.product_id).unwrap().unwrap();
        let Some(Found::Choices(items)) = ask(Question::Choices { by: Facet::Item, pick: Pick::default() }) else { panic!("the shop's items") };
        check(items.choices.iter().any(|(n, _)| *n == info.item) && items.names[1] == c.store.borrow().box_names().item, "the phone offers the shop's items", &mut f);
        let pick = Pick { item: info.item.clone(), ..Default::default() };
        let Some(Found::Products(list)) = ask(Question::Products { pick, skip: 0 }) else { panic!("the products") };
        let found = list.products.iter().find(|p| p.key == info.id.to_string()).unwrap();
        let Some(Found::Product(sheet)) = ask(Question::Product { key: found.key.clone() }) else { panic!("the product") };
        check(sheet.row == *found && sheet.sizes.iter().any(|z| z.size == m.size && z.stock == "3 pieces"),
            "a product on the phone shows its sizes and what is left now", &mut f);
    }
    check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(Qty::units(3)), "stock went down by 2", &mut f);
    b.invoke_new_bill();

    eprintln!("selftest: stitching order and hand-over");
    let drawer = c.store.borrow().account_balance(retail_domain::accounting::acct::CASH).unwrap_or_default();
    {
        // The tailoring business is named in Tailoring and prints on its own bills.
        go(c, "tailoring");
        let t = ui.global::<Tailor>();
        t.invoke_open_business();
        t.set_b_name("Demo Tailors".into());
        t.invoke_save_business();
        check(t.get_business() == "Demo Tailors" && !t.get_bz_open(), "the tailoring business is named in Tailoring", &mut f);
    }
    go(c, "tailoring-new");
    let t = ui.global::<Tailor>();
    t.set_phone("9845012345".into());
    t.invoke_phone_changed("9845012345".into());
    t.set_name("Lakshmi".into());
    t.invoke_edit_job(0, "charge".into(), "600".into());
    // Two of the same on one job: the charge is per piece.
    t.invoke_step_pieces(0, 1);
    check(t.get_total().contains("1,200") && t.get_jobs().row_data(0).is_some_and(|j| j.pieces == "2"), "one job of 2 pieces charges twice", &mut f);
    t.invoke_step_pieces(0, -1);
    t.invoke_step_pieces(0, -1);
    check(t.get_jobs().row_data(0).is_some_and(|j| j.pieces == "1"), "a job has at least 1 piece", &mut f);
    t.invoke_edit_measure(0, 0, "34".into());
    t.set_advance("200".into());
    t.invoke_save(false);
    if !t.get_error().is_empty() {
        eprintln!("       tailoring screen says: {}", t.get_error());
    }
    let orders = c.store.borrow().tailoring_orders(retail_store::tailoring::OrderList::ToStitch, None, "").unwrap_or_default();
    check(orders.len() == 1 && orders[0].advance == Paise::from_rupees(200) && orders[0].left == Paise::from_rupees(400), "order saved with advance", &mut f);
    if let Some(o) = orders.first() {
        // The order says what is left to collect, and when the advance was paid and how (the
        // user, 2026-12-20).
        let today = retail_store::clock::display_date(retail_store::clock::today());
        check(
            t.get_d_left_word() == "To collect" && t.get_d_left() == "₹400" && t.get_d_total() == "₹600"
                && t.get_d_paid().row_data(0).is_some_and(|p| p.what == "Advance paid" && p.amount == "₹200" && p.when == format!("{today} · Cash")),
            "the order shows what to collect, and the advance with its day and way",
            &mut f,
        );
        // Edit order: the customer and the advance stay; the slip and the order say what changed.
        let app = ui.global::<App>();
        t.invoke_edit_order();
        let at = |i: usize| t.get_jobs().row_data(0).and_then(|j| j.measures.row_data(i)).map(|m| m.value.to_string()).unwrap_or_default();
        t.invoke_edit_job(0, "charge".into(), "700".into());
        let shown = app.get_page() == "tailoring-new" && t.get_editing() == format!("Edit order {}", o.number) && !t.get_edit_done() && at(0) == "34" && t.get_advance_shown() == "₹200" && t.get_left() == "₹500";
        t.invoke_edit_job(0, "charge".into(), "100".into());
        t.invoke_save(false);
        let refused = t.get_error().contains("already paid") && app.get_page() == "tailoring-new";
        t.invoke_edit_job(0, "charge".into(), "600".into());
        t.invoke_edit_measure(0, 0, "35".into());
        t.invoke_edit_measure(0, 2, "15".into());
        t.invoke_edit_job(0, "instructions".into(), "Boat neck".into());
        let waiting = waiting_to_print();
        t.invoke_save(true);
        let now = c.store.borrow().tailoring_order(o.id).unwrap();
        let said = t.get_d_events().row_data(0).map(|e| e.what.to_string()).unwrap_or_default();
        check(shown && refused, &format!("Edit order opens what was booked, and will not go below the advance ({shown}, {refused})"), &mut f);
        check(
            app.get_page() == "tailoring-detail" && now.jobs[0].measurements[0].1 == "35" && now.jobs[0].instructions == "Boat neck" && now.summary.left == Paise::from_rupees(400) && said.starts_with("Changed – ") && waiting_to_print() != waiting,
            &format!("the edited order is saved and its slip printed ({said})"),
            &mut f,
        );
        // Leaving it changes nothing, and New stitching order after it starts empty.
        t.invoke_edit_order();
        let boxes: Vec<String> = t.get_jobs().row_data(0).map(|j| j.measures.iter().map(|m| m.name.to_string()).collect()).unwrap_or_default();
        let asked = c.store.borrow().job_types().unwrap().into_iter().find(|k| k.name == now.jobs[0].job_type).map(|k| k.fields).unwrap_or_default();
        check(boxes == asked && at(1).is_empty() && at(2) == "15", &format!("its measurements are in the order they are taken in, the empty ones too ({boxes:?})"), &mut f);
        t.invoke_edit_measure(0, 0, "99".into());
        t.invoke_cancel_edit();
        let left = app.get_page() == "tailoring-detail";
        t.invoke_edit_order();
        go(c, "tailoring-new");
        check(left && t.get_editing().is_empty() && t.get_phone().is_empty() && at(0).is_empty() && c.store.borrow().tailoring_order(o.id).unwrap().jobs[0].measurements[0].1 == "35", "an edit left alone changes nothing, and a new order starts empty", &mut f);
        t.invoke_open(o.id as i32);

        // The customer's name corrected from the order, then back.
        let w = ui.global::<crate::Whose>();
        let called = t.get_d_customer();
        t.invoke_change_customer();
        let filled = w.get_open() && !w.get_walk_in() && w.get_choices().row_count() == 2 && w.get_name() == called && w.get_phone() == "9845012345" && w.get_title().contains(o.number.as_str());
        w.set_choice(1);
        w.set_find("9845012345".into());
        w.invoke_find_edited("9845012345".into());
        w.invoke_find_enter("9845012345".into());
        w.invoke_save(false);
        let same = w.get_open() && w.get_error().contains("already") && w.get_goes() == "The advance of ₹200 goes with it";
        w.set_choice(0);
        w.set_name("Lakshmi Devi".into());
        w.invoke_save(false);
        check(filled && same && !w.get_open() && t.get_d_customer() == "Lakshmi Devi" && t.get_d_events().row_data(0).is_some_and(|e| e.what.contains("Lakshmi Devi")), &format!("the name on an order is corrected ({filled}, {same}, {})", w.get_error()), &mut f);
        t.invoke_change_customer();
        w.set_name(called.clone());
        w.invoke_save(false);
        check(t.get_d_customer() == called && c.store.borrow().customer_by_phone("9845012345").ok().flatten().is_some_and(|x| called == x.name), "and on their own page with it", &mut f);

        // One step only (the user, 2026-12-01): Mark ready, and Not ready yet undoes it.
        t.invoke_set_status("ready".into());
        let ready = t.get_d_status() == "Ready";
        t.invoke_set_status("booked".into());
        let undone = t.get_d_status() == "To stitch" && t.get_d_events().row_data(0).is_some_and(|e| e.what == "Not ready yet");
        t.invoke_pay(crate::tailoring::ADVANCE);
        check(ready && undone && t.get_pay_slip(), &format!("Mark ready can be undone with Not ready yet ({ready}, {undone}), and an advance offers a fresh slip"), &mut f);
        t.set_pay_open(false);
        t.invoke_set_status("ready".into());

        // Handing over says how much to collect and what stays owed, and prints nothing (the
        // user, 2026-12-20: "waste of paper").
        t.invoke_pay(crate::tailoring::HAND_OVER);
        let asked = t.get_pay_open() && t.get_pay_amount() == "400" && t.get_pay_title().contains("Lakshmi");
        t.set_pay_amount("300".into());
        t.invoke_pay_edited();
        let part = t.get_pay_note() == "₹100 will still be owed";
        t.set_pay_amount("500".into());
        t.invoke_pay_edited();
        let over = t.get_pay_note() == "Only ₹400 is left to pay";
        t.set_pay_amount("400".into());
        t.invoke_pay_edited();
        check(asked && part && over && t.get_pay_note() == "Paid in full", &format!("Hand over asks for what is left, and says what stays owed ({asked}, {part}, {over})"), &mut f);
        let waiting = waiting_to_print();
        t.invoke_save_pay();
        let done = c.store.borrow().tailoring_order(o.id).map(|d| d.summary.status).unwrap_or_default();
        check(done == "delivered" && !t.get_pay_open() && t.get_d_left() == "Paid in full" && t.get_d_paid().row_count() == 2, "order handed over, paid in full, with both payments shown", &mut f);

        // Handed over, only what was measured and the notes change.
        t.invoke_edit_order();
        let kept = t.get_edit_done() && app.get_page() == "tailoring-new";
        t.invoke_edit_measure(0, 0, "36".into());
        t.invoke_save(false);
        let now = c.store.borrow().tailoring_order(o.id).unwrap();
        check(kept && app.get_page() == "tailoring-detail" && now.summary.status == "delivered" && now.jobs[0].measurements[0].1 == "36", &format!("a measurement is corrected after hand over ({kept}, {})", t.get_error()), &mut f);

        // Tailoring kept apart from the shop (Tailoring module §9).
        let bill = c.store.borrow().tailoring_order(o.id).ok().and_then(|d| d.invoice_id).and_then(|id| c.store.borrow().invoice(id).ok());
        let number = bill.map(|b| b.number).unwrap_or_default();
        check(number.starts_with("TL/") && t.get_d_info().contains(&number), "the stitching bill has its own number series", &mut f);
        check(waiting_to_print() == waiting && t.get_d_bill() > 0, "nothing prints at hand over; Print bill is on the order", &mut f);
        let saved = crate::paths::bills_dir().join(format!("{}.pdf", number.replace('/', "-")));
        let apart = saved.starts_with(std::env::temp_dir());
        if apart {
            let _ = std::fs::remove_file(&saved);
            t.invoke_pdf_bill();
        }
        check(apart && saved.is_file(), "A4 / PDF saves the stitching bill, and what a test saves stays out of Documents", &mut f);
        check(
            !c.store.borrow().invoices("", None, None, 500).unwrap_or_default().iter().any(|b| b.number == number),
            "the stitching bill is not in the shop's Bills",
            &mut f,
        );
        check(
            c.store.borrow().tailoring_cash().unwrap_or_default() == Paise::from_rupees(600)
                && c.store.borrow().account_balance(retail_domain::accounting::acct::CASH).unwrap_or_default() == drawer,
            "stitching cash goes to the tailoring cash, not the shop drawer",
            &mut f,
        );
        let inv_id = c.store.borrow().tailoring_order(o.id).ok().and_then(|d| d.invoice_id).unwrap_or(0);
        let printed = crate::print::invoice_data(&c.store.borrow(), inv_id, "80", false);
        check(
            printed.as_ref().is_ok_and(|d| d.shop_name == "Demo Tailors" && d.shop_gstin.is_empty() && d.title == "Bill" && d.tax_rows.is_empty() && d.stitching.is_some() && d.money.as_ref().is_some_and(|m| m.total == "₹600" && m.left.is_empty() && m.paid.len() == 2)),
            "the stitching bill prints as Demo Tailors, with its order, every payment, and no GST",
            &mut f,
        );
        let shop_pl = c.store.borrow().profit_and_loss(retail_store::clock::today(), retail_store::clock::today()).unwrap_or_default();
        let own_income = -c.store.borrow().tailoring_balance(retail_domain::accounting::acct::TAILORING_INCOME).unwrap_or_default();
        check(
            !shop_pl.income.iter().any(|l| l.code == retail_domain::accounting::acct::TAILORING_INCOME) && own_income == Paise::from_rupees(600) && c.store.borrow().books_balance().unwrap_or(false),
            "stitching income is in the tailoring book only, never the shop's profit",
            &mut f,
        );

        // One list of orders, found by day or by name, which comes back as it was left.
        let found = |t: &Tailor| (0..t.get_orders().row_count()).filter_map(|i| t.get_orders().row_data(i)).map(|r| r.left.to_string()).collect::<Vec<_>>();
        go(c, "tailoring");
        let none = t.get_list() == 0 && found(&t).is_empty();
        t.set_list(3);
        t.invoke_list_changed();
        t.set_day(1);
        t.invoke_day_changed();
        let handed = found(&t) == ["Paid"] && t.get_from() == today.as_str() && t.get_to() == today.as_str();
        t.set_day(2);
        t.invoke_day_changed();
        let yesterday = found(&t).is_empty();
        t.set_search("lakshmi".into());
        t.invoke_search_changed();
        let all = t.get_list() == 4 && found(&t).len() == 1;
        t.invoke_search_enter();
        let opened = ui.global::<App>().get_page() == "tailoring-detail";
        t.invoke_back();
        let kept = t.get_list() == 4 && t.get_search() == "lakshmi";
        t.set_search("".into());
        t.invoke_search_changed();
        let back = t.get_list() == 3 && t.get_day() == 2;
        check(none && handed && yesterday && all && opened && kept && back, &format!("orders are listed by day, and a search looks through all of them ({none}, {handed}, {yesterday}, {all}, {opened}, {kept}, {back})"), &mut f);

        // Tailoring's own money, each payment under its day.
        t.set_view(1);
        t.invoke_view_changed();
        let rows: Vec<String> = (0..t.get_m_payments().row_count()).filter_map(|i| t.get_m_payments().row_data(i)).map(|r| r.c.to_string()).collect();
        let figures: Vec<String> = (0..t.get_m_figures().row_count()).filter_map(|i| t.get_m_figures().row_data(i)).map(|k| k.value.to_string()).collect();
        check(
            t.get_n_cash() == "₹600" && rows == ["₹600", "₹400", "₹200"] && figures == ["₹600", "₹600", "₹600"],
            &format!("Tailoring shows its own money, each payment under its day ({rows:?}, {figures:?})"),
            &mut f,
        );
    }

    eprintln!("selftest: an order with no advance");
    {
        // The customer pays nothing now (the user, 2026-12-27): booked with 0, the order and its
        // slip say Advance paid ₹0 and all of it to pay. Take advance with 0 prints the slip.
        go(c, "tailoring-new");
        t.set_phone("9845012346".into());
        t.invoke_phone_changed("9845012346".into());
        t.set_name("Radha".into());
        t.invoke_edit_job(0, "charge".into(), "600".into());
        t.set_advance("0".into());
        t.invoke_save(false);
        let line = t.get_d_paid().row_data(0).map(|p| format!("{} {} {}", p.what, p.amount, p.when)).unwrap_or_default();
        check(ui.global::<App>().get_page() == "tailoring-detail" && line == "Advance paid ₹0 " && t.get_d_left() == "₹600", &format!("an order booked with 0 says Advance paid ₹0 and what is left ({line}, {})", t.get_error()), &mut f);
        let id = c.store.borrow().tailoring_orders(retail_store::tailoring::OrderList::ToStitch, None, "Radha").unwrap_or_default().first().map(|o| o.id).unwrap_or(0);
        let slip = crate::print::slip_data(c, id).ok().and_then(|d| d.money);
        check(slip.is_some_and(|m| m.left == "₹600" && m.paid.len() == 1 && m.paid[0].label == "Advance paid" && m.paid[0].amount == "₹0" && m.paid[0].when.is_empty()), "its slip says the same", &mut f);

        let waiting = waiting_to_print();
        t.invoke_pay(crate::tailoring::ADVANCE);
        t.invoke_save_pay();
        let blank = t.get_pay_open() && t.get_dialog_error() == "Enter the amount received, or 0 for no advance";
        t.set_pay_amount("0".into());
        t.invoke_pay_edited();
        let note = t.get_pay_note() == "₹600 left to collect";
        t.invoke_save_pay();
        let nothing = c.store.borrow().order_payments(id).is_ok_and(|p| p.is_empty());
        check(blank && note && !t.get_pay_open() && nothing && waiting_to_print() != waiting, &format!("Take advance with 0 records nothing and prints the slip ({blank}, {note}, {nothing}, {})", t.get_dialog_error()), &mut f);
        t.set_pay_open(false);
        t.set_cancel_reason("Only a test".into());
        t.invoke_cancel_order();
    }

    eprintln!("selftest: the owner's own jobs and measurements");
    {
        go(c, "tailoring");
        t.set_view(2);
        t.invoke_view_changed();
        let before = t.get_kinds().row_count();
        t.invoke_kind_open(0);
        t.set_kw_name("sherwani".into());
        t.set_kw_charge("1500".into());
        t.invoke_kw_edit(0, "Full Length".into());
        t.invoke_kw_edit(1, "Chest".into());
        t.invoke_kw_edit(2, "Waist".into());
        t.invoke_kw_move(2, true);
        t.invoke_kw_drop(2);
        let boxes = t.get_kw_fields().row_count();
        t.invoke_kw_save();
        let last = t.get_kinds().row_data(before);
        check(
            boxes == 3 && !t.get_kw_open() && last.as_ref().is_some_and(|k| k.name == "Sherwani" && k.charge == "₹1,500" && k.fields == "Full Length, Waist"),
            &format!("the owner adds a job with their own measurements ({boxes}, {last:?})"),
            &mut f,
        );
        // On a new order it is there to choose, and what is measured for it changes without
        // losing what is typed.
        go(c, "tailoring-new");
        let names: Vec<String> = (0..t.get_job_types().row_count()).filter_map(|i| t.get_job_types().row_data(i)).map(|s| s.to_string()).collect();
        let at = names.iter().position(|n| n == "Sherwani").unwrap_or(0) as i32;
        t.invoke_job_type_changed(0, at);
        t.invoke_edit_measure(0, 1, "34 1/2".into());
        t.invoke_edit_job(0, "instructions".into(), "Golden buttons".into());
        t.invoke_change_measures(0);
        t.invoke_kw_edit(1, "Waist Round".into());
        t.invoke_kw_edit(2, "Neck".into());
        t.invoke_kw_save();
        let job = t.get_jobs().row_data(0);
        let measures: Vec<String> = job.iter().flat_map(|j| (0..j.measures.row_count()).filter_map(|i| j.measures.row_data(i))).map(|m| format!("{}={}", m.name, m.value)).collect();
        check(
            names.last().is_some_and(|n| n == "Add a job…") && measures == ["Full Length=", "Waist Round=34 1/2", "Neck="]
                && job.is_some_and(|j| j.charge == "1500" && j.instructions == "Golden buttons" && j.type_index == at),
            &format!("what is measured changes from a new order, and what was typed stays ({measures:?})"),
            &mut f,
        );
        // "Add a job…" opens the window, and the new job takes its place on the order.
        t.invoke_job_type_changed(0, names.len() as i32 - 1);
        let open = t.get_kw_open() && t.get_kw_new() && t.get_jobs().row_data(0).is_some_and(|j| j.type_index == at);
        t.set_kw_name("Frock".into());
        t.set_kw_like(1);
        t.invoke_kw_like_changed();
        let like = t.get_kw_fields().row_count() > 2;
        t.invoke_kw_save();
        let on_order = t.get_jobs().row_data(0).is_some_and(|j| j.measures.row_count() > 1 && j.type_index == names.len() as i32 - 1);
        check(open && like && on_order, &format!("a job missing from the list is added from the order ({open}, {like}, {on_order})"), &mut f);
        // An order booked for it, to change once the job is off the list.
        t.set_phone("9845012345".into());
        t.invoke_phone_changed("9845012345".into());
        t.invoke_edit_measure(0, 0, "28".into());
        t.invoke_save(false);
        let frock = t.get_d_id();
        // Taken off again, so the rest of the self-test starts from the usual list.
        go(c, "tailoring");
        t.set_view(2);
        t.invoke_view_changed();
        for name in ["Sherwani", "Frock"] {
            let id = (0..t.get_kinds().row_count()).filter_map(|i| t.get_kinds().row_data(i)).find(|k| k.name == name).map_or(0, |k| k.id);
            t.invoke_kind_open(id);
            t.invoke_kw_remove();
        }
        check(t.get_kinds().row_count() == before, "a job can be taken off the list", &mut f);
        t.invoke_open(frock);
        t.invoke_edit_order();
        let job = t.get_jobs().row_data(0);
        let chosen = job.as_ref().and_then(|j| t.get_job_types().row_data(j.type_index as usize)).unwrap_or_default();
        t.invoke_save(false);
        let steps = t.get_d_events().row_count();
        t.invoke_edit_order();
        t.invoke_edit_job(0, "pieces".into(), "2".into());
        t.invoke_save(false);
        let now = c.store.borrow().tailoring_order(frock as i64).unwrap();
        check(
            chosen == "Frock" && job.is_some_and(|j| !j.listed) && steps == 1 && now.jobs[0].job_type == "Frock" && now.jobs[0].pieces == 2 && now.jobs[0].measurements[0].1 == "28",
            &format!("an order keeps a job that is off the list, and saving no change says nothing ({chosen}, {steps}, {})", t.get_error()),
            &mut f,
        );
        t.set_cancel_reason("Selftest".into());
        t.invoke_cancel_order();
    }

    phone_tailoring(c, &mut f);

    eprintln!("selftest: return");
    go(c, "returns");
    let r = ui.global::<Returns>();
    let inv = c.store.borrow().invoices("", None, None, 10).unwrap_or_default().into_iter().find(|i| c.store.borrow().invoice(i.id).is_ok_and(|d| d.lines.len() == 1) && i.number.starts_with("INV") && i.total > Paise::from_rupees(1_000));
    if let Some(inv) = inv {
        r.invoke_choose(inv.id as i32);
        let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
        r.invoke_set_qty(line, "1".into());
        r.set_settle(0);
        r.invoke_submit();
        check(r.get_done().contains("Credit note"), "return made a credit note", &mut f);
        check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(Qty::units(4)), "returned item back in stock", &mut f);
    } else {
        check(false, "found the kurti bill to return", &mut f);
    }

    eprintln!("selftest: return to vendor");
    let before = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    let st = ui.global::<Stock>();
    st.invoke_open_return();
    st.set_r_vendor(0);
    st.set_r_reason("Colour runs".into());
    st.invoke_r_add(m.variant_id as i32);
    st.invoke_r_edit(0, "qty".into(), "1".into());
    st.invoke_r_post();
    if !st.get_r_error().is_empty() {
        eprintln!("       return screen says: {}", st.get_r_error());
    }
    check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(before - Qty::ONE), "debit note took 1 out of stock", &mut f);

    eprintln!("selftest: cancel today's bill");
    let before = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    go(c, "bills");
    let p = ui.global::<People>();
    let newest = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next();
    if let Some(inv) = newest {
        p.invoke_open_bill(inv.id as i32);
        check(p.get_bd_open() && p.get_bd_can_cancel(), "today's bill offers Cancel", &mut f);
        p.set_bd_confirm(true);
        p.invoke_cancel_bill();
        check(!p.get_dialog_error().is_empty(), "cancel asks for a reason first", &mut f);
        p.set_bd_reason("Scanned the wrong piece".into());
        p.invoke_cancel_bill();
        if !p.get_dialog_error().is_empty() {
            eprintln!("       bills screen says: {}", p.get_dialog_error());
        }
        check(c.store.borrow().invoice(inv.id).map(|d| d.status).ok().as_deref() == Some("cancelled"), "bill marked cancelled", &mut f);
        check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(before), "cancelled bill's item back in stock", &mut f);
        check(!p.get_bd_open(), "dialog closed after cancelling", &mut f);

        // Cancellation and recreation (PRD §13): the cancelled bill offers Make it again,
        // which puts its items on New bill to correct and finish.
        p.invoke_open_bill(inv.id as i32);
        check(p.get_bd_remake(), "a bill cancelled today offers Make it again", &mut f);
        p.invoke_remake_bill();
        let lines = b.get_rows();
        check(
            ui.global::<crate::App>().get_page() == "bill" && lines.row_count() == 1 && lines.row_data(0).is_some_and(|l| l.name.contains("urti")),
            "Make it again puts the cancelled bill's items on New bill",
            &mut f,
        );
        let again = c.store.borrow().cart_from_cancelled_bill(inv.id).ok().and_then(|cart| c.store.borrow().preview_sale(&cart).ok()).map(|p| p.totals.grand_total);
        check(again == Some(inv.total), "the bill made again comes to the same total", &mut f);
        // Not finished here, so later steps keep their stock.
        b.invoke_new_bill();
    } else {
        check(false, "found the bill to cancel", &mut f);
    }

    eprintln!("selftest: stock count");
    go(c, "stock-count");
    let k = ui.global::<crate::Count>();
    let on_hand = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    k.set_search(m.barcode.clone().into());
    k.invoke_scan(m.barcode.clone().into());
    check(k.get_lines().row_count() == 1, "scanning a tag adds the item to the count", &mut f);
    check(!k.get_can_save(), "nothing to save while the count matches", &mut f);
    k.set_reason(1);
    k.invoke_edit(0, (on_hand + Qty::ONE).to_string().into());
    k.invoke_reason_changed();
    check(!k.get_can_save(), "lost items cannot go up", &mut f);
    k.set_reason(0);
    k.invoke_edit(0, (on_hand - Qty::ONE).to_string().into());
    k.invoke_reason_changed();
    check(k.get_can_save() && k.get_summary().contains("1 fewer"), "shelf count shows 1 fewer", &mut f);
    k.invoke_save();
    if !k.get_error().is_empty() {
        eprintln!("       stock count says: {}", k.get_error());
    }
    check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(on_hand - Qty::ONE), "stock count corrects stock", &mut f);
    check(k.get_result().contains("ADJ/") && k.get_lines().row_count() == 0, "stock count confirms and clears the list", &mut f);

    eprintln!("selftest: section and whole-shop count");
    full_count(c, &m, &mut f);

    eprintln!("selftest: item stock history");
    crate::products::open_history(c, m.variant_id);
    let pr = ui.global::<crate::Products>();
    let rows = pr.get_history_rows();
    let newest = rows.row_data(0);
    check(pr.get_history_open() && rows.row_count() >= 4, "stock history lists the item's movements", &mut f);
    check(newest.as_ref().is_some_and(|r| r.title == "Stock corrected"), "newest movement first (the stock count)", &mut f);
    let paid = c.store.borrow().vendor_cost_history(m.variant_id).unwrap_or_default();
    check(!paid.is_empty() && pr.get_cost_rows().row_count() == paid.len() && pr.get_cost_summary().contains(paid[0].vendor.as_str()), "cost by vendor lists each vendor bill with the rate paid", &mut f);
    let on_hand = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand.to_string()).unwrap_or_default();
    check(newest.is_some_and(|r| r.c.to_string() == on_hand), "stock after the newest movement equals stock on hand", &mut f);
    pr.set_history_open(false);

    eprintln!("selftest: day book and cash book");
    go(c, "reports");
    let a = ui.global::<crate::Admin>();
    a.set_period(0);
    a.set_report(8);
    a.set_r_book(0);
    a.invoke_report_changed();
    check(a.get_r_rows().row_count() > 3 && a.get_r_summary().starts_with("Day book"), "day book lists today's entries", &mut f);
    a.set_r_book(1);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let last = rows.row_data(rows.row_count().saturating_sub(1)).map(|r| r.c.to_string());
    let cash = c.store.borrow().account_balance(acct::CASH).map(|p| p.format_inr()).ok();
    check(rows.row_count() > 1 && last == cash, "cash book ends at the cash in the shop", &mut f);
    a.set_r_book(4);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    check((0..rows.row_count()).filter_map(|i| rows.row_data(i)).any(|r| r.title == "Cash" && r.sub.contains("bills +")), "payments by mode show cash from bills", &mut f);
    a.set_r_book(3);
    a.invoke_report_changed();
    check(a.get_r_summary().starts_with("Expenses"), "expenses by head open", &mut f);
    a.set_r_book(0);
    a.set_report(7);
    a.set_r_acct(2);
    a.invoke_report_changed();
    let owed = c.store.borrow().account_balance(acct::PAYABLES).map(|p| (-p).format_inr()).unwrap_or_default();
    check(a.get_r_summary().contains(&format!("{owed} in all")), "vendor dues by age add up to vendor dues", &mut f);
    a.set_r_acct(1);
    a.invoke_report_changed();
    let due = c.store.borrow().account_balance(acct::RECEIVABLES).map(|p| p.format_inr()).unwrap_or_default();
    check(a.get_r_summary().contains(&format!("{due} in all")), "customer dues by age add up to customer dues", &mut f);
    a.set_r_acct(0);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let last = rows.row_data(rows.row_count().saturating_sub(1));
    check(a.get_r_summary().contains("They match") && last.as_ref().is_some_and(|r| r.title == "Total" && r.a == r.b), "trial balance debits equal credits", &mut f);
    let cash_row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.sub.starts_with(&format!("Account {} ", acct::CASH)));
    if let Some(r) = cash_row {
        a.invoke_r_open(r.id);
        let cash = c.store.borrow().account_balance(acct::CASH).unwrap_or_default();
        let rows = a.get_r_rows();
        let closing = rows.row_data(rows.row_count().saturating_sub(1)).map(|r| r.c.to_string());
        check(a.get_r_acct() == 3 && a.get_r_summary().starts_with("Cash in shop") && closing == Some(cash.format_inr()), "clicking an account opens its ledger, ending at its balance", &mut f);
    } else {
        check(false, "trial balance lists cash in shop", &mut f);
    }
    a.set_r_acct(0);
    a.set_report(0);
    // Sales by month (PRD §19.3 seasonal apparel trends): this financial year month by
    // month, each month its days added up, the same days a year before beside it.
    a.set_r_sales(0);
    a.set_r_span(crate::admin::SPAN_MONTH);
    a.set_r_year(0);
    a.invoke_report_changed();
    {
        let t = retail_store::clock::today();
        let (fy_from, _, _) = crate::admin::period_range(crate::admin::P_YEAR, t, time::Month::April);
        let taxable = |from: time::Date| c.store.borrow().sales_by_day(from, t).unwrap_or_default().iter().map(|d| d.taxable).sum::<Paise>();
        let month_start = time::Date::from_calendar_date(t.year(), t.month(), 1).unwrap_or(t);
        let rows: Vec<_> = (0..a.get_r_rows().row_count()).filter_map(|i| a.get_r_rows().row_data(i)).collect();
        let months = (t.year() - fy_from.year()) * 12 + t.month() as i32 - fy_from.month() as i32 + 1;
        let this = rows.iter().rev().nth(1);
        let total = rows.last();
        check(
            a.get_r_summary().starts_with("Sales by month in financial year")
                && a.get_r_h_title() == "Month"
                && a.get_r_bars()
                && rows.len() as i32 == months + 1
                && this.is_some_and(|r| r.title == crate::admin::month_name(t.year(), t.month() as u8) && r.c == taxable(month_start).format_inr().as_str() && r.bar > 0.0)
                && total.is_some_and(|r| r.title == "Total" && r.kind == "group" && r.c == taxable(fy_from).format_inr().as_str()),
            "sales by month lists each month of the year so far with its days added up, and the year's total",
            &mut f,
        );
        let years = a.get_r_years();
        let mut spec = crate::admin::ReportSpec::new(0, fy_from, t, "this financial year", "This financial year");
        spec.span = crate::admin::SPAN_MONTH;
        let csv = crate::admin::report_csv(&crate::admin::build_report(&c.store.borrow(), &spec));
        check(
            years.row_data(0).is_some_and(|y| y.ends_with(" so far"))
                && csv.starts_with("Month,From,To,Bills,Sales with GST,Discount,GST,Sales before GST,Cost of goods,Gross profit,Bills a year before,")
                && csv.lines().count() as i32 == months + 1
                && crate::admin::report_file_name(c) == format!("sales-by-month-{}-to-{}.csv", retail_store::clock::fmt_date(fy_from), retail_store::clock::fmt_date(t)),
            "sales by month has a financial year menu and saves a spreadsheet with a line for each month",
            &mut f,
        );
    }
    a.set_r_span(crate::admin::SPAN_DAY);
    a.set_r_sales(1);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let kurti = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title.contains("urti"));
    let kurti_sold = kurti.as_ref().map(|r| r.a.to_string());
    check(kurti.is_some_and(|r| r.sub.contains("returned")), "sales by item lists the kurti with its return taken off", &mut f);
    a.set_r_sales(crate::admin::S_BOUGHT);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let kurti = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title.contains("urti"));
    check(
        a.get_r_summary().starts_with("Bought against sold this month") && a.get_r_h_c() == "Sell-through" && kurti.is_some_and(|r| r.sub.contains("returned") && Some(r.b.to_string()) == kurti_sold && !r.c.is_empty()),
        "bought against sold shows the kurti sold as Sales by item does, less its return, with a sell-through",
        &mut f,
    );
    let t = retail_store::clock::today();
    let mut spec = crate::admin::ReportSpec::new(0, t, t, "today", "Today");
    spec.sales = crate::admin::S_BOUGHT;
    let view = crate::admin::build_report(&c.store.borrow(), &spec);
    let csv = crate::admin::report_csv(&view);
    check(
        csv.starts_with("Item,Brand,Size and colour,Unit,Bought on vendor bills,Sent back to vendors,Sold on bills,Returned by customers,On hand now,Sell-through %\n") && csv.lines().count() == view.rows.len() + 1,
        "bought against sold saves a spreadsheet with a column for each number",
        &mut f,
    );
    a.set_r_cut(1);
    a.invoke_report_changed();
    check(a.get_r_h_title() == "Item, size and colour" && crate::admin::report_file_name(c).starts_with("bought-against-sold-by-size-and-colour-"), "bought against sold can show each size and colour", &mut f);
    group_by(c, &a, &mut f);
    group_by_more(c, &a, &mut f);
    owner_reports(c, &a, &mut f);
    a.set_r_cut(0);
    crate::admin::show_all(&a);
    a.set_r_sales(crate::admin::S_RETURNS);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let titles: Vec<String> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).map(|r| r.title.to_string()).collect();
    check(["Customer return", "Bill cancelled", "Sent back to vendor"].iter().all(|t| titles.iter().any(|x| x == t)), "returns and cancellations list all three kinds", &mut f);
    a.set_r_sales(0);
    a.set_report(crate::admin::R_PURCHASES);
    a.set_r_purch(0);
    a.invoke_report_changed();
    let (_, input) = c.store.borrow().purchase_gst(retail_store::clock::today(), retail_store::clock::today()).unwrap_or_default();
    check(a.get_r_rows().row_count() > 0 && a.get_r_summary().contains(&format!("GST paid {}", input.format_inr())), "purchases by vendor match input GST", &mut f);
    eprintln!("selftest: GST return files");
    a.invoke_gx_show();
    check(a.get_gx_open() && a.get_gx_months().row_count() == 12 && a.get_gx_month() == 1, "GST return files open on last month", &mut f);
    a.set_gx_month(0);
    a.invoke_gx_month_changed();
    check(a.get_gx_registered() && a.get_gx_lines().row_count() >= 5, "this month's GST files are summarised", &mut f);
    let t = retail_store::clock::today();
    let (from, to) = retail_store::gst_export::month_range(t.year(), t.month());
    let month = c.store.borrow().gst_return(from, to);
    match month {
        Ok(g) => {
            check(g.matches_reports && !g.b2cs.is_empty() && !g.docs.is_empty() && !g.purchases.is_empty(), "GST return files add up to Reports → GST and HSN", &mut f);
            let base = std::env::temp_dir().join("lr-selftest-gst");
            let _ = std::fs::remove_dir_all(&base);
            let saved = crate::gst_files::write(&base, &g).map(|dir| std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0));
            check(matches!(saved, Ok(10)), "GST return files saved in a folder for the month", &mut f);
            let _ = std::fs::remove_dir_all(&base);
        }
        Err(e) => check(false, &format!("GST return files: {e}"), &mut f),
    }
    a.set_gx_open(false);
    eprintln!("selftest: stock corrections and own use");
    let gift = {
        let owner = c.actor();
        c.store.borrow_mut().post_own_use(&owner, &[(m.variant_id, Qty::ONE)], retail_store::ownuse::OwnUseReason::Gift, "Selftest gift").map(|r| r.number)
    };
    check(gift.is_ok(), "a gift takes the item out of stock", &mut f);
    a.set_report(4);
    a.set_r_stock(1);
    a.set_period(0);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let titles: Vec<String> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).map(|r| r.title.to_string()).collect();
    check(titles.iter().any(|t| t == "Shelf count") && titles.iter().any(|t| t == "Gift"), "stock corrections list shows the shelf count and the gift", &mut f);
    // The item count and the section count are both corrections.
    check(a.get_r_summary().contains("2 corrections") && a.get_r_summary().contains("1 document"), "stock corrections summary counts both kinds", &mut f);
    a.set_r_stock(0);
    a.set_report(0);
    check(c.store.borrow().books_balance().unwrap_or(false), "books still balance after the gift", &mut f);

    eprintln!("selftest: annual business summary");
    let year = crate::print::annual_summary_data(c);
    check(year.left.len() == 3 && year.right.len() == 2 && year.check.starts_with("All entries balance"), "year summary has sales, GST, profit and loss, stock, balance sheet, and the books check", &mut f);
    match retail_docs::Renderer::new().annual_summary(&year) {
        Ok(pdf) => {
            check(pdf.starts_with(b"%PDF"), "year summary renders to PDF", &mut f);
            if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                let _ = std::fs::write(format!("{dir}/annual-selftest.pdf"), pdf);
            }
        }
        Err(e) => check(false, &format!("year summary renders to PDF: {e}"), &mut f),
    }

    eprintln!("selftest: customer and vendor statements");
    let pp = ui.global::<crate::People>();
    let metro = c.store.borrow().vendors("Metro").ok().and_then(|v| v.first().cloned());
    if let Some(v) = metro {
        pp.invoke_open_statement("vendor".into(), v.id as i32);
        check(pp.get_st_open() && pp.get_st_rows().row_count() > 0, "vendor statement lists bills and payments", &mut f);
        check(pp.get_st_summary().contains(&v.payable.format_inr()), "vendor statement ends at what the shop owes", &mut f);
        pp.set_st_open(false);
    } else {
        check(false, "vendor Metro exists for the statement", &mut f);
    }
    let cust = {
        let owner = c.actor();
        let id = c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Selftest Khata".into(), phone: "9000000077".into(), ..Default::default() }).ok();
        if let Some(id) = id {
            let _ = c.store.borrow_mut().add_opening_balance(&owner, "customer", id, Paise::from_rupees(800), "Selftest");
            let _ = c.store.borrow_mut().receive_due(&owner, id, retail_domain::accounting::PaymentMode::Cash, Paise::from_rupees(300), "");
        }
        id
    };
    if let Some(id) = cust {
        pp.invoke_open_statement("customer".into(), id as i32);
        check(pp.get_st_rows().row_count() == 2 && pp.get_st_summary().starts_with("Selftest Khata owes ₹500.00"), "customer statement runs old dues less payment to what they owe", &mut f);
        pp.set_st_open(false);
        let data = crate::people::statement_data(c, "customer", id);
        match retail_docs::Renderer::new().statement(&data) {
            Ok(pdf) => {
                check(pdf.starts_with(b"%PDF") && data.rows.len() == 2, "customer statement renders to A4 PDF", &mut f);
                if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                    let _ = std::fs::write(format!("{dir}/statement-selftest.pdf"), pdf);
                }
            }
            Err(e) => check(false, &format!("customer statement renders to A4 PDF: {e}"), &mut f),
        }
    } else {
        check(false, "customer for the statement saved", &mut f);
    }

    eprintln!("selftest: profit and loss, balance sheet, discount watch");
    go(c, "reports");
    let a = ui.global::<crate::Admin>();
    a.set_period(0);
    a.set_report(1);
    a.set_r_tops(false);
    a.set_r_outcomes(false);
    for g in 0..3 {
        a.set_r_group(g);
        a.invoke_report_changed();
        check(a.get_r_rows().row_count() > 0 && a.get_r_summary().contains("discount given"), &format!("discount watch fills in, grouping {g}"), &mut f);
    }
    discount_budget(c, &mut f);
    go(c, "reports");
    a.set_report(5);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let has = |t: &str| (0..rows.row_count()).any(|i| rows.row_data(i).is_some_and(|r| r.title.starts_with(t)));
    check(has("Sales") && has("Cost of goods sold") && has("Net "), "profit and loss lists sales, cost, and the result", &mut f);
    a.set_report(6);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let last = rows.row_data(rows.row_count().saturating_sub(1)).map(|r| r.tag.to_string());
    check(last.as_deref() == Some("Matches") && a.get_r_summary().contains("Both sides match"), "balance sheet sides match", &mut f);

    eprintln!("selftest: print any report");
    // Every report and switch prints what is on screen: the same headings and rows, the
    // details under each name, and shaded total lines in bold.
    let sample = std::env::var("DOCS_SAMPLE_DIR").ok();
    let renderer = retail_docs::Renderer::new();
    // (0, 4) is Sales → By day with By month, (0, 5) Sales by brand (see `sales_switch`); (1, 3)
    // Discount Watch → Highest discounts; (10, n) Purchases' three views.
    let switches: [(i32, i32); 28] = [(0, 0), (0, 4), (0, 1), (0, 5), (0, 2), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3), (2, 0), (10, 0), (10, 1), (10, 2), (3, 0), (4, 0), (4, 1), (4, 3), (5, 0), (6, 0), (7, 0), (7, 1), (7, 2), (7, 3), (8, 0), (8, 1), (8, 2), (8, 3)];
    let mut wrong = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    a.set_period(crate::admin::P_YEAR);
    for (report, sub) in switches.into_iter().chain([(8, 4), (8, 5), (9, 0)]) {
        a.set_report(report);
        report_switch(&a, report, sub);
        a.invoke_report_changed();
        let heads = [a.get_r_h_a(), a.get_r_h_b(), a.get_r_h_d(), a.get_r_h_c(), a.get_r_h_e()].iter().filter(|h| !h.is_empty()).count();
        let on_screen = a.get_r_rows().row_count();
        let name = crate::admin::report_pdf_name(c);
        names.insert(name.clone());
        let ok = match crate::admin::report_doc(c) {
            Ok(doc) => {
                let shape = doc.columns.len() == 1 + heads && doc.columns[0].label == a.get_r_h_title().as_str() && doc.rows.len() == on_screen && doc.rows.iter().all(|r| r.cells.len() == doc.columns.len()) && a.get_r_summary().starts_with(doc.summary.as_str()) && !doc.title.is_empty();
                let pdf = renderer.report(&doc).ok().filter(|p| p.starts_with(b"%PDF"));
                if let (Some(dir), Some(pdf)) = (&sample, &pdf) {
                    let _ = std::fs::write(format!("{dir}/{name}"), pdf);
                }
                shape && pdf.is_some() && name == crate::admin::report_file_name(c).replace(".csv", ".pdf")
            }
            Err(_) => false,
        };
        if !ok {
            wrong.push(format!("{report}/{sub} {name}"));
        }
    }
    sales_switch(&a, 0);
    a.set_r_tops(true);
    a.set_r_purch(0);
    check(wrong.is_empty(), &format!("all 31 reports print as shown, named like their spreadsheets{}", if wrong.is_empty() { String::new() } else { format!(" (wrong: {})", wrong.join(", ")) }), &mut f);
    check(names.len() == 31, &format!("each report saves under its own name ({} names for 31 reports)", names.len()), &mut f);
    a.set_report(5);
    a.invoke_report_changed();
    let (fy_from, fy_to, _) = crate::admin::period_range(crate::admin::P_YEAR, retail_store::clock::today(), time::Month::April);
    let pl = crate::admin::report_doc(c).unwrap_or_default();
    check(
        pl.title == "Profit and loss"
            && pl.period == format!("This financial year, {} to {}", retail_store::clock::display_date(fy_from), retail_store::clock::display_date(fy_to))
            && pl.rows.iter().any(|r| r.cells[0] == "Total income" && r.style == "total")
            && pl.rows.last().is_some_and(|r| r.cells[0].starts_with("Net ") && r.style == "total")
            && crate::admin::report_pdf_name(c) == format!("profit-and-loss-{}-to-{}.pdf", retail_store::clock::fmt_date(fy_from), retail_store::clock::fmt_date(fy_to)),
        "profit and loss prints with its dates, and its totals in bold",
        &mut f,
    );
    a.set_report(7);
    a.set_r_acct(0);
    a.invoke_report_changed();
    let tb = crate::admin::report_doc(c).unwrap_or_default();
    check(
        tb.period.starts_with("As of ") && !tb.summary.contains("Click") && tb.columns.iter().map(|x| x.label.as_str()).collect::<Vec<_>>() == ["Account", "Debit", "Credit"] && tb.rows.last().is_some_and(|r| r.style == "total" && r.cells[0] == "Total" && r.cells[1] == r.cells[2]) && tb.rows.iter().all(|r| r.sub.starts_with("Account ") || r.cells[0] == "Total"),
        "trial balance prints debit and credit columns, each account's details, and the matching totals",
        &mut f,
    );
    a.set_report(8);
    a.set_r_book(0);
    a.invoke_report_changed();
    let book = crate::admin::report_doc(c).unwrap_or_default();
    check(book.title == "Day book" && book.rows.len() > 5 && book.rows.iter().all(|r| !r.sub.is_empty()), "day book prints every entry with the accounts it moved", &mut f);
    a.set_period(0);
    a.set_r_book(0);
    a.set_r_acct(0);
    a.set_r_stock(0);
    a.set_r_sales(0);

    eprintln!("selftest: bank accounts and UPI QR");
    upi_qr(c, &m, &mut f);

    eprintln!("selftest: customers and reminders");
    customers_and_reminders(c, &m, &mut f);
    part_paid(c, &m, &mut f);

    eprintln!("selftest: what should I order");
    {
        let r = ui.global::<crate::Reorder>();
        // A reorder level above what is on the shelf, so the kurti is running low.
        let _ = c.store.borrow().conn().execute("UPDATE products SET reorder_level = 50 WHERE id = (SELECT product_id FROM variants WHERE id = ?1)", [m.variant_id]);
        go(c, "reorder");
        let rows = r.get_rows();
        let items: Vec<crate::ReorderRow> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).filter(|x| !x.group).collect();
        check(!items.is_empty() && rows.row_data(0).is_some_and(|x| x.group) && !r.get_summary().is_empty(), "What should I order? lists items under their headings", &mut f);
        if let Some(first) = items.first() {
            let drafts = c.store.borrow().purchase_bills(Some("draft")).map(|d| d.len()).unwrap_or(0);
            let stock_before = c.store.borrow().stock_reconciles().unwrap_or_default();
            let row_of = |r: &crate::Reorder| {
                let rows = r.get_rows();
                (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|x| x.index == first.index)
            };
            r.invoke_set_order(first.index, "3".into());
            check(r.get_chosen() == 1, "typing a quantity ticks the item", &mut f);
            // Only the rows on screen are made: the list keeps what a row made again shows.
            check(row_of(&r).is_some_and(|x| x.selected && x.order == "3"), "its row shows the tick and the amount typed", &mut f);
            r.invoke_set_order(first.index, "".into());
            check(r.get_chosen() == 0 && row_of(&r).is_some_and(|x| !x.selected), "clearing the amount takes its tick off on screen too", &mut f);
            r.invoke_toggle(first.index, true);
            r.invoke_set_order(first.index, "3".into());
            check(r.get_chosen() == 1 && row_of(&r).is_some_and(|x| x.selected && x.order == "3"), "a tick and an amount order the item", &mut f);
            r.invoke_make_draft();
            let after = c.store.borrow().purchase_bills(Some("draft")).map(|d| d.len()).unwrap_or(0);
            check(after == drafts + 1 && c.store.borrow().stock_reconciles().unwrap_or_default() == stock_before, "the order becomes a vendor bill draft and stock is unchanged", &mut f);
        }
    }

    eprintln!("selftest: end-of-day closing");
    go(c, "money");
    let expected = c.store.borrow().expected_cash().unwrap_or_default();
    check(!a.get_cl_closed() && a.get_cl_expected().contains(&expected.format_inr()), "closing shows the cash the app expects", &mut f);
    // ₹10 short; keep ₹100 and put the rest in the bank.
    let counted = (expected - Paise::from_rupees(10)).max(Paise::from_rupees(100));
    a.set_cl_counted(counted.to_plain().into());
    a.set_cl_keep("100".into());
    a.set_cl_rest(1);
    a.invoke_cl_edited();
    a.invoke_cl_review();
    check(a.get_cl_confirm() && a.get_cl_effects().row_count() == 3, "closing asks to confirm with what it will do", &mut f);
    let bank_before = c.store.borrow().account_balance(acct::BANK).unwrap_or_default();
    a.invoke_close_day();
    if !a.get_cl_error().is_empty() {
        eprintln!("       closing says: {}", a.get_cl_error());
    }
    let cash_after = c.store.borrow().account_balance(acct::CASH).unwrap_or_default();
    let bank_after = c.store.borrow().account_balance(acct::BANK).unwrap_or_default();
    check(a.get_cl_closed() && cash_after == Paise::from_rupees(100), "after closing the books show the cash kept in the drawer", &mut f);
    check(bank_after - bank_before == counted - Paise::from_rupees(100), "the rest of the cash went to the bank", &mut f);
    let again = {
        let owner = c.actor();
        c.store.borrow_mut().close_day(&owner, Paise::from_rupees(100), Paise::from_rupees(100), retail_store::closing::CashOut::Owner, "").is_err()
    };
    check(again, "a day closes only once", &mut f);
    a.set_report(8);
    a.set_r_book(5);
    a.set_period(0);
    a.invoke_report_changed();
    check(a.get_r_rows().row_count() == 1 && a.get_r_summary().contains("1 closing"), "day closings list today's closing", &mut f);
    a.set_r_book(0);
    a.set_report(0);

    eprintln!("selftest: yesterday and last month in reports");
    {
        use crate::admin::{P_LAST_MONTH, P_MONTH, P_YEAR, P_YESTERDAY, period_range};
        let t = retail_store::clock::today();
        let (lm_from, lm_to, _) = period_range(P_LAST_MONTH, t, time::Month::April);
        // Bills are always dated the day they are made, so to have something in last month
        // the self-test posts a vendor bill dated last month and moves one bill without a
        // return there (on this temporary database only; journals keep their own dates).
        let owner = c.actor();
        let metro = c.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
        let posted = metro.and_then(|vendor_id| {
            let day = lm_from + time::Duration::days(4);
            let draft = retail_store::purchase::PurchaseDraft {
                vendor_id,
                supplier_bill_no: "SELFTEST-LM-1".into(),
                bill_date: day,
                received_date: day,
                bill_discount: Default::default(),
                round_off: Paise::ZERO,
                notes: String::new(),
                lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: m.variant_id, qty: Qty::units(2), rate: Paise::from_rupees(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
            };
            let mut st = c.store.borrow_mut();
            st.save_purchase_draft(&owner, None, &draft).and_then(|id| st.post_purchase(&owner, id, &[])).ok()
        });
        check(posted.is_some(), "a vendor bill dated last month is posted", &mut f);
        let moved = c
            .store
            .borrow()
            .conn()
            .execute(
                "UPDATE sales_invoices SET date = ?1 WHERE id = (SELECT id FROM sales_invoices WHERE status = 'final' AND tailoring_book = 0 AND id NOT IN (SELECT invoice_id FROM sales_returns) ORDER BY id LIMIT 1)",
                [retail_store::clock::fmt_date(lm_from + time::Duration::days(9))],
            )
            .unwrap_or(0);
        check(moved == 1, "one bill moved into last month", &mut f);

        go(c, "reports");
        let a = ui.global::<crate::Admin>();
        a.set_report(2);
        a.set_period(P_LAST_MONTH);
        a.invoke_report_changed();
        let month = c.store.borrow().gst_return(lm_from, lm_to);
        match month {
            Ok(g) => {
                let sales = g.sales_totals();
                let input = g.input_totals();
                let summary = a.get_r_summary().to_string();
                check(!sales.tax().is_zero() && !input.tax().is_zero(), "last month has sales GST and input GST to compare", &mut f);
                check(
                    summary.starts_with(&format!("GST last month ({})", g.month_label()))
                        && summary.contains(&format!("collected on sales {}", sales.tax().format_inr()))
                        && summary.contains(&format!("paid on vendor bills {}", input.tax().format_inr())),
                    "last month's GST report equals that month's GST return files",
                    &mut f,
                );
                let rows = a.get_r_rows();
                let on_screen: Vec<String> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).map(|r| r.a.to_string()).collect();
                let taxable: Paise = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).filter_map(|r| Paise::parse(&r.a.replace(['₹', ','], "")).ok()).sum();
                check(!on_screen.is_empty() && taxable == sales.taxable, "last month's GST rates add up to the files' value before GST", &mut f);
                check(g.matches_reports && summary.contains("hold these same amounts"), "last month's GST report says the return files match", &mut f);
                check(crate::admin::report_file_name(c) == format!("gst-{}.csv", crate::admin::period_slug(lm_from, lm_to)) && crate::admin::period_slug(lm_from, lm_to).len() == 7, "last month's GST spreadsheet is named for the month", &mut f);
                a.set_report(3);
                a.invoke_report_changed();
                check(a.get_r_summary().contains(&format!("value before GST {}", g.hsn_totals().taxable.format_inr())) && a.get_r_summary().contains("hold these same amounts"), "last month's HSN report equals that month's HSN files", &mut f);
                a.invoke_gx_show();
                check(a.get_gx_month() == 1 && a.get_gx_lines().iter().any(|l| l.contains(&sales.taxable.format_inr())), "GST return files open on last month with the same value", &mut f);
                a.set_gx_open(false);
                a.set_period(P_MONTH);
                a.invoke_report_changed();
                // On a month's last day This month is the whole month, which the files cover too.
                let today = retail_store::clock::today();
                let month_end = today.next_day().is_none_or(|d| d.month() != today.month());
                check(month_end || !a.get_r_summary().contains("hold these same amounts"), "only last month's GST report mentions the return files", &mut f);
            }
            Err(e) => check(false, &format!("last month's GST return files: {e}"), &mut f),
        }
        a.set_report(0);
        a.set_r_sales(0);
        a.set_period(P_YESTERDAY);
        a.invoke_report_changed();
        let yesterday = retail_store::clock::display_date(t.previous_day().unwrap_or(t));
        check(a.get_r_summary().starts_with(&format!("Sales yesterday ({yesterday}): ₹0.00 from 0 bills")), "yesterday's sales are empty on a new shop", &mut f);
        check(crate::admin::report_file_name(c) == format!("sales-{}.csv", retail_store::clock::fmt_date(t.previous_day().unwrap_or(t))), "yesterday's spreadsheet is named for the day", &mut f);
        a.set_period(P_YEAR);
        a.invoke_report_changed();
        check(a.get_r_summary().starts_with("Sales financial year"), "financial year is still offered", &mut f);
        a.set_report(6);
        a.set_period(P_LAST_MONTH);
        a.invoke_report_changed();
        check(a.get_r_summary().contains("Both sides match") && crate::admin::report_file_name(c) == format!("balance-sheet-{}.csv", retail_store::clock::fmt_date(t)), "the balance sheet stays as of today whatever the period", &mut f);
        a.set_report(0);
        a.set_period(0);

        eprintln!("selftest: stock value on a date");
        // The vendor bill dated last month above is the only stock on hand at the end of last
        // month; everything else came in today.
        a.set_report(4);
        a.set_r_stock(2);
        a.set_r_as_of("".into());
        a.invoke_report_changed();
        let year_end = crate::admin::last_year_end(t, time::Month::April);
        check(a.get_r_as_of() == retail_store::clock::display_date(year_end).as_str(), "stock value starts at the last financial year end", &mut f);
        a.set_r_as_of(retail_store::clock::display_date(lm_to).into());
        a.invoke_r_as_of_edited();
        let v = c.store.borrow().stock_valuation(lm_to).unwrap_or_default();
        let screen = |a: &crate::Admin| -> Vec<crate::ListRow> {
            let r = a.get_r_rows();
            (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
        };
        // By item name at first: Kurti, then the total; it opens to the item.
        let sections = screen(&a);
        let section_ok = sections.len() == 2 && sections[0].title.as_str() == "Kurti" && sections[0].a.as_str() == "2" && sections[1].title.as_str() == "Total stock value" && a.get_r_drill();
        a.invoke_r_open(sections.first().map(|r| r.id).unwrap_or(-1));
        let item = screen(&a).into_iter().find(|r| r.title.as_str() == crate::fmt::item_name(&m.product_name, "Biba"));
        let opened_words = format!("{} | {} | {}", a.get_r_back(), a.get_r_summary(), crate::admin::report_file_name(c));
        let opened = a.get_r_back() == "All item names" && a.get_r_summary().starts_with("Item name Kurti at the end of ") && crate::admin::report_file_name(c).starts_with("stock-valuation-item-name-kurti-");
        a.invoke_r_go_back();
        check(
            v.rows.len() == 1 && v.rows[0].variant_id == m.variant_id && v.rows[0].qty == Qty::units(2) && v.total == Paise::from_rupees(1_000) && v.matches_books(),
            "stock at the end of last month is the 2 pieces billed by the vendor then, equal to the books",
            &mut f,
        );
        check(
            section_ok && opened && item.is_some_and(|r| r.a.as_str() == "2" && r.c.as_str() == Paise::from_rupees(1_000).format_inr().as_str()) && a.get_r_summary().contains("Matches the stock value in the books"),
            &format!("the screen shows last month's stock by item name, the item opens to it, and it matches the books ({} {opened_words})", sections.first().map(|r| r.title.to_string()).unwrap_or_default()),
            &mut f,
        );
        a.set_r_val_cut(2);
        a.invoke_report_changed();
        let biba = screen(&a);
        check(
            biba.first().is_some_and(|r| r.title.as_str() == "Biba" && r.c.as_str() == Paise::from_rupees(1_000).format_inr().as_str()) && crate::admin::report_file_name(c).starts_with("stock-valuation-by-brand-") && crate::admin::report_doc(c).is_ok_and(|d| d.title == "Stock valuation by brand" && d.rows.first().is_some_and(|r| r.style == "group" && r.cells[0] == "Biba")),
            "stock value by brand, printed with each brand's items under it",
            &mut f,
        );
        a.set_r_val_cut(crate::admin::CUT_ITEM_NAME);
        a.invoke_report_changed();
        check(crate::admin::report_file_name(c) == format!("stock-valuation-{}.csv", retail_store::clock::fmt_date(lm_to)), "the stock valuation spreadsheet is named for its day", &mut f);
        a.set_r_as_of(retail_store::clock::display_date(t).into());
        a.invoke_report_changed();
        let now = c.store.borrow().stock_valuation(t).unwrap_or_default();
        check(now.matches_books() && now.total == c.store.borrow().stock_reconciles().map(|x| x.0).unwrap_or_default(), "stock value today equals stock on hand and the books", &mut f);
        a.set_r_as_of("32-13-2026".into());
        a.invoke_report_changed();
        check(a.get_r_rows().row_count() == 0 && a.get_r_summary().contains("is not a date"), "a wrong date is explained, not guessed", &mut f);
        let doc = crate::admin::valuation_doc(&c.store.borrow(), &{
            let mut spec = crate::admin::ReportSpec::new(4, t, t, "", "");
            spec.stock = 2;
            spec
        });
        check(
            doc.rows.iter().filter(|r| r.style == "group").count() == now.groups().len() && doc.rows.iter().filter(|r| r.style.is_empty()).count() == now.rows.len() && doc.rows.last().is_some_and(|r| r.style == "total" && r.cells[5] == now.total.format_inr()),
            "stock valuation PDF lists every item under its group, with the total",
            &mut f,
        );
        match retail_docs::Renderer::new().report(&doc) {
            Ok(pdf) => {
                check(pdf.starts_with(b"%PDF"), "stock valuation renders to an A4 PDF", &mut f);
                if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                    let _ = std::fs::write(format!("{dir}/stock-valuation-selftest.pdf"), pdf);
                }
            }
            Err(e) => check(false, &format!("stock valuation PDF: {e}"), &mut f),
        }
        a.set_r_as_of("".into());

        eprintln!("selftest: slow stock");
        // A dupatta bought 120 days ago and never sold is slow at 60 and 90 days, but has not
        // been in the shop 180 days. Everything else came in this month or last.
        let owner = c.actor();
        let dupatta = {
            let mut st = c.store.borrow_mut();
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Model(String::new()), "Silk");
            let input = retail_store::catalog::ProductInput {
                sub_item: String::new(),
                item: "Dupatta".into(),
                model: "Silk".into(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: retail_store::catalog::ProductKind::Garment,
                hsn: "6214".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![retail_store::catalog::VariantInput { color: "Rani pink".into(), price: Paise::from_rupees(1_450), mrp: Paise::from_rupees(1_450), ..Default::default() }],
            };
            st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid)).ok().and_then(|v| v.first().map(|x| x.variant_id))
        };
        let bought = dupatta.zip(metro).and_then(|(vid, vendor_id)| {
            let day = t - time::Duration::days(120);
            let draft = retail_store::purchase::PurchaseDraft {
                vendor_id,
                supplier_bill_no: "SELFTEST-OLD-1".into(),
                bill_date: day,
                received_date: day,
                bill_discount: Default::default(),
                round_off: Paise::ZERO,
                notes: String::new(),
                lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: vid, qty: Qty::units(3), rate: Paise::from_rupees(800), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
            };
            let mut st = c.store.borrow_mut();
            st.save_purchase_draft(&owner, None, &draft).and_then(|id| st.post_purchase(&owner, id, &[])).ok()
        });
        check(bought.is_some(), "a vendor bill dated 120 days ago is posted", &mut f);
        a.set_r_stock(3);
        a.set_r_slow(1);
        a.invoke_report_changed();
        let rows = a.get_r_rows();
        let first = rows.row_data(0);
        check(
            rows.row_count() == 1 && first.as_ref().is_some_and(|r| r.title.as_str() == "Dupatta SILK" && r.a.as_str() == "3" && r.b.as_str() == "Never" && r.c.as_str() == Paise::from_rupees(2_400).format_inr().as_str()),
            "slow stock at 90 days lists only the dupatta nobody bought",
            &mut f,
        );
        check(a.get_r_summary().starts_with("1 item in the shop for at least 90 days"), "slow stock summary counts it", &mut f);
        check(crate::admin::report_file_name(c) == format!("slow-stock-90-days-{}.csv", retail_store::clock::fmt_date(t)), "slow stock spreadsheet says how many days", &mut f);
        a.set_r_stock_cut(2);
        a.invoke_report_changed();
        let rows = a.get_r_rows();
        let first = rows.row_data(0);
        check(
            rows.row_count() == 1
                && first.as_ref().is_some_and(|r| r.title.as_str() == "No brand" && r.a.as_str() == "3" && r.b.as_str() == "Never")
                && a.get_r_summary().starts_with("1 item in the shop for at least 90 days")
                && crate::admin::report_file_name(c) == format!("slow-stock-90-days-by-brand-{}.csv", retail_store::clock::fmt_date(t)),
            "slow stock by brand puts the dupatta under No brand",
            &mut f,
        );
        a.set_r_stock_cut(crate::admin::CUT_VARIANT);
        a.set_r_slow(2);
        a.invoke_report_changed();
        check(a.get_r_rows().row_count() == 0 && a.get_r_summary().starts_with("Nothing has gone 180 days without a sale"), "at 180 days the dupatta is still too new to be slow", &mut f);
        a.set_r_slow(1);
        a.set_r_stock(0);
        a.set_report(0);
    }

    eprintln!("selftest: year-end reports");
    {
        use retail_domain::accounting::PaymentMode;
        // A vendor bill dated ten days before the last year end, with ₹2,000 paid: the only
        // entry in last year's books.
        let t = retail_store::clock::today();
        let year_end = crate::admin::last_year_end(t, time::Month::April);
        let owner = c.actor();
        let vendor = c.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
        let kurta = {
            let mut st = c.store.borrow_mut();
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Model(String::new()), "Silk");
            let input = retail_store::catalog::ProductInput {
                sub_item: String::new(),
                item: "Kurta".into(),
                model: "Silk".into(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: retail_store::catalog::ProductKind::Garment,
                hsn: "6211".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![retail_store::catalog::VariantInput { size: "L".into(), color: "Ivory".into(), price: Paise::from_rupees(2_400), mrp: Paise::from_rupees(2_400), ..Default::default() }],
            };
            st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid)).ok().and_then(|v| v.first().map(|x| x.variant_id))
        };
        let posted = kurta.zip(vendor).and_then(|(vid, vendor_id)| {
            let day = year_end - time::Duration::days(10);
            let draft = retail_store::purchase::PurchaseDraft {
                vendor_id,
                supplier_bill_no: "SELFTEST-LAST-YEAR".into(),
                bill_date: day,
                received_date: day,
                bill_discount: Default::default(),
                round_off: Paise::ZERO,
                notes: String::new(),
                lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: vid, qty: Qty::units(4), rate: Paise::from_rupees(1_500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
            };
            let mut st = c.store.borrow_mut();
            st.save_purchase_draft(&owner, None, &draft).and_then(|id| st.post_purchase(&owner, id, &[(PaymentMode::Cash, Paise::from_rupees(2_000))])).ok()
        });
        check(posted.is_some(), "a vendor bill dated in the last financial year is posted", &mut f);

        go(c, "reports");
        a.invoke_yp_show();
        let years = a.get_yp_years();
        let last = crate::year_pack::years(c.store.borrow().first_entry_date().ok().flatten(), t, time::Month::April);
        check(
            a.get_yp_open() && years.row_count() == 2 && a.get_yp_year() == 1 && years.row_data(1).is_some_and(|y| y.starts_with(&last[1].label)) && last[1].to == year_end,
            "year-end reports offer last year and this year so far, starting on last year",
            &mut f,
        );
        let lines = a.get_yp_lines();
        let said = (0..lines.row_count()).filter_map(|i| lines.row_data(i)).map(|l| l.to_string()).collect::<Vec<_>>().join(" ");
        check(a.get_yp_ok() && said.contains(&format!("1 item worth {} at cost", Paise::from_rupees(6_000).format_inr())) && said.contains("26 files"), "last year's stock at its end is the 4 kurtas, and the books check out", &mut f);
        check(a.get_yp_folder().ends_with(&last[1].folder()), "files go in a folder named for the year", &mut f);

        let pack = crate::year_pack::build(&c.store.borrow(), &last[1]);
        match pack {
            Ok(pack) => {
                let names: Vec<&str> = pack.files.iter().map(|(n, _)| n.as_str()).collect();
                let file = |n: &str| pack.files.iter().find(|(x, _)| x == n).map(|(_, b)| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
                check(
                    names.len() == 26
                        && names[..4] == ["00 Read me.txt", "01 Year summary.pdf", "02 Profit and loss.pdf", "02 Profit and loss.csv"]
                        && names.contains(&"05 Stock valuation.csv")
                        && names.contains(&"13 Vendor dues by age.pdf")
                        && pack.files.iter().filter(|(n, _)| n.ends_with(".pdf")).all(|(_, b)| b.starts_with(b"%PDF")),
                    "the pack holds the read-me, the year summary, and 12 reports as PDF and CSV",
                    &mut f,
                );
                check(pack.files.iter().filter(|(n, _)| n.ends_with(".csv") || n.ends_with(".txt")).all(|(_, bytes)| {
                    let text = String::from_utf8_lossy(bytes).to_lowercase();
                    !text.contains("margin") && !text.contains("safe price")
                }), "the accountant's year pack excludes margins and safe prices even when prepared by the owner", &mut f);
                let read_me = file("00 Read me.txt");
                check(
                    pack.all_ok() && !read_me.contains("PROBLEM") && read_me.contains(&format!("OK: Stock valuation at the end of {}: {} at cost", retail_store::clock::display_date(year_end), Paise::from_rupees(6_000).format_inr())),
                    "the read-me lists the checks, all OK",
                    &mut f,
                );
                // On the year end the vendor was owed the bill less the ₹2,000 paid; this
                // year's vendor bills and payments are not counted.
                let dues = file("13 Vendor dues by age.csv");
                check(dues.lines().count() == 2 && dues.lines().nth(1).is_some_and(|l| l.starts_with("METRO") && l.ends_with(",4300.00")), "vendor dues at the year end are the bill less what was paid then", &mut f);
                let bs = file("03 Balance sheet.csv");
                check(bs.lines().any(|l| l.starts_with("Stock value,") && l.ends_with(",6000.00")) && !bs.contains("Sales"), "the balance sheet is at the year end, before this year's bills", &mut f);
                let base = std::env::temp_dir().join(format!("local-retail-selftest-pack-{}", std::process::id()));
                match crate::year_pack::write(&base, &pack) {
                    Ok(dir) => check(dir.ends_with(last[1].folder()) && std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0) == 26, "the pack saves all 26 files into its year's folder", &mut f),
                    Err(e) => check(false, &format!("the pack saves: {e}"), &mut f),
                }
                let _ = std::fs::remove_dir_all(&base);
                if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                    let _ = crate::year_pack::write(std::path::Path::new(&dir), &pack);
                }
            }
            Err(e) => check(false, &format!("year-end reports: {e}"), &mut f),
        }
        // This year so far: stock at the end of today is the stock on hand.
        a.set_yp_year(0);
        a.invoke_yp_year_changed();
        let now = crate::year_pack::build(&c.store.borrow(), &last[0]);
        let on_hand = c.store.borrow().stock_reconciles().map(|x| x.0).unwrap_or_default();
        check(
            a.get_yp_folder().ends_with(&last[0].folder())
                && last[0].folder().ends_with("so far")
                && now.as_ref().is_ok_and(|p| p.all_ok() && p.files.iter().any(|(n, b)| n == "05 Stock valuation.csv" && String::from_utf8_lossy(b).lines().last().is_some_and(|l| l.ends_with(&format!(",{}", on_hand.to_plain()))))),
            "this year so far: stock at the end of today is the stock on hand",
            &mut f,
        );
        a.set_yp_open(false);
    }

    eprintln!("selftest: what do these numbers mean");
    {
        // Every report and switch explains each of its columns.
        go(c, "reports");
        let a = ui.global::<crate::Admin>();
        a.set_period(crate::admin::P_YEAR);
        let mut unexplained = Vec::new();
        let switches: [(i32, i32); 33] = [
            (0, 0), (0, 1), (0, 2), (0, 3), (0, 5), (1, 0), (1, 1), (1, 2), (1, 3), (2, 0), (10, 0), (10, 1), (10, 2), (3, 0), (4, 0), (4, 1), (4, 2), (4, 3),
            (5, 0), (6, 0), (7, 0), (7, 1), (7, 2), (7, 3), (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (9, 0), (0, 6), (4, 0),
        ];
        for (i, (report, sub)) in switches.into_iter().enumerate() {
            a.set_report(report);
            report_switch(&a, report, sub);
            // The last: items running low.
            a.set_r_low_only(i == 32);
            a.invoke_report_changed();
            let heads: Vec<String> = [a.get_r_h_title(), a.get_r_h_a(), a.get_r_h_b(), a.get_r_h_d(), a.get_r_h_c(), a.get_r_h_e()].iter().filter(|h| !h.is_empty()).map(|h| h.to_string()).collect();
            a.invoke_ex_show();
            let terms = a.get_ex_terms();
            let words: Vec<String> = (0..terms.row_count()).filter_map(|i| terms.row_data(i)).map(|t| t.title.to_string()).collect();
            if !a.get_ex_open() || a.get_ex_about().is_empty() || words.len() < heads.len() || words[..heads.len()] != heads[..] {
                unexplained.push(format!("{report}/{sub}"));
            }
            a.set_ex_open(false);
        }
        sales_switch(&a, 0);
        a.set_r_tops(true);
        a.set_r_purch(0);
        a.set_r_low_only(false);
        check(unexplained.is_empty(), &format!("every report says what each of its columns means{}", if unexplained.is_empty() { String::new() } else { format!(" (not: {})", unexplained.join(", ")) }), &mut f);

        // A shawl bought at ₹800 and sold twice at 40% off with the owner's approval: one more
        // than was in stock, below cost, and with a discount over 20% of the listed price.
        let owner = c.actor();
        let metro = c.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
        let shawl = {
            let mut st = c.store.borrow_mut();
            let _ = st.add_detail_value(&owner, retail_store::details::Detail::Model(String::new()), "Selftest");
            let input = retail_store::catalog::ProductInput {
                sub_item: String::new(),
                item: "Shawl".into(),
                model: "Selftest".into(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: retail_store::catalog::ProductKind::Garment,
                hsn: "6214".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![retail_store::catalog::VariantInput { color: "Grey".into(), price: Paise::from_rupees(1_000), mrp: Paise::from_rupees(1_000), ..Default::default() }],
            };
            st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid)).ok().and_then(|v| v.first().map(|x| x.variant_id))
        };
        let sold = shawl.zip(metro).and_then(|(vid, vendor_id)| {
            let t = retail_store::clock::today();
            let draft = retail_store::purchase::PurchaseDraft {
                vendor_id,
                supplier_bill_no: "SELFTEST-EX-1".into(),
                bill_date: t,
                received_date: t,
                bill_discount: Default::default(),
                round_off: Paise::ZERO,
                notes: String::new(),
                lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: vid, qty: Qty::ONE, rate: Paise::from_rupees(800), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
            };
            let mut st = c.store.borrow_mut();
            st.save_purchase_draft(&owner, None, &draft).and_then(|id| st.post_purchase(&owner, id, &[])).ok()?;
            let v = st.variant(vid).ok()?;
            let cart = retail_store::sales::Cart {
                lines: vec![retail_store::sales::CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: retail_store::sales::CartDiscount::Percent(4_000), rate_override_bps: None }],
                discount_reason: "Selftest clearance".into(),
                ..Default::default()
            };
            let total = st.preview_sale(&cart).ok()?.totals.grand_total;
            let co = retail_store::sales::Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO,
                payments: vec![(retail_domain::accounting::PaymentMode::Cash, total)],
                client_key: retail_store::sales::new_client_key(),
                stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Selftest of report checks".into() }),
                tailoring_order_id: None,
                advance_applied: Paise::ZERO,
            };
            st.finalize_sale(&owner, &cart, &co).ok()
        });
        check(sold.is_some(), "the owner approves selling two shawls at 40% off with one in stock", &mut f);
        let looks = |a: &crate::Admin| -> Vec<String> {
            let l = a.get_ex_looks();
            (0..l.row_count()).filter_map(|i| l.row_data(i)).filter(|x| x.kind != "advice").map(|x| x.title.to_string()).collect()
        };
        a.set_period(crate::admin::P_TODAY);
        a.set_report(0);
        a.set_r_sales(1);
        a.invoke_report_changed();
        a.invoke_ex_show();
        let said = looks(&a);
        check(a.get_ex_title() == "Sales by item" && said.iter().any(|l| l.starts_with("Shawl SELFTEST: sold for") && l.contains("below cost")), "sales by item names the shawl sold below cost", &mut f);
        a.set_report(1);
        a.set_r_tops(false);
        a.set_r_group(0);
        a.invoke_report_changed();
        a.invoke_ex_show();
        let said = looks(&a);
        check(said.iter().any(|l| l.starts_with("Selftest clearance: 40% off the listed price")), "Discount Watch names the reason with a discount over 20%", &mut f);
        a.set_report(4);
        a.set_r_stock(0);
        a.invoke_report_changed();
        a.invoke_ex_show();
        let said = looks(&a);
        // The dupatta from the slow stock step and last year's kurtas have not sold in 90 days.
        let slow = c.store.borrow().slow_stock(retail_store::clock::today(), 90).unwrap_or_default();
        let slow_value: Paise = slow.iter().map(|i| i.value).sum();
        check(
            said.first().is_some_and(|l| l.starts_with("Shawl SELFTEST, GREY: -1 in stock, below zero."))
                && slow.len() == 2
                && said.last().is_some_and(|l| l.starts_with(&format!("2 items worth {} at cost have had no sale in 90 days", slow_value.format_inr()))),
            "stock on hand names the shawl below zero first, and points to slow stock last",
            &mut f,
        );
        a.set_report(7);
        a.set_r_acct(1);
        a.invoke_report_changed();
        a.invoke_ex_show();
        check(looks(&a).is_empty() && a.get_ex_checked() == "Checked for dues over 90 days old.", "customer dues by age: nothing over 90 days, and says what was checked", &mut f);
        a.set_ex_open(false);
        a.set_r_acct(0);
        a.set_report(0);
        a.set_r_sales(0);
    }

    eprintln!("selftest: brands and sections");
    brands_and_sections(c, &mut f);

    eprintln!("selftest: accountant");
    {
        let a = ui.global::<crate::Admin>();
        go(c, "settings");
        a.set_user_role(1);
        a.set_cashier_name("CA Mehta".into());
        a.set_cashier_pin("2468".into());
        a.invoke_add_cashier();
        check(c.store.borrow().users().is_ok_and(|u| u.iter().any(|x| x.name == "CA Mehta" && x.is_accountant())), "the owner adds the accountant with their own PIN", &mut f);
        a.set_user_role(0);
        ui.global::<crate::App>().invoke_sign_out();
        sign_in_as(c, "CA Mehta", "2468");
        let app = ui.global::<crate::App>();
        check(app.get_is_accountant() && !app.get_is_owner() && c.store.borrow().is_read_only(), "the accountant signs in to a session that changes nothing", &mut f);
        check(app.get_page() == "home", "the accountant, who makes no bills, opens on Home", &mut f);
        app.invoke_navigate("bill".into());
        check(app.get_page() != "bill", "the accountant cannot open New bill", &mut f);
        app.invoke_navigate("dues".into());
        check(app.get_page() != "dues" && app.get_dues_attention() == 0, "the accountant cannot open Dues", &mut f);
        app.invoke_navigate("reports".into());
        check(app.get_page() == "reports", "the accountant opens Reports", &mut f);
        accountant_pricing(c, &mut f);
        let refused = {
            let user = c.actor();
            c.store.borrow_mut().add_opening_balance(&user, "customer", 1, Paise::from_rupees(1), "").is_err()
        };
        check(refused, "a change in the accountant's session is refused", &mut f);
        app.invoke_sign_out();
        sign_in_as(c, "Owner", "4826");
        check(c.is_owner() && !c.store.borrow().is_read_only(), "signing in as the owner again allows changes", &mut f);
    }

    people_pins(c, &mut f);
    employee_session(c, &mut f);
    auto_lock(c, &m, &mut f);
    allowances(c, &mut f);
    oversight(c, &mut f);
    drawer_and_expenses(c, &mut f);
    vendor_history(c, &mut f);
    owners_4c(c, &mut f);
    crash_note(c, &mut f);
    wrong_date(c, &mut f);
    updates(c, &mut f);
    items_decide(c, &mut f);
    box_names(c, &mut f);
    mistakes(c, &mut f);
    held_returns(c, &m, &mut f);
    late_and_no_bill(c, &m, &mut f);
    exchange_and_edit(c, &m, &mut f);
    returns_reports(c, &mut f);
    outcome_records(c, &mut f);
    scheduled_sale(c, &m, &mut f);
    clearance_sale(c, &mut f);
    party_import(c, &mut f);
    second_backup(c, &mut f);
    cloud_backup(c, &mut f);
    opening_balances(c, &mut f);
    tag_design(c, &m, &mut f);
    shelf_entry(c, &m, &mut f);
    old_records(c, &mut f);
    lifetime_sales(c, &mut f);
    credit_limits(c, &m, &mut f);
    no_returns(c, &mut f);
    bill_photos(c, &m, &mut f);
    new_item_on_vendor_bill(c, &mut f);
    bill_trip_ends(c, &mut f);
    piece_barcodes(c, &mut f);
    bill_line_prices(c, &mut f);
    whole_bill_discount(c, &mut f);
    new_prices_and_item_totals(c, &mut f);
    expense_receipts(c, &mut f);
    price_lists(c, &mut f);
    size_curves(c, &mut f);
    multi_buy(c, &mut f);
    combos(c, &mut f);
    sets_and_pairs(c, &mut f);
    compare_offers(c, &mut f);
    vendor_funded(c, &mut f);
    year_plan(c, &mut f);
    printer_dots(c, &mut f);
    printers_kept(c, &mut f);
    keyboard_moves(c, &m, &mut f);
    typed_discounts(c, &mut f);
    barcode_generator(c, &m, &mut f);
    no_takings_on_home(c, &mut f);

    eprintln!("selftest: books");
    let store = c.store.borrow();
    check(store.books_balance().unwrap_or(false), "all journals balance", &mut f);
    let (stock, inv) = store.stock_reconciles().unwrap_or_default();
    check(stock == inv, "stock value equals inventory account", &mut f);
    check(store.tailoring_balance(acct::CUSTOMER_ADVANCES).unwrap_or_default().is_zero(), "no advance left after hand-over", &mut f);
    drop(store);
    // Last, as it changes every bill: the shop was always under Composition (GST Composition
    // module), switched in Settings from the start.
    gst_composition(c, &mut f);
    starting_rate(c, &m, &mut f);
    f
}

/// The user's dad (2026-12-07): a line discount typed and then left by a click was not taken
/// off. Each key typed counts, on a line and on the whole bill (which has no Apply button);
/// leaving the box only says a mistake. Its own item at ₹949, so no other step's stock moves.
fn typed_discounts(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: a discount counts as it is typed, with no Enter and no Apply");
    let ui = c.ui();
    let owner = c.actor();
    let made = {
        use retail_store::details::Detail;
        let mut st = c.store.borrow_mut();
        for (d, x) in [(Detail::Brand, "Tdisc"), (Detail::Item, "Kurti"), (Detail::Model("Tdisc".into()), "D 1"), (Detail::Size, "M")] {
            let _ = st.add_detail_value(&owner, d, x);
        }
        let input = retail_store::catalog::ProductInput {
            item: "Kurti".into(),
            model: "D 1".into(),
            brand: "Tdisc".into(),
            kind: retail_store::catalog::ProductKind::Garment,
            hsn: "620444".into(),
            unit: "PCS".into(),
            variants: vec![retail_store::catalog::VariantInput { size: "M".into(), price: Paise::from_rupees(949), mrp: Paise::from_rupees(949), ..Default::default() }],
            ..Default::default()
        };
        st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid))
    };
    let Some(v) = made.ok().and_then(|v| v.into_iter().next()) else { return check(false, "the ₹949 kurti for typed discounts is made", f) };
    let _ = c.store.borrow_mut().post_opening_stock(&owner, v.variant_id, Qty::units(3), Paise::from_rupees(500));
    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_new_bill();
    b.invoke_scan(v.barcode.clone().into());
    for t in ["1", "10", "100"] {
        b.invoke_typing_discount(0, t.into());
    }
    let amount = |b: &Bill| b.get_rows().row_data(0).map(|r| r.amount.to_string()).unwrap_or_default();
    check(amount(&b) == "₹849.00" && b.get_total() == "₹849", &format!("₹100 typed in the line's box comes off at once ({}, to pay {})", amount(&b), b.get_total()), f);
    b.invoke_typing_discount(0, "10a".into());
    check(amount(&b) == "₹949.00", "a half-typed mistake takes nothing off", f);
    b.invoke_typing_discount(0, "100".into());
    b.invoke_set_discount(0, "100".into());
    // A scan that lands in the discount box adds the item and keeps the discount.
    let code = v.barcode.to_string();
    for n in 1..=code.chars().count() {
        b.invoke_typing_discount(0, code.chars().take(n).collect::<String>().into());
    }
    b.invoke_set_discount(0, code.clone().into());
    check(
        b.get_rows().row_data(0).map(|r| (r.qty.to_string(), r.discount.to_string())) == Some(("2".into(), "₹100".into())) && amount(&b) == "₹1,798.00",
        &format!("a scan into the discount box adds the piece and leaves the ₹100 as it was ({})", amount(&b)),
        f,
    );
    // The whole-bill discount has no Apply button: 10% typed counts, and follows the items.
    b.set_discount_open(true);
    b.set_bill_discount("10%".into());
    b.invoke_typing_bill_discount();
    check(b.get_total() == "₹1,618", &format!("10% typed off the whole bill comes off at once (to pay {})", b.get_total()), f);
    b.invoke_step_qty(0, -1);
    check(b.get_total() == "₹764", &format!("the 10% follows when a piece comes off (to pay {})", b.get_total()), f);
    b.set_bill_discount("5000".into());
    b.invoke_typing_bill_discount();
    check(b.get_total() == "₹849", "more than the bill takes nothing off", f);
    b.set_bill_discount("10%".into());
    b.invoke_typing_bill_discount();
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    check(b.get_finished() && b.get_done_total() == "₹764", &format!("the bill is saved with both discounts ({})", b.get_done_total()), f);
    b.invoke_new_bill();
}

/// Under Composition the vendor's GST is part of what an item costs: a new vendor bill line
/// starts at the price on its last vendor bill and says our cost under it (the owner,
/// 2026-11-29: "I added 260, it is showing 273"; then: 260 on the bill, 273 ours, worked out by
/// the system); the GST follows the price typed.
fn starting_rate(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: the price a vendor bill line starts at, and our cost");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    go(c, "stock");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_add_item(m.variant_id as i32);
    let (last, cost) = {
        let store = c.store.borrow();
        let vendor = store.vendors("").ok().and_then(|v| v.first().map(|v| v.id));
        (store.last_purchase_rate_from(m.variant_id, vendor).ok().flatten().map(|(r, _)| r), store.variant(m.variant_id).map(|v| v.unit_cost).unwrap_or_default())
    };
    let row = |s: &Stock| s.get_lines().row_data(0).unwrap_or_default();
    let rate = row(&s).rate.to_string();
    check(last.is_some_and(|r| r.to_plain() == rate) && rate != cost.to_plain(), &format!("a vendor bill line starts at the price before GST on the last bill ({rate}), not the cost with GST ({})", cost.to_plain()), f);
    s.invoke_edit_line(0, "rate".into(), "260".into());
    check(row(&s).our_cost == "Our cost ₹273", &format!("260 on their bill is 273 to the shop, said under it ({})", row(&s).our_cost), f);
    s.invoke_edit_line(0, "rate".into(), "3000".into());
    let high = row(&s).gst.to_string();
    s.invoke_edit_line(0, "rate".into(), "300".into());
    check(high == "18" && row(&s).gst == "5", &format!("the GST follows the price typed, 18% above ₹2,500 a piece ({high}, then {})", row(&s).gst), f);
    s.invoke_delete_draft();
    let hint = ui.global::<Products>().invoke_our_cost("6201".into(), "260".into());
    check(hint == "Our cost ₹273.00 with GST", &format!("Add product and Opening stock work out our cost too ({hint})"), f);
}

/// Enter and the arrow keys move between boxes, and names take their capitals as they are
/// typed (the user's dad, 2026-11-29: "type, mouse, type, mouse"): real key presses on the
/// vendor bill, the counter bill, and Add product.
/// Barcode generator (PRD §7.3b): a label typed with Enter alone, printed, and kept to print
/// again; a code made never the shop's; a shop item's code warned about; a code too long to
/// scan refused; and nothing in stock or the books changed.
/// Home faces the counter, so it shows no takings or dues (the user, 2026-12-12): today's
/// sales and bills are on Money, dues on Customers and Vendors.
fn no_takings_on_home(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: no takings on Home");
    let ui = c.ui();
    go(c, "home");
    let work = ui.global::<crate::Home>().get_work();
    let money: Vec<String> = work.iter().filter(|w| w.target != "upi-waiting" && (w.title.contains('₹') || w.detail.replace("₹1.5 crore", "").contains('₹'))).map(|w| w.title.to_string()).collect();
    check(money.is_empty(), &format!("Home's attention list names no shop totals ({money:?})"), f);
    go(c, "money");
    let a = ui.global::<crate::Admin>();
    let bills = a.get_m_bills().to_string();
    check(bills.contains("bill") && !a.get_m_sales().is_empty(), &format!("Money shows today's sales with the bills under them ({bills})"), f);
    go(c, "customers");
    check(ui.global::<crate::People>().get_dues_total().starts_with("Customers owe you ₹"), "Customers shows what customers owe", f);
    go(c, "vendors");
    check(ui.global::<crate::People>().get_vendor_total().starts_with("You owe vendors ₹"), "Vendors shows what the shop owes vendors", f);
}

fn barcode_generator(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use slint::platform::{Key, WindowEvent};
    eprintln!("selftest: barcode generator");
    let ui = c.ui();
    let nav = ui.global::<crate::Nav>();
    let l = ui.global::<crate::Labels>();
    let settle = || {
        for _ in 0..2 {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        }
        slint::platform::update_timers_and_animations();
    };
    let press = |text: slint::SharedString| {
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    };
    let moves = std::rc::Rc::new(std::cell::Cell::new(0));
    {
        let moves = moves.clone();
        nav.on_next(move || moves.set(moves.get() + 1));
    }
    let key = |k: Key| {
        press(k.into());
        let moved = moves.get() > 0;
        while moves.get() > 0 {
            moves.set(moves.get() - 1);
            crate::ctx::enter_move(&ui);
        }
        settle();
        if moved {
            nav.set_entering(false);
            settle();
        }
    };
    let typ = |t: &str| {
        for ch in t.chars() {
            press(ch.to_string().into());
        }
        settle();
    };
    let counts = || {
        let s = c.store.borrow();
        let n = |t: &str| s.conn().query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
        (n("journal_lines"), n("stock_movements"), n("barcodes"), n("variants"))
    };
    let before = counts();
    let printed_before = c.store.borrow().printed_labels().map(|v| v.len()).unwrap_or(0);

    go(c, "barcodes");
    settle();
    let made = l.get_code().to_string();
    check(retail_domain::labels::made_number(&made).is_some() && c.store.borrow().find_by_code(&made).ok().flatten().is_none(), &format!("the page starts with a code of its own ({made})"), f);

    // Every box by Enter alone, in the app's casing, and Enter on How many prints.
    nav.invoke_go("lb-brand".into());
    settle();
    typ("meera tailors");
    key(Key::Return);
    typ("blouse");
    key(Key::Return);
    typ("princess cut");
    key(Key::Return);
    typ("pc 7");
    key(Key::Return);
    typ("38");
    key(Key::Return);
    typ("maroon");
    key(Key::Return);
    typ("450");
    key(Key::Return);
    key(Key::Return);
    typ("silk lining");
    key(Key::Return);
    typ("made to order");
    key(Key::Return);
    // QR code or Barcode, then the code, then How many.
    key(Key::Return);
    key(Key::Return);
    typ("2");
    check(l.get_copies() == "2", &format!("Enter goes from the last word through the code to How many, its number selected ({})", l.get_copies()), f);
    key(Key::Return);
    key(Key::Return);
    let got = crate::labels::read(&l);
    check(
        got.brand == "Meera Tailors" && got.item == "Blouse" && got.sub_item == "Princess Cut" && got.model == "PC 7" && got.size == "38" && got.colour == "MAROON" && got.price == "450" && got.mrp.is_empty() && got.other == "Silk Lining" && got.top == "Made to Order",
        &format!("each box is written as typed by Enter alone, in the app's casing ({got:?})"),
        f,
    );
    let list = c.store.borrow().printed_labels().unwrap_or_default();
    check(
        list.len() == printed_before + 1 && list.first().is_some_and(|p| p.label.code == made && p.copies == 2 && p.label.brand == "Meera Tailors"),
        "Enter on Print prints the label and keeps it to print again",
        f,
    );
    check(l.get_printed().row_count() == list.len() && l.get_printed().row_data(0).is_some_and(|r| r.title.starts_with("Meera Tailors Blouse Princess Cut PC 7 · 38 · MAROON")), "the label is first under Printed before", f);
    check(l.get_error().is_empty() && l.get_picture_width() > 10.0, "the preview shows the label", f);

    // New label: a fresh code, never the one printed.
    l.invoke_clear();
    settle();
    let next = l.get_code().to_string();
    check(next != made && retail_domain::labels::made_number(&next).is_some() && l.get_brand().is_empty(), &format!("New label empties the boxes with a new code ({next})"), f);
    l.invoke_new_code();
    check(l.get_code() != next.as_str(), "New code changes the code", f);

    // A shop item's code is warned about, not linked.
    l.set_item("Gift box".into());
    l.set_code(m.sku.clone().into());
    crate::labels::refresh_now(c);
    check(l.get_warning().contains("would sell that item"), &format!("a shop item's code is warned about ({})", l.get_warning()), f);
    // A code too long for a barcode's bars to scan is refused with what to do.
    l.set_kind(1);
    l.set_code("ABCDEFGHIJKLMNOPQRSTUVWXYZABCD".into());
    crate::labels::refresh_now(c);
    check(l.get_error().contains("too long for a barcode"), &format!("a barcode too long to scan is refused ({})", l.get_error()), f);
    l.invoke_print();
    check(c.store.borrow().printed_labels().map(|v| v.len()).unwrap_or(0) == list.len(), "a label that would not scan is not printed", f);

    // The label printed comes back to print again, and comes off the list.
    l.invoke_use_printed(0);
    check(crate::labels::read(&l) == list[0].label && l.get_copies() == "1", "a label printed before fills the boxes again", f);
    l.invoke_forget(0);
    check(c.store.borrow().printed_labels().map(|v| v.len()).unwrap_or(0) == list.len() - 1, "x takes a label off the list", f);

    check(counts() == before, "the barcode generator changes no stock, item, code, or book", f);
    l.invoke_clear();
}

fn keyboard_moves(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use slint::platform::{Key, WindowEvent};
    eprintln!("selftest: Enter and the arrow keys");
    let ui = c.ui();
    let nav = ui.global::<crate::Nav>();
    // What the window does between key presses: rows made, and a box taking the keyboard.
    let settle = || {
        for _ in 0..2 {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        }
        slint::platform::update_timers_and_animations();
    };
    let press = |text: slint::SharedString| {
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    };
    // The self-test runs inside one of the window's timers, and the window runs no timer from
    // inside another, so Enter's move (a timer in the app) is made here right after the key,
    // as the app makes it right after the key is done.
    let moves = std::rc::Rc::new(std::cell::Cell::new(0));
    {
        let moves = moves.clone();
        nav.on_next(move || moves.set(moves.get() + 1));
    }
    let key = |k: Key| {
        press(k.into());
        let moved = moves.get() > 0;
        while moves.get() > 0 {
            moves.set(moves.get() - 1);
            crate::ctx::enter_move(&ui);
        }
        settle();
        if moved {
            nav.set_entering(false);
            settle();
        }
    };
    let typ = |t: &str| {
        for ch in t.chars() {
            press(ch.to_string().into());
        }
        settle();
    };
    let go_to = |name: &str| {
        settle();
        nav.invoke_go(name.into());
        settle();
    };

    // A new vendor's name in capitals as it is typed.
    let s = ui.global::<Stock>();
    go(c, "stock");
    s.invoke_new_bill();
    s.set_vendor_open(true);
    settle();
    typ("metro textiles");
    check(s.get_v_name() == "METRO TEXTILES", &format!("a vendor's name is in capitals as it is typed ({})", s.get_v_name()), f);
    // The vendor's state found by typing part of its name (the user, 2026-11-30): Enter on
    // part of a name only one state has takes it; part many have keeps the choice until ↓ and
    // Enter pick one; a name not on the list changes nothing, a whole name typed chooses it,
    // and an emptied box chooses none.
    let state_of = |name: &str| retail_store::setup::STATES.iter().position(|(_, n)| *n == name).map(|i| i as i32).unwrap_or(-2);
    s.set_v_state(-1);
    go_to("v-state");
    typ("karn");
    key(Key::Return);
    check(s.get_v_state() == state_of("Karnataka"), &format!("Enter on \"karn\" chooses Karnataka ({})", s.get_v_state()), f);
    go_to("v-state");
    typ("pradesh");
    let kept = s.get_v_state();
    key(Key::DownArrow);
    key(Key::DownArrow);
    key(Key::Return);
    check(kept == state_of("Karnataka") && s.get_v_state() == state_of("Arunachal Pradesh"), &format!("\"pradesh\" keeps Karnataka until ↓ ↓ Enter chooses Arunachal Pradesh ({kept}, {})", s.get_v_state()), f);
    go_to("v-state");
    typ("orissa");
    key(Key::Tab);
    check(s.get_v_state() == state_of("Arunachal Pradesh"), &format!("a state not on the list, or part of one (\"or\" is only in Mizoram), keeps the one chosen ({})", s.get_v_state()), f);
    go_to("v-state");
    typ("tamil nadu");
    key(Key::Tab);
    check(s.get_v_state() == state_of("Tamil Nadu"), &format!("a whole name typed in small letters chooses that state ({})", s.get_v_state()), f);
    go_to("v-state");
    key(Key::Backspace);
    check(s.get_v_state() == -1, &format!("an emptied state box chooses no state ({})", s.get_v_state()), f);
    s.set_vendor_open(false);

    // Vendor bill: Enter from their bill number through the dates to the items; ↓ ↑ and Enter
    // pick an item found by name; Enter along the line and, from its last box, back to the items.
    s.set_vendor_index(0);
    go_to("vb-number");
    typ("K-7");
    key(Key::Return);
    key(Key::Return);
    key(Key::Return);
    typ("kurti");
    let found = s.get_results().row_count();
    key(Key::DownArrow);
    key(Key::Return);
    // An item with several sizes asks which: Enter there puts on the size ↑ ↓ are on, and the
    // keyboard goes to its quantity; one size goes on at once and the keyboard stays.
    let asked = s.get_sz_open();
    if asked {
        key(Key::Return);
    }
    check(found >= 1 && s.get_lines().row_count() == 1 && !s.get_sz_open() && s.get_supplier_no() == "K-7", &format!("Enter goes from the bill number past the dates to the items, and ↓ Enter adds the item found ({found} found, sizes asked {asked})"), f);
    if !asked {
        key(Key::DownArrow);
    }
    typ("4");
    key(Key::Return);
    typ("300");
    for _ in 0..4 {
        key(Key::Return);
    }
    key(Key::RightArrow);
    let chosen = s.get_lines().row_data(0).map(|l| l.tag);
    check(chosen == Some(0), &format!("Enter on the selling price goes to the line's tags, and → chooses our tag ({chosen:?})"), f);
    key(Key::Return);
    let line = s.get_lines().row_data(0);
    check(line.as_ref().is_some_and(|l| l.qty == "4" && l.rate == "300"), &format!("↓ goes to the line's quantity and Enter on to the rate ({:?})", line.map(|l| (l.qty, l.rate))), f);
    typ(&m.barcode);
    key(Key::Return);
    let back = s.get_lines().row_count() == 2 || s.get_lines().row_data(0).is_some_and(|l| l.qty == "5");
    check(back, "Enter on the last box of the last line goes back to scanning items", f);
    our_tags(&s);
    s.invoke_review();
    s.invoke_post();
    check(s.get_error().is_empty(), &format!("the vendor bill typed with the keyboard goes into stock ({})", s.get_error()), f);

    // Counter bill: a barcode scanned into the quantity box adds the item; ↓ to the quantity,
    // Enter to the discount, Enter back to the scan box, ↓ ↓ to Cash received, Enter to Finish.
    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_clear();
    b.set_pay_mode(0);
    b.invoke_scan(m.barcode.clone().into());
    b.invoke_set_qty(0, m.barcode.clone().into());
    let qty = |b: &Bill| b.get_rows().row_data(0).map(|r| r.qty.to_string()).unwrap_or_default();
    check(b.get_rows().row_count() == 1 && qty(&b) == "2", &format!("a barcode scanned into the quantity box adds the item ({})", qty(&b)), f);
    go_to("bill-scan");
    key(Key::DownArrow);
    typ("1");
    key(Key::Return);
    check(qty(&b) == "1", &format!("↓ from the scan box goes to the quantity, and Enter keeps it ({})", qty(&b)), f);
    typ("5%");
    key(Key::Return);
    let disc = b.get_rows().row_data(0).map(|r| r.discount.to_string()).unwrap_or_default();
    check(disc == "5%", &format!("Enter on the quantity goes to the discount ({disc})"), f);
    typ("z");
    check(b.get_scan_text() == "z", &format!("Enter on the discount goes back to the scan box ({})", b.get_scan_text()), f);
    key(Key::Escape);
    key(Key::DownArrow);
    key(Key::DownArrow);
    typ("5000");
    check(b.get_cash_given() == "5000", &format!("↓ from the last line goes to Cash received ({})", b.get_cash_given()), f);
    key(Key::Return);
    key(Key::Return);
    // Nobody chosen yet: Finish asks who the bill is for (the user, 2026-12-01).
    let asked = b.get_ask_who() && !b.get_finished();
    b.set_walk_in(true);
    go_to("bill-finish");
    key(Key::Return);
    check(asked && b.get_finished(), &format!("Enter on Cash received, and Enter again, finishes the bill once Walk-in is ticked; before, it asks who the bill is for ({asked})"), f);
    // On a saved bill Enter prints the receipt, and Enter again starts the next bill. Held
    // down it repeats, and a repeat does neither.
    let held = |k: Key| {
        ui.window().dispatch_event(WindowEvent::KeyPressRepeated { text: k.into() });
        settle();
    };
    held(Key::Return);
    let kept = b.get_finished() && !b.get_done_printed();
    key(Key::Return);
    let printed = b.get_finished() && b.get_done_printed();
    held(Key::Return);
    let stayed = b.get_finished();
    key(Key::Return);
    check(kept && printed && stayed && !b.get_finished(), &format!("Enter prints the saved bill once, then starts the next; held down it does neither ({kept}, {printed}, {stayed})"), f);
    check(!b.get_walk_in(), "a new bill starts with nobody chosen", f);

    // Part paid by keyboard alone: cash typed short, Shift+Tab to the tick, Space ticks it and
    // goes to Paid now, Enter to Finish, which asks who pays the rest and takes their mobile.
    b.invoke_scan(m.barcode.clone().into());
    b.set_walk_in(true);
    b.invoke_payment_changed();
    go_to("bill-scan");
    key(Key::DownArrow);
    key(Key::DownArrow);
    typ("70");
    key(Key::Backtab);
    typ(" ");
    let ticked = b.get_part_paid() && b.get_paid_now() == "70" && b.get_cash_given().is_empty();
    check(ticked, &format!("Shift+Tab and Space tick Part paid, keeping the cash typed ({}, {})", b.get_part_paid(), b.get_paid_now()), f);
    typ("5");
    check(b.get_paid_now() == "5", &format!("ticking Part paid goes to Paid now, and typing there replaces the amount ({})", b.get_paid_now()), f);
    b.set_paid_now("70".into());
    b.invoke_payment_changed();
    key(Key::Return);
    key(Key::Return);
    let asked = b.get_ask_who() && !b.get_walk_in() && !b.get_finished();
    let payer = (0..100).map(|i| format!("98765002{i:02}")).find(|p| c.store.borrow().customer_by_phone(p).ok().flatten().is_none()).unwrap_or_default();
    typ(&payer);
    key(Key::Return);
    typ("Selftest Payer");
    key(Key::Return);
    let named = b.get_payer_missing() == 0 && b.get_customer_label() == "Selftest Payer";
    key(Key::F9);
    let owes = c.store.borrow().customer_by_phone(&payer).ok().flatten().map(|x| x.dues).unwrap_or_default();
    check(asked && named && b.get_finished() && owes.0 > 0 && b.get_done_due() == format!("{} left to pay", owes.format_inr()).as_str(), &format!("Finish asks who pays the rest, takes their mobile and name, and F9 saves it ({asked}, {named}, {owes})"), f);
    b.invoke_new_bill();
    // Enter goes through the Split boxes to Finish.
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(3);
    b.invoke_payment_changed();
    go_to("bill-scan");
    key(Key::DownArrow);
    key(Key::DownArrow);
    for amount in ["10", "20", "30"] {
        typ(amount);
        key(Key::Return);
    }
    check(b.get_split_cash() == "10" && b.get_split_upi() == "20" && b.get_split_card() == "30", &format!("Enter goes from box to box of Split ({}, {}, {})", b.get_split_cash(), b.get_split_upi(), b.get_split_card()), f);
    b.invoke_new_bill();
    // On the bill, Collect: Enter goes on from the amount to Save payment, and Esc closes only
    // Collect, not the bill under it.
    let id = c.store.borrow().invoices("", None, None, 1).ok().and_then(|v| v.first().map(|x| x.id)).unwrap_or(0);
    let p = ui.global::<People>();
    go(c, "bills");
    p.invoke_open_bill(id as i32);
    p.invoke_bd_collect();
    settle();
    key(Key::Escape);
    check(!p.get_collect_open() && p.get_bd_open(), "Esc closes Collect and leaves the bill open", f);
    p.invoke_bd_collect();
    settle();
    typ("50");
    check(p.get_collect_amount() == "50", &format!("typing in Collect replaces the amount filled in ({})", p.get_collect_amount()), f);
    p.set_collect_amount(c.store.borrow().bill_still_to_pay(id).map(|x| x.left.to_plain()).unwrap_or_default().into());
    for _ in 0..3 {
        if p.get_collect_open() {
            key(Key::Return);
        }
    }
    check(!p.get_collect_open() && p.get_bd_settled() == "Paid in full", &format!("Enter from the amount saves the payment ({}, {})", p.get_collect_open(), p.get_bd_left()), f);
    // Dues by keyboard alone: ↓ along the list, a name typed and Enter, WhatsApp, the note, and
    // Sent, which Enter reaches from the note.
    let owner = c.actor();
    for (name, phone) in [("Selftest Keys One", "9811133301"), ("Selftest Keys Two", "9811133302")] {
        let made = c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: name.into(), phone: phone.into(), ..Default::default() });
        let _ = made.and_then(|id| c.store.borrow_mut().add_opening_balance(&owner, "customer", id, Paise::from_rupees(100), "khata"));
    }
    let d = ui.global::<crate::Dues>();
    go(c, "dues");
    settle();
    key(Key::DownArrow);
    let second = d.get_at();
    key(Key::UpArrow);
    check(second == 1 && d.get_at() == 0, &format!("↓ and ↑ go along Dues from the start ({second}, {})", d.get_at()), f);
    typ("keys two");
    key(Key::Return);
    check(d.get_search() == "keys two" && d.get_name() == "Selftest Keys Two", &format!("a name typed and Enter opens the customer ({})", d.get_name()), f);
    go_to("dues-whatsapp");
    key(Key::Return);
    check(d.get_opened(), "Enter on Send on WhatsApp opens it", f);
    go_to("dues-note");
    typ("saturday");
    key(Key::Return);
    let waits = d.get_note() == "Saturday" && !d.get_today();
    key(Key::Return);
    check(waits && d.get_today() && d.get_note().is_empty(), &format!("Enter goes from the note to Sent, and Enter again records it ({waits}, {})", d.get_today()), f);
    d.set_search("".into());
    d.invoke_searched();
    // Paid in full while a note is typed: nobody is chosen, and nothing goes on someone else.
    let count = |c: &Shared| c.store.borrow().conn().query_row("SELECT COUNT(*) FROM reminders", [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
    let (before, two) = (count(c), d.get_chosen());
    d.set_note("Promised".into());
    p.invoke_collect(two);
    p.invoke_save_collect();
    settle();
    d.invoke_sent();
    d.invoke_called();
    d.invoke_whatsapp();
    check(d.get_chosen() == 0 && d.get_note().is_empty() && d.get_message().is_empty() && !d.get_opened() && count(c) == before, "a customer who paid everything leaves nobody chosen, and no reminder is recorded", f);
    // Far down a long list, then back from another page: the one chosen is in view, so a click
    // on the top row on screen is not the first customer.
    for i in 0..20 {
        let made = c.store.borrow_mut().save_customer(&owner, None, &retail_store::parties::CustomerInput { name: format!("Selftest Long {i}"), phone: format!("98111335{i:02}"), ..Default::default() });
        let _ = made.and_then(|id| c.store.borrow_mut().add_opening_balance(&owner, "customer", id, Paise::from_rupees(50), "khata"));
    }
    go(c, "dues");
    let last = d.get_rows().row_count() as i32 - 1;
    d.invoke_choose(d.get_rows().row_data(last as usize).map_or(0, |r| r.id));
    settle();
    // A window left open by an earlier check would take the click.
    ui.global::<crate::Products>().set_is_open(false);
    go(c, "home");
    settle();
    go(c, "dues");
    settle();
    let position = slint::LogicalPosition::new(420.0, 175.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: slint::platform::PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: slint::platform::PointerEventButton::Left });
    settle();
    check(last > 15 && d.get_at() > 0 && d.get_at() < last, &format!("back on Dues, the list is where the customer chosen is ({} of {last})", d.get_at()), f);
    go(c, "bills");
    p.invoke_open_bill(id as i32);
    settle();
    // Change customer by keyboard alone: Esc closes only it; Enter goes from the name to the
    // mobile to Save and print again; a new mobile asks for the name, one a customer has is them.
    let w = ui.global::<crate::Whose>();
    let whose = || c.store.borrow().invoice(id).map(|d| (d.customer_name, d.customer_phone)).unwrap_or_default();
    let unused = |from: i32| (from..from + 100).map(|i| format!("98765003{i:02}")).find(|p| c.store.borrow().customer_by_phone(p).ok().flatten().is_none()).unwrap_or_default();
    let open = || {
        p.invoke_bd_change_customer();
        settle();
    };
    let enter_until_saved = || {
        for _ in 0..3 {
            if w.get_open() {
                key(Key::Return);
            }
        }
    };
    open();
    key(Key::Escape);
    check(!w.get_open() && p.get_bd_open(), "Esc closes Change customer and leaves the bill open", f);
    let (fixed, new) = (unused(0), unused(50));
    open();
    typ("selftest paying");
    key(Key::Return);
    typ(&fixed);
    let waiting = waiting_to_print();
    enter_until_saved();
    check(!w.get_open() && whose() == ("Selftest Paying".to_string(), fixed.clone()) && waiting_to_print() != waiting, &format!("Enter goes from the name to the mobile, then saves and prints ({:?}, {})", whose(), w.get_error()), f);
    open();
    w.set_choice(1);
    settle();
    typ(&new);
    key(Key::Return);
    typ("selftest right");
    enter_until_saved();
    check(!w.get_open() && whose() == ("Selftest Right".to_string(), new.clone()), &format!("a new mobile, Enter, their name, and Enter saves ({:?}, {})", whose(), w.get_error()), f);
    open();
    w.set_choice(1);
    settle();
    typ(&fixed);
    enter_until_saved();
    check(!w.get_open() && whose().0 == "Selftest Paying", &format!("a customer's whole mobile and Enter gives it to them ({:?}, {})", whose(), w.get_error()), f);
    p.set_bd_open(false);
    go(c, "bill");
    settle();

    // The customer leads the bill (the user, 2026-12-01): F4 goes to the customer's mobile; a
    // whole mobile no customer has offers their name there, and Enter there adds them; part of
    // a known mobile lists them, and Enter on the whole one puts them on the bill.
    go_to("bill-scan");
    key(Key::F4);
    let fresh = (0..100).map(|i| format!("98765001{i:02}")).find(|p| c.store.borrow().customer_by_phone(p).ok().flatten().is_none()).unwrap_or_default();
    typ(&fresh);
    let offered = b.get_cust_new();
    key(Key::Return);
    typ("Kiran Kumar");
    key(Key::Return);
    let named = b.get_has_customer() && b.get_customer_label() == "Kiran Kumar" && b.get_cust_search().is_empty();
    b.invoke_customer_walkin();
    settle();
    let known = c.store.borrow().customers("").unwrap_or_default().into_iter().find(|x| x.phone.len() == 10);
    let mut listed = false;
    let mut known_ok = false;
    if let Some(k) = known {
        key(Key::F4);
        typ(&k.phone[..6]);
        listed = (0..b.get_cust_matches().row_count()).filter_map(|i| b.get_cust_matches().row_data(i)).any(|m| m.value.contains(&k.phone));
        typ(&k.phone[6..]);
        key(Key::Return);
        known_ok = b.get_has_customer() && b.get_customer_label() == k.name.as_str();
        b.invoke_customer_walkin();
        settle();
    }
    check(offered && named && listed && known_ok && !b.get_has_customer(), &format!("the customer's mobile finds them, or adds a new one with their name ({offered}, {named}, {listed}, {known_ok})"), f);
    // A customer taken from the list (↓ and Enter, or a click: the same pick) goes on the bill,
    // so Finish and Print with QR stop asking who it is for (the shop, 2026-12-03).
    let known = c.store.borrow().customers("").unwrap_or_default().into_iter().find(|x| x.phone.len() == 10);
    let mut picked = String::new();
    if let Some(k) = known {
        key(Key::F4);
        typ(&k.phone[..6]);
        let first = b.get_cust_matches().row_data(0).map(|m| m.value.to_string()).unwrap_or_default();
        key(Key::DownArrow);
        key(Key::Return);
        settle();
        let label = b.get_customer_label().to_string();
        picked = if b.get_has_customer() && first.starts_with(&format!("{label} · ")) && b.get_cust_search().is_empty() { label } else { format!("not on the bill; the box says {:?}", b.get_cust_search().to_string()) };
        b.invoke_customer_walkin();
        settle();
    }
    check(!picked.is_empty() && !picked.starts_with("not on"), &format!("a customer picked from the list goes on the bill ({picked})"), f);
    // A tag scanned while the keyboard was in the customer's box goes on the bill as an item.
    let lines = b.get_rows().row_count();
    key(Key::F4);
    typ(&m.barcode);
    key(Key::Return);
    check(b.get_rows().row_count() == lines + 1 && b.get_cust_search().is_empty() && !b.get_has_customer(), &format!("a tag scanned into the customer's box goes on the bill ({lines} lines before, {} after)", b.get_rows().row_count()), f);
    b.invoke_clear();

    // Add product: capitals as typed (brand in proper case; model and colours in capitals),
    // and Enter on part of an item only one value has takes it and goes on to the sub-item.
    go(c, "product-new");
    let p = ui.global::<Products>();
    go_to("p-brand");
    typ("peter england");
    check(p.get_brand() == "Peter England", &format!("a brand takes capital first letters as it is typed ({})", p.get_brand()), f);
    go_to("p-model");
    typ("rn 8820");
    check(p.get_model() == "RN 8820", &format!("a model is in capitals as it is typed ({})", p.get_model()), f);
    go_to("p-colours");
    typ("navy");
    check(p.get_colour_text() == "NAVY", &format!("a colour is in capitals as it is typed ({})", p.get_colour_text()), f);
    go_to("p-item");
    typ("jack");
    key(Key::Return);
    typ("x");
    check(p.get_item() == "Jacket" && p.get_sub_item() == "X", &format!("Enter takes the one item that matches and goes on to the sub-item ({} / {})", p.get_item(), p.get_sub_item()), f);
    p.invoke_cancel();

    // Every screen (the user's dad, 2026-12-10): Enter goes on to the next box, also where the
    // screen names none, then to the blue main button past Cancel, and Enter there presses it;
    // every box writes a capital at the start of each word as it is typed.
    go(c, "customers");
    let pe = ui.global::<People>();
    for set in [People::set_c_name, People::set_c_phone, People::set_c_gstin, People::set_c_address] {
        set(&pe, "".into());
    }
    pe.set_customer_open(true);
    settle();
    let phone = (0..100).map(|i| format!("98765002{i:02}")).find(|p| c.store.borrow().customer_by_phone(p).ok().flatten().is_none()).unwrap_or_default();
    typ("lakshmi devi");
    let named = pe.get_c_name().to_string();
    key(Key::Return);
    typ(&phone);
    key(Key::Return);
    typ("29aaaaa0000a1zy");
    key(Key::Return);
    typ("2nd cross, MG road");
    let address = pe.get_c_address().to_string();
    key(Key::Return);
    key(Key::Return);
    settle();
    let saved = c.store.borrow().customer_by_phone(&phone).ok().flatten();
    check(
        named == "Lakshmi Devi" && address == "2nd Cross, MG Road" && saved.as_ref().is_some_and(|k| k.name == "Lakshmi Devi" && k.gstin == "29AAAAA0000A1ZY" && k.address == "2nd Cross, MG Road") && !pe.get_customer_open(),
        &format!("Add customer by Enter alone: name, mobile, GSTIN, address, then Save customer ({named:?}, {address:?}, saved {:?}, error {:?})", saved.map(|k| (k.name, k.gstin, k.address)), pe.get_dialog_error()),
        f,
    );
    // A search box keeps what is typed as it is, and Enter stays in it.
    pe.set_cust_search("".into());
    go_to("cust-search");
    typ("lakshmi");
    key(Key::Return);
    typ(" d");
    check(pe.get_cust_search() == "lakshmi d", &format!("a search box keeps small letters, and Enter stays in it ({})", pe.get_cust_search()), f);
    pe.set_cust_search("".into());
}

fn gst_composition(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: GST Composition from the start");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    go(c, "settings");
    crate::admin::refresh_settings(c);
    check(a.get_gs_current() == 0, "Settings shows the shop on Regular", f);
    a.set_gs_choice(1);
    a.invoke_gs_ask();
    check(a.get_gs_open() && a.get_gs_text().contains("bills of supply") && a.get_gs_text().contains("always under it"), "Change the scheme asks first and says what happens to bills already made", f);
    a.invoke_gs_apply();
    let store = c.store.borrow();
    check(store.company().map(|x| x.scheme).ok() == Some(retail_domain::gst::GstScheme::Composition), &format!("the shop is on Composition ({})", a.get_s_message()), f);
    let cleared = [acct::OUTPUT_CGST, acct::OUTPUT_SGST, acct::OUTPUT_IGST, acct::INPUT_CGST, acct::INPUT_SGST, acct::INPUT_IGST].iter().all(|code| store.account_balance(code).map(|b| b.is_zero()).unwrap_or(false));
    check(cleared, "no GST is left owed or claimable", f);
    check(store.books_balance().unwrap_or(false), "the books still balance", f);
    let (stock, inv) = store.stock_reconciles().unwrap_or_default();
    check(stock == inv, "stock still equals the books", f);
    let taxed: i64 = store.conn().query_row("SELECT COUNT(*) FROM sales_invoices WHERE status = 'final' AND cancelled_at IS NULL AND (cgst + sgst + igst) > 0", [], |r| r.get(0)).unwrap_or(-1);
    check(taxed == 0, &format!("no bill carries GST ({taxed})"), f);
    drop(store);

    // A new bill shows no CGST or SGST before its first item either (the user, 2026-11-30).
    let st = c.bill_state.borrow().clone();
    if let Some(st) = st {
        let kept = std::mem::take(&mut st.borrow_mut().cart);
        go(c, "bill");
        ui.global::<crate::Bill>().set_charges_gst(true);
        crate::bill::refresh(c, &st);
        check(!ui.global::<crate::Bill>().get_charges_gst(), "an empty bill under Composition shows no CGST or SGST", f);
        st.borrow_mut().cart = kept;
        crate::bill::refresh(c, &st);
    } else {
        check(false, "the bill screen is set up for the Composition check", f);
    }

    // Reports → GST opens Composition tax (CMP-08) for the quarter, not the monthly files.
    go(c, "reports");
    a.invoke_gx_show();
    check(a.get_cmp_open() && !a.get_gx_open(), "GST return files opens Composition tax under Composition", f);
    a.set_cmp_quarter(0);
    a.invoke_cmp_changed();
    let labels = a.get_cmp_labels();
    let values = a.get_cmp_values();
    let turnover = (0..labels.row_count()).position(|i| labels.row_data(i).is_some_and(|l| l == "Turnover for CMP-08")).and_then(|i| values.row_data(i)).unwrap_or_default();
    check(!turnover.is_empty() && turnover != "₹0.00", &format!("this quarter's turnover is worked out ({turnover})"), f);
    check(!a.get_cmp_can_pay() && a.get_cmp_status().contains("still running"), "a quarter still running cannot be paid yet", f);
    a.set_cmp_open(false);
}

/// Return reasons and held items (Returns PRD §10–§11): a manufacturing defect suggests
/// "Damaged or defective" and the vendor's quality, says it stays out of sale, and holds the
/// piece; the owner puts it back as seconds, which needs a note and writes down the rest.
fn held_returns(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: return reasons and held items");
    let ui = c.ui();
    let b = ui.global::<Bill>();
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let before = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    let Some(inv) = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next() else { return check(false, "the bill to return was made", f) };
    go(c, "returns");
    let r = ui.global::<Returns>();
    r.invoke_choose(inv.id as i32);
    let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
    r.invoke_set_qty(line, "1".into());
    check(r.get_dest_sale() && r.get_dest_text() == "This goes back on sale.", "a new item with tags goes back on sale", f);
    let defect = retail_store::returns::REASONS.iter().position(|x| *x == "Manufacturing defect").unwrap_or(0) as i32;
    r.set_reason(defect);
    r.invoke_reason_changed();
    check(
        retail_store::returns::CONDITIONS.get(r.get_condition() as usize).is_some_and(|c| c.0 == "Damaged or defective")
            && retail_store::returns::RESPONSIBILITY.get(r.get_responsibility() as usize) == Some(&"Maker or vendor quality")
            && !r.get_dest_sale()
            && r.get_dest_text().contains("Damaged"),
        "a manufacturing defect suggests damaged, the vendor's quality, and out of sale",
        f,
    );
    r.set_settle(0);
    r.invoke_submit();
    let held = r.get_held();
    let row = (0..held.row_count()).filter_map(|i| held.row_data(i)).find(|h| h.title.contains("urti") && h.tag == "Damaged");
    check(row.is_some() && c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(before), "the returned piece is held as damaged, not on sale", f);
    let Some(row) = row else { return };
    crate::returns::open_held(c, row.id as i64);
    check(r.get_hd_open() && r.get_hd_sub().contains("Manufacturing defect") && r.get_hd_options().row_data(0).is_some_and(|o| o == "Back on sale"), "Decide… shows why it came back and the choices", f);
    r.set_hd_option(1);
    r.invoke_hd_changed();
    r.set_hd_worth("100".into());
    r.invoke_hd_changed();
    r.invoke_hd_save();
    check(r.get_hd_error().starts_with("Say what is wrong"), "seconds need a note", f);
    r.set_hd_note("Loose thread at the hem".into());
    r.invoke_hd_changed();
    check(r.get_hd_preview().contains("written down as a stock loss"), "the dialog says how much is written down", f);
    r.invoke_hd_save();
    check(
        !r.get_hd_open() && c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(before + Qty::ONE) && c.store.borrow().held_items().map(|h| h.is_empty()).unwrap_or(false),
        "the piece goes back on sale as seconds",
        f,
    );

    // A vendor claim (Returns PRD §11.2): another defective piece is claimed from the
    // vendor bill it came on, waits with no money moving, and the vendor takes it back.
    eprintln!("selftest: vendor claim");
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let Some(inv) = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next() else { return };
    go(c, "returns");
    r.invoke_choose(inv.id as i32);
    let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
    r.invoke_set_qty(line, "1".into());
    r.set_reason(defect);
    r.invoke_reason_changed();
    r.set_settle(0);
    r.invoke_submit();
    let Some(held) = c.store.borrow().held_items().ok().and_then(|h| h.into_iter().next()) else { return check(false, "the second defective piece is held", f) };
    crate::returns::open_held(c, held.id);
    let claim = (0..r.get_hd_options().row_count()).find(|i| r.get_hd_options().row_data(*i).is_some_and(|o| o == "Claim from the vendor")).unwrap_or(0);
    r.set_hd_option(claim as i32);
    r.invoke_hd_changed();
    check(r.get_hd_claim() && r.get_hd_sources().row_data(0).is_some_and(|s| s.starts_with("METRO · bill M-") && s.ends_with(" at ₹520.00")), &format!("a claim offers the vendor bill the item came on ({:?})", r.get_hd_sources().row_data(0)), f);
    r.invoke_hd_save();
    check(r.get_hd_error().starts_with("Say what is wrong"), "a claim needs what is wrong", f);
    r.set_hd_note("Seam opens at the side".into());
    r.invoke_hd_changed();
    check(r.get_hd_preview().contains("wait for METRO's answer"), "the dialog says the piece waits for the vendor", f);
    let held_value = c.store.borrow().account_balance(acct::STOCK_HELD).unwrap_or_default();
    r.invoke_hd_save();
    let claims = r.get_claims();
    check(!r.get_hd_open() && claims.row_count() == 1 && c.store.borrow().account_balance(acct::STOCK_HELD).unwrap_or_default() == held_value, "the claim waits for the vendor with no money moved", f);
    let Some(row) = claims.row_data(0) else { return };
    crate::returns::open_claim(c, row.id as i64);
    check(r.get_cd_open() && r.get_cd_rate() == "520" && r.get_cd_preview().starts_with("A debit note for about ₹546.00"), "Vendor answered… starts from the bill's rate and says the debit note", f);
    r.set_cd_settle(1);
    r.invoke_cd_changed();
    r.invoke_cd_save();
    check(
        !r.get_cd_open() && r.get_claims().row_count() == 0 && c.store.borrow().vendor_claims(false).ok().and_then(|v| v.into_iter().next()).is_some_and(|v| v.status == "debit_note" && v.debit_note.starts_with("DN/")),
        "the vendor takes it back on a debit note",
        f,
    );
}

/// After the return window a return is a defect or service claim (Returns PRD §5.3), here
/// refunded by card; and with the owner's choice in Settings, an item with no bill found is
/// exchanged at the lowest price it sold for in 90 days, for goods only (§6.3).
fn late_and_no_bill(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: defect claim after the window, and no-bill exchange");
    let ui = c.ui();
    let b = ui.global::<Bill>();
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let Some(inv) = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next() else { return };
    let _ = c.store.borrow().conn().execute("UPDATE sales_invoices SET return_by = '2000-01-01', exchange_by = '2000-01-01' WHERE id = ?1", [inv.id]);
    go(c, "returns");
    let r = ui.global::<Returns>();
    r.invoke_choose(inv.id as i32);
    let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
    r.invoke_set_qty(line, "1".into());
    r.set_settle(0);
    r.set_refund_mode(2);
    r.invoke_submit();
    check(r.get_lc_open() && r.get_lc_message().starts_with("The return period ended on ") && r.get_lc_message().contains("defect or service claim"), "after the window, the return becomes a defect or service claim", f);
    r.invoke_lc_submit();
    check(r.get_lc_error().starts_with("Say what was found"), "a claim needs what was found", f);
    r.set_lc_kind(0);
    r.set_lc_found("Seam opened on the first wash".into());
    r.invoke_lc_submit();
    check(!r.get_lc_open() && r.get_done().contains("by Card") && r.get_done().ends_with("Recorded as a manufacturing defect claim."), "the claim is taken back and refunded by card", f);

    // Returns without a bill: chosen in Settings, offered when a scanned item has no bill.
    let a = ui.global::<crate::Admin>();
    go(c, "settings");
    check(a.get_nb_policy() == 0, "returns without a bill start as not accepted", f);
    a.set_nb_policy(1);
    a.invoke_save_nb_policy();
    check(c.store.borrow().no_bill_policy().ok() == Some(retail_store::nobill::NoBillPolicy::ExchangeOnly), "the owner allows exchanges without a bill", f);
    let Some(l) = c.store.borrow().search_variants("kurti", 10).unwrap_or_default().into_iter().find(|v| v.size == "L") else { return check(false, "the L kurti is there", f) };
    {
        // Sold six weeks ago: no bill in the exchange window, but a price within 90 days.
        let owner = c.actor();
        let _ = c.store.borrow_mut().post_opening_stock(&owner, l.variant_id, Qty::units(2), Paise::from_rupees(520));
        let cart = retail_store::sales::Cart {
            lines: vec![retail_store::sales::CartLine { variant_id: Some(l.variant_id), description: l.display_name(), hsn: l.hsn.clone(), is_service: false, unit_price: l.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: Some(500) }],
            ..Default::default()
        };
        let total = c.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
        let co = retail_store::sales::Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(retail_domain::accounting::PaymentMode::Cash, total)], client_key: retail_store::sales::new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
        let sale = c.store.borrow_mut().finalize_sale(&owner, &cart, &co);
        if let Ok(sale) = sale {
            let _ = c.store.borrow().conn().execute("UPDATE sales_invoices SET date = date('now', '-42 days') WHERE id = ?1", [sale.invoice_id]);
        }
    }
    go(c, "returns");
    r.set_find(l.barcode.clone().into());
    r.invoke_find_changed(l.barcode.clone().into());
    check(r.get_nb_allowed() && r.get_matches().row_count() == 0, "a scanned item with no bill offers an exchange without a bill", f);
    r.invoke_nb_start();
    check(r.get_nb_open() && r.get_nb_price().contains("the lowest it sold for in the last 90 days"), "the dialog says the credit and where it comes from", f);
    r.invoke_nb_save();
    check(r.get_nb_error().starts_with("Say why"), "an exchange without a bill needs why", f);
    r.set_nb_why("Regular customer, lost the bill".into());
    r.invoke_nb_save();
    let nb_row = b.get_exchanges().row_data(0);
    check(!r.get_nb_open() && r.get_done().starts_with("Returned without a bill: NB/") && nb_row.as_ref().is_some_and(|x| x.from.contains("NB/")), "the item comes back as credit for a new bill", f);
    // Taken off the bill, the credit is saved and waits on Returns & exchanges.
    if let Some(x) = nb_row {
        b.invoke_remove_credit(x.id);
    }
    crate::ctx::go(c, "returns");
    check(b.get_exchanges().row_count() == 0 && r.get_credits().row_count() == 1, "a credit taken off the bill waits on Returns, never lost", f);
    r.invoke_credit_use(r.get_credits().row_data(0).map(|x| x.id).unwrap_or(0));
    check(b.get_exchanges().row_count() == 1, "Use on new bill puts it back on the bill", f);
    if let Some(x) = b.get_exchanges().row_data(0) {
        b.invoke_remove_credit(x.id);
    }
    a.set_nb_policy(0);
    a.invoke_save_nb_policy();
}

/// Exchange credit shown on the new bill and saved, undoing an exchange, and the owner
/// editing a bill that keeps its number (the owner, 2026-11-26).
fn exchange_and_edit(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: exchange on the new bill, undo, and edit a bill");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let b = ui.global::<Bill>();
    let r = ui.global::<Returns>();
    let sell = |b: &Bill| {
        go(c, "bill");
        b.invoke_scan(m.barcode.clone().into());
        b.set_pay_mode(0);
        b.set_cash_given("".into());
        b.invoke_payment_changed();
        b.invoke_finish();
        b.invoke_new_bill();
        c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next()
    };
    let Some(inv) = sell(&b) else { return f.push("no bill to exchange".into()) };
    go(c, "returns");
    r.invoke_choose(inv.id as i32);
    let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
    r.invoke_set_qty(line, "1".into());
    r.set_settle(1);
    r.invoke_submit();
    check(r.get_done().contains("credit is ready for the new bill") && r.get_done_credit() > 0, "an exchange saves its credit", f);
    let row = b.get_exchanges().row_data(0);
    check(row.as_ref().is_some_and(|x| x.from.contains(&inv.number) && x.can_undo && !x.items.is_empty()), "the new bill shows what came back and from which bill", f);

    // The same item again: the credit pays for it, shown on the bill.
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    check(b.get_credit_applied().starts_with('−') && b.get_total() == "₹0" && b.get_new_items_total() != "₹0", "the bill shows its total, the exchange credit, and nothing to pay", f);
    b.invoke_set_discount(0, "10%".into());
    check(!b.get_can_finish() && b.get_message().contains("no hand discount"), "an exchange bill takes no hand discount", f);
    b.invoke_set_discount(0, "".into());

    // Not wanted after all: undone, the item is the customer's again.
    let undo_id = row.map(|x| x.id).unwrap_or(0);
    b.invoke_undo_exchange(undo_id);
    check(
        b.get_exchanges().row_count() == 0 && !c.store.borrow().open_credits(None).unwrap_or_default().iter().any(|x| x.id == undo_id as i64) && c.store.borrow().books_balance().unwrap_or(false),
        "an unused exchange can be undone",
        f,
    );
    b.invoke_new_bill();

    // The owner edits a bill: one more piece, the same number, only the difference paid.
    let Some(inv) = sell(&b) else { return };
    let p = ui.global::<crate::People>();
    p.invoke_open_bill(inv.id as i32);
    check(p.get_bd_can_edit(), "the owner can edit a bill", f);
    p.invoke_edit_bill();
    check(app.get_page() == "bill" && b.get_editing().contains(&inv.number), "Edit bill opens it on New bill", f);
    b.invoke_scan(m.barcode.clone().into());
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    check(b.get_paid_before().starts_with('−') && b.get_total() == crate::fmt::money_short(inv.total), "only the difference is to pay", f);
    b.invoke_finish();
    let now = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next();
    check(
        now.as_ref().is_some_and(|n| n.number == inv.number && n.total == inv.total + inv.total)
            && c.store.borrow().invoices("", None, None, 50).unwrap_or_default().iter().filter(|x| x.number.starts_with(&inv.number)).count() == 1
            && c.store.borrow().books_balance().unwrap_or(false),
        "the edited bill keeps its number and the old version is kept apart",
        f,
    );
    let printed = now.as_ref().and_then(|n| crate::print::invoice_data(&c.store.borrow(), n.id, "80", false).ok());
    check(printed.is_some_and(|d| d.payments.iter().any(|p| p.starts_with("Paid earlier by Cash"))), "the edited bill prints what was paid before", f);
    b.invoke_new_bill();
    if let Some(n) = now {
        change_customer_checks(c, n.id, f);
    }

    // Returns & exchanges lists what was done before, and a row opens the bill it came from;
    // that bill shows Edit bill greyed out with one reason (the user, 2026-11-27).
    go(c, "returns");
    let r = ui.global::<crate::Returns>();
    r.set_done_range(3);
    r.invoke_done_changed();
    let first = (0..r.get_done_list().row_count()).filter_map(|i| r.get_done_list().row_data(i)).find(|x| x.id > 0 && x.kind != "danger");
    check(first.is_some() && r.get_done_total().contains("came back"), "Returns & exchanges lists the returns and exchanges done", f);
    if let Some(row) = first {
        r.invoke_done_open(row.id);
        check(app.get_page() == "bills" && p.get_bd_open() && p.get_bd_id() == row.id, "a return opens the bill it came from", f);
        check(!p.get_bd_can_edit() && p.get_bd_edit_blocked().is_empty() && !p.get_bd_blocked().is_empty(), "a returned bill says once why it is not edited", f);
        p.set_bd_open(false);
    }

    // From a bill straight to Returns with it chosen (the user, 2026-11-27: easier to use).
    go(c, "bills");
    // The edited bill as it stands now (its old version is kept apart).
    let current = c.store.borrow().invoices("", None, None, 50).unwrap_or_default().into_iter().find(|x| x.number == inv.number).map_or(inv.id, |x| x.id);
    p.invoke_open_bill(current as i32);
    check(p.get_bd_can_return(), "a bill with items that can come back offers Return or exchange", f);
    p.invoke_return_bill();
    check(app.get_page() == "returns" && !p.get_bd_open() && r.get_has_bill() && r.get_bill_title().starts_with(inv.number.as_str()), "Return or exchange opens Returns with the bill chosen", f);
    r.invoke_clear();
}

/// Reports → Sales → Returns → Show (Returns PRD §16): each insight opens with its own
/// title, file name, and rows; Held now is as of today.
fn returns_reports(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: returns reports");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(0);
    a.set_r_sales(crate::admin::S_RETURNS);
    a.set_period(crate::admin::P_YEAR);
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> {
        let r = a.get_r_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    let mut wrong = Vec::new();
    for (i, file, has) in [
        (1, "returns-by-reason-", "Manufacturing defect"),
        (2, "returns-by-item-", "Biba Kurti COTTON"),
        (3, "vendor-claims-", "Took back, DN/"),
        (4, "held-items-", ""),
        (5, "refunds-and-credits-", "Refund to the card"),
        (6, "returns-outside-the-usual-rules-", "Claim after the return window"),
    ] {
        a.set_r_ret(i);
        a.invoke_report_changed();
        let name = crate::admin::report_file_name(c);
        let found = has.is_empty() || rows(&a).iter().any(|r| r.title.contains(has) || r.b.contains(has));
        if !name.starts_with(file) || !found || a.get_r_summary().is_empty() {
            wrong.push(format!("{i}: {name} {}", a.get_r_summary()));
        }
    }
    check(wrong.is_empty(), &format!("the six returns reports open with their rows and file names{}", if wrong.is_empty() { String::new() } else { format!(" ({})", wrong.join("; ")) }), f);
    a.set_r_ret(4);
    a.invoke_report_changed();
    check(crate::admin::report_file_name(c).ends_with(&format!("{}.csv", retail_store::clock::fmt_date(retail_store::clock::today()))), "held items are as of today", f);
    a.set_r_ret(0);
    a.set_r_sales(0);
}

/// Outcome records (PRD §24): Discount Watch → How they turned out lists each discounted
/// line with what was known then, and What should I order? → Earlier orders lists the
/// draft made from its suggestions.
fn outcome_records(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: outcome records");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(1);
    a.set_r_group(0);
    a.set_period(crate::admin::P_YEAR);
    a.set_r_outcomes(true);
    a.invoke_report_changed();
    let rows: Vec<crate::ListRow> = (0..a.get_r_rows().row_count()).filter_map(|i| a.get_r_rows().row_data(i)).collect();
    check(
        crate::admin::report_file_name(c).starts_with("discount-outcomes-")
            && a.get_r_summary().starts_with("How discounts turned out ")
            && rows.iter().any(|r| r.tag == "Below safe price" && r.sub.contains("approved by Owner") && r.sub.contains("sold in 30 days"))
            && rows.iter().any(|r| r.tag.is_empty() && r.sub.contains("safe price ₹")),
        "How they turned out lists each discount with what was known then",
        f,
    );
    a.set_r_outcomes(false);
    go(c, "reorder");
    let r = ui.global::<crate::Reorder>();
    r.set_view(1);
    r.invoke_changed();
    let earlier = r.get_earlier();
    check(earlier.row_count() >= 1 && earlier.row_data(0).is_some_and(|e| e.sub.contains("suggested ") && e.sub.contains("still a draft")), "Earlier orders shows the draft made from the suggestions", f);
    r.set_view(0);
}

/// Scheduled sales (Promotion PRD §5.1, §13–§15): the owner plans 10% off everything,
/// checks it, and approves it; the counter applies it and names it on the line; the bill
/// keeps the sale; pausing stops it and ending it leaves past bills as they were.
fn scheduled_sale(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: scheduled sale");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "settings");
    p.invoke_plan();
    p.set_name("Festival sale".into());
    p.set_off_value("10".into());
    p.set_scope_kind(0);
    p.invoke_scope_changed();
    check(p.get_open() && p.get_check().starts_with("In the sale now: "), "the sale is checked against stock and the safe price before approval", f);
    p.invoke_approve();
    let rows = p.get_rows();
    check(!p.get_open() && rows.row_count() == 1 && rows.row_data(0).is_some_and(|r| r.state == "On now" && r.sub.starts_with("10% off everything")), "the owner approves the sale and it is on now", f);
    let Some(sale) = rows.row_data(0) else { return };
    let b = ui.global::<Bill>();
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    let note = b.get_rows().row_data(0).map(|r| r.note.to_string()).unwrap_or_default();
    check(note == "Festival sale: 10% off" && b.get_rows().row_data(0).is_some_and(|r| r.sale && !r.warn), &format!("the counter applies the sale and says so ({note})"), f);
    b.set_pay_mode(0);
    b.set_cash_given("".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    b.invoke_new_bill();
    let inv = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next();
    let doc = inv.and_then(|i| c.store.borrow().invoice(i.id).ok());
    check(doc.is_some_and(|d| d.lines[0].description.ends_with("(Festival sale)") && d.lines[0].discount > Paise::ZERO), "the bill names the sale on the line", f);
    go(c, "settings");
    p.invoke_pause(sale.id, true);
    let off = c.store.borrow().sales_on_bill(&retail_store::sales::Cart {
        lines: vec![retail_store::sales::CartLine { variant_id: Some(m.variant_id), description: m.display_name(), hsn: m.hsn.clone(), is_service: false, unit_price: m.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    });
    check(off.is_ok_and(|v| v[0].applied.is_none()) && p.get_rows().row_data(0).is_some_and(|r| r.state == "Paused"), "a paused sale stops at the counter", f);
    p.invoke_end(sale.id);
    check(p.get_rows().row_data(0).is_some_and(|r| r.state == "Over" && r.results.starts_with("1 piece on 1 bill")), "an ended sale keeps its results", f);
}

/// Clearing old stock (Promotion PRD §5.7, §11.1–§11.2): from Slow stock the owner plans a
/// clearance sale on the silk dupatta nobody bought (20% keeps it above its safe price),
/// with its review day today; the counter gives its share; Home asks for the review, Keep it
/// stops asking, and Change… goes deeper as a new version.
fn clearance_sale(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: clearance sale");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let p = ui.global::<crate::Promo>();
    go(c, "reports");
    a.set_report(4);
    a.set_r_stock(3);
    a.set_r_slow(1);
    a.set_r_stock_cut(crate::admin::CUT_VARIANT);
    crate::admin::show_all(&a);
    a.invoke_report_changed();
    p.invoke_plan_clearance();
    let rows = p.get_clear_rows();
    let dupatta = (0..rows.row_count()).find(|i| rows.row_data(*i).is_some_and(|r| r.title == "Dupatta SILK"));
    let row = dupatta.and_then(|i| rows.row_data(i));
    check(
        p.get_open() && p.get_clearing() && p.get_name() == "Clearance sale" && row.as_ref().is_some_and(|r| r.ticked && !r.held && r.off == "20% off, ₹1,160.00 each" && r.sub.contains("never sold")),
        &format!("Plan a clearance sale lists the slow dupatta at 20% off, above its safe price ({:?})", row.map(|r| r.off)),
        f,
    );
    check(p.get_check().starts_with("In the sale now: "), "the clearance sale is checked against stock before approval", f);
    // Unticking every item leaves nothing to approve; ticking them again brings them back.
    let all = rows.row_count();
    for i in 0..all {
        if rows.row_data(i).is_some_and(|r| r.ticked) {
            p.invoke_toggle_item(i as i32);
        }
    }
    check(p.get_check().starts_with("Nothing is ticked"), "with nothing ticked the dialog says so", f);
    for i in 0..all {
        if p.get_clear_rows().row_data(i).is_some_and(|r| !r.ticked && !r.held) {
            p.invoke_toggle_item(i as i32);
        }
    }
    p.set_review(retail_store::clock::display_date(retail_store::clock::today()).into());
    // Deeper from a week on (Promotion PRD §11.2), and stop reordering these items (§5.7).
    let week = retail_store::clock::today() + time::Duration::days(7);
    p.set_step_on(retail_store::clock::display_date(week).into());
    p.set_step_most("40".into());
    p.set_stop_reorder(true);
    p.invoke_changed();
    check(p.get_check().contains(&format!("From {}: ", retail_store::clock::display_date(week))) && p.get_check().contains("deeper, up to 40%"), &format!("the check says what goes deeper a week on ({})", p.get_check()), f);
    p.invoke_approve();
    let sale = c.store.borrow().sale_campaigns().unwrap_or_default().into_iter().find(|s| s.terms.name == "Clearance sale" && s.state == retail_store::campaigns::SaleState::Live);
    check(!p.get_open() && sale.as_ref().is_some_and(|s| matches!(&s.terms.scope, retail_store::campaigns::SaleScope::Items(v) if !v.is_empty())), "the owner approves the clearance sale from Reports", f);
    let Some(sale) = sale else { return };
    let dupatta_pid = c.store.borrow().search_variants("silk dupatta", 1).ok().and_then(|v| v.into_iter().next()).map(|v| v.product_id).unwrap_or_default();
    check(
        sale.words.contains("then up to 40% from") && c.store.borrow().stops_reorder(dupatta_pid).unwrap_or(false),
        &format!("the sale goes deeper on its day and the dupatta is no longer reordered ({})", sale.words),
        f,
    );
    let vid = c.store.borrow().search_variants("silk dupatta", 1).ok().and_then(|v| v.into_iter().next());
    if let Some(v) = vid {
        let cart = retail_store::sales::Cart {
            lines: vec![retail_store::sales::CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None }],
            ..Default::default()
        };
        let note = c.store.borrow().sales_on_bill(&cart).map(|n| n[0].note.clone()).unwrap_or_default();
        check(note == "Clearance sale: 20% off", &format!("the counter gives the dupatta its share ({note})"), f);
    }
    go(c, "home");
    let work = ui.global::<crate::Home>().get_work();
    check((0..work.row_count()).filter_map(|i| work.row_data(i)).any(|w| w.target == "sales" && w.title == "Time to review the Clearance sale" && w.detail.starts_with("Old stock: 0 of ")), "Home asks for the review on its day", f);
    ui.global::<crate::Home>().invoke_open("sales".into());
    let row = |p: &crate::Promo| (0..p.get_rows().row_count()).filter_map(|i| p.get_rows().row_data(i)).find(|r| r.id as i64 == sale.id);
    check(ui.global::<crate::App>().get_page() == "offers" && row(&p).is_some_and(|r| r.review && r.state == "Time to review" && r.results.contains("Old stock: ")), "the reminder opens the sale, waiting for review", f);
    p.invoke_keep(sale.id as i32);
    check(row(&p).is_some_and(|r| !r.review && r.state == "On now"), "Keep it stops asking", f);
    p.invoke_change(sale.id as i32);
    p.set_most("30".into());
    p.invoke_most_changed();
    let deeper = (0..p.get_clear_rows().row_count()).filter_map(|i| p.get_clear_rows().row_data(i)).find(|r| r.title == "Dupatta SILK");
    check(p.get_open() && p.get_change_id() as i64 == sale.id && deeper.is_some_and(|r| r.off == "30% off, ₹1,015.00 each"), "Change… suggests the dupatta again at the new most", f);
    p.invoke_approve();
    let after = c.store.borrow().sale_campaign(sale.id).ok();
    check(!p.get_open() && after.is_some_and(|s| s.version == 2 && s.terms.off == retail_store::campaigns::SaleOff::Percent(3_000)) && row(&p).is_some_and(|r| r.sub.contains("changed once")), "going deeper is version 2 of the same sale", f);
    p.invoke_end(sale.id as i32);
    let _ = c.store.borrow_mut().set_stop_reorder(&c.actor(), dupatta_pid, false);
    // Broken sizes and seconds as candidates (Promotion PRD §5.7, §8).
    go(c, "offers");
    crate::campaigns::open_clearance_for(c, 90, None);
    crate::campaigns::set_source(c, 1);
    let broken = p.get_clear_note().starts_with("Products with a third or fewer") && p.get_clear_source() == 1;
    crate::campaigns::set_source(c, 2);
    check(broken && p.get_clear_note().starts_with("Pieces back on sale as seconds") && p.get_clear_source() == 2 && p.get_clear_new(), "a new clearance can list broken sizes or seconds instead", f);
    p.set_open(false);
    a.set_r_stock(0);
    a.set_report(0);
}

/// A second backup folder (PRD §20.2): choosing it makes a checked copy there at once,
/// Back up now copies again, the Backup page says when, and removing it stops the copies.
fn second_backup(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: second backup folder");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let dir = std::env::temp_dir().join("lr-selftest-second-backups");
    let _ = std::fs::remove_dir_all(&dir);
    go(c, "backup");
    check(a.get_b_second_dir().is_empty() && a.get_b_second_ok() && a.get_b_second_note().contains("pen drive"), "the Backup page suggests a second folder", f);
    crate::admin::set_second_dir(c, Some(dir.clone()));
    let copies = |c: &Shared| c.store.borrow().backups(100).map(|b| b.iter().filter(|x| x.second && x.verified).count()).unwrap_or_default();
    let first = copies(c);
    check(
        first == 1 && a.get_b_second_dir() == dir.display().to_string() && a.get_b_second_ok() && a.get_b_second_note().starts_with("Last copy there today at"),
        "choosing the second folder makes a checked copy there at once",
        f,
    );
    a.invoke_backup_now();
    let files = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    check(copies(c) == 2 && files == 2, &format!("Back up now copies to the second folder too ({} copies, {files} files)", copies(c)), f);
    a.invoke_remove_second_dir();
    a.invoke_backup_now();
    check(a.get_b_second_dir().is_empty() && copies(c) == 2, "after removing it, backups go only to the main folder", f);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Cloud backup (PRD §20.2, B1): turned on only with the key typed back from the slip (a
/// wrong key refused), every backup then leaves a locked copy that only that key opens, the
/// key check works, the folder keeps only the newest copies, a locked copy restores through
/// the usual restore window, and turning it off stops the copies and keeps those there.
fn cloud_backup(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: cloud backup");
    let ui = c.ui();
    let cl = ui.global::<crate::Cloud>();
    let a = ui.global::<crate::Admin>();
    let base = std::env::temp_dir().join("lr-selftest-cloud");
    let dir = base.join("Local Retail backups");
    let _ = std::fs::remove_dir_all(&base);
    go(c, "backup");
    check(!cl.get_on() && !cl.get_offered(), "cloud backup starts off, and turning it on is not offered until the phone app keeps the key", f);
    cl.invoke_turn_on();
    check(cl.get_setup_open() && cl.get_places().row_count() == 2 && !cl.get_setup_dir().is_empty(), "Turn on cloud backup… lists the OneDrive and Google Drive folders and picks the first", f);
    cl.set_setup_dir(dir.display().to_string().into());
    let key = cl.get_key_text().to_string();
    check(key.starts_with("AGE-SECRET-KEY-PQ-1\n") && key.lines().count() == 4, &format!("the key is shown in groups to print ({} lines)", key.lines().count()), f);
    cl.set_typed("AGE-SECRET-KEY-PQ-1QQQQ".into());
    cl.invoke_confirm_setup();
    check(cl.get_setup_open() && !cl.get_setup_error().is_empty() && c.store.borrow().cloud_backup().ok().flatten().is_none(), "a wrong key typed back is refused and nothing is turned on", f);
    cl.set_typed(key.to_lowercase().into());
    cl.invoke_confirm_setup();
    let copies = |c: &Shared| c.store.borrow().backups(200).map(|b| b.iter().filter(|x| x.cloud && x.verified).count()).unwrap_or_default();
    let files = |d: &std::path::Path| std::fs::read_dir(d).map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".sqlite3.gz.age")).count()).unwrap_or(0);
    check(
        !cl.get_setup_open() && cl.get_key_text().is_empty() && cl.get_on() && copies(c) == 1 && files(&dir) == 1 && cl.get_note().starts_with("Last locked copy today at"),
        &format!("the key typed back turns it on, the window forgets the key, and a checked locked copy is made at once ({} copies, {} files, {})", copies(c), files(&dir), cl.get_note()),
        f,
    );
    a.invoke_backup_now();
    check(copies(c) == 2 && files(&dir) == 2, "Back up now leaves a locked copy too", f);

    cl.invoke_check_key();
    check(cl.get_key_open() && cl.get_key_mode() == "check", "Check my recovery key… opens", f);
    cl.set_key_typed(retail_store::cloud::new_key().secret.into());
    cl.invoke_confirm_key();
    check(cl.get_key_done().is_empty() && cl.get_key_error().contains("not the key"), "another key is refused", f);
    cl.set_key_typed(key.clone().into());
    cl.invoke_confirm_key();
    check(cl.get_key_done().contains("opened the newest locked copy whole") && cl.get_key_typed().is_empty(), "the printed key opens the newest copy whole", f);
    cl.invoke_close_key();

    cl.set_keep("1".into());
    cl.invoke_save_keep();
    a.invoke_backup_now();
    check(files(&dir) == 1, &format!("with one copy kept, older locked copies are deleted ({} files)", files(&dir)), f);

    let newest = c.store.borrow().last_cloud_backup().ok().flatten().map(|b| std::path::PathBuf::from(b.path)).unwrap_or_default();
    crate::cloud::open_for_restore(c, &newest);
    cl.set_key_typed(key.clone().into());
    cl.invoke_confirm_key();
    check(
        !cl.get_key_open() && a.get_restore_open() && a.get_restore_error().is_empty() && a.get_restore_file().ends_with(".sqlite3.gz.age"),
        "a locked copy opens with the key into the restore window, checked",
        f,
    );
    a.set_restore_open(false);
    crate::cloud::forget_opened();

    cl.invoke_confirm_off();
    a.invoke_backup_now();
    check(!cl.get_on() && files(&dir) == 1, "turned off: no more locked copies, and those there stay", f);
    let _ = std::fs::remove_dir_all(&base);
}

/// Customers and vendors from a spreadsheet (PRD §20.1): a bad row stops the import with
/// nothing saved; a good file is shown first, imported on confirming with the old dues in
/// the books, and the same file again adds nobody.
fn party_import(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: customers and vendors from a spreadsheet");
    let ui = c.ui();
    let p = ui.global::<People>();
    let before = c.store.borrow().customers("").map(|v| v.len()).unwrap_or_default();
    crate::people::check_party_text(c, 0, "name,mobile,old dues\nGeetha,98450,\n".into());
    check(
        p.get_pi_open() && !p.get_pi_ready() && p.get_pi_title().starts_with("Nothing can be imported yet") && p.get_pi_text().contains("Row 2: Geetha – mobile '98450' is not a 10-digit number"),
        "a customers file with a wrong mobile is stopped with the row named",
        f,
    );
    let file = "name,mobile,area,birthday,old dues\nGeetha Kamath,9845200300,Gokulam,12 Mar,1200\nAnil,9845200400,,,\n";
    crate::people::check_party_text(c, 0, file.into());
    check(
        p.get_pi_ready() && p.get_pi_action() == "Import 2 customers" && p.get_pi_text().starts_with("2 new customers:\nGeetha Kamath, owes ₹1,200.00\nAnil"),
        "a good file is shown before anything is saved",
        f,
    );
    check(c.store.borrow().customers("").map(|v| v.len()).unwrap_or_default() == before, "checking the file saves nothing", f);
    p.invoke_confirm_party_import();
    let geetha = c.store.borrow().customer_by_phone("9845200300").ok().flatten();
    check(p.get_pi_done() && geetha.is_some_and(|g| g.dues == Paise::from_rupees(1_200)), "importing adds the customers with Geetha's old dues", f);
    crate::people::check_party_text(c, 0, file.into());
    check(!p.get_pi_ready() && p.get_pi_title() == "No new customers" && p.get_pi_text().contains("Row 2: Geetha Kamath (9845200300) is already in the shop"), "the same file again adds nobody", f);
    crate::people::check_party_text(c, 1, "name,state,old dues\nKanchi Silks,Tamil Nadu,3000\n".into());
    p.invoke_confirm_party_import();
    let kanchi = c.store.borrow().vendors("Kanchi").ok().and_then(|v| v.into_iter().next());
    check(kanchi.is_some_and(|k| k.state_code == "33" && k.payable == Paise::from_rupees(3_000)), "a vendor is imported with the state and what the shop owes", f);
    p.set_pi_open(false);
}

/// Opening balances (PRD §16.3): Settings lists the drawer, the bank, deposits, and loans;
/// a word is not an amount; the check says what changes and warns that a day was closed;
/// saving puts the cash in the books on the start day; nothing changed is said so.
fn opening_balances(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: opening balances");
    let ui = c.ui();
    let o = ui.global::<crate::Opening>();
    go(c, "settings");
    let rows: Vec<crate::OpeningRow> = (0..o.get_rows().row_count()).filter_map(|i| o.get_rows().row_data(i)).collect();
    check(
        rows.first().is_some_and(|r| r.label == "Cash in the drawer" && r.amount.is_empty())
            && rows.iter().any(|r| r.code == acct::LOANS)
            && rows.len() == 5
            && o.get_saved() == "Not saved yet."
            && !o.get_date_fixed(),
        "Settings lists the drawer, both banks, deposits, and loans, none saved yet",
        f,
    );
    let cash_before = c.store.borrow().account_balance(acct::CASH).unwrap_or_default();
    o.invoke_set_amount(acct::CASH.into(), "five thousand".into());
    o.invoke_review();
    check(o.get_error().contains("is not an amount") && !o.get_confirm_open(), "a word is not taken as an amount", f);
    o.invoke_set_amount(acct::CASH.into(), "5,000".into());
    o.invoke_set_amount(acct::LOANS.into(), "40000".into());
    o.invoke_review();
    let changes = o.get_changes();
    check(
        o.get_confirm_open()
            && changes.row_count() == 2
            && changes.row_data(0).is_some_and(|r| r.title == "Cash in the drawer" && r.c == "₹5,000.00")
            && o.get_confirm_note().contains("The day was already closed on"),
        "the check lists the two changes and warns that a day was already closed",
        f,
    );
    o.invoke_save();
    let ob = c.store.borrow().opening_balances().ok();
    check(
        !o.get_confirm_open()
            && o.get_saved() == "Saved once."
            && o.get_date_fixed()
            && c.store.borrow().account_balance(acct::CASH).unwrap_or_default() == cash_before + Paise::from_rupees(5_000)
            && ob.is_some_and(|ob| ob.lines[0].amount == Paise::from_rupees(5_000) && ob.vouchers == 1),
        "saving puts the opening cash and the loan in the books",
        f,
    );
    o.invoke_review();
    check(o.get_error().starts_with("Nothing has changed") && !o.get_confirm_open(), "saving again with nothing changed is refused", f);
}

/// Counting one item (PRD §10.5; by section until 2026-11-21): start from the item's list, scan and type
/// counts, catch a bad number, decide what happens to items not counted, and post one
/// correction; then a whole-shop count is shown on Home and discarded without changing stock.
fn full_count(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    let ui = c.ui();
    let k = ui.global::<crate::Count>();
    go(c, "stock-count");
    k.set_mode(1);
    k.invoke_mode_changed();
    let section: String = c.store.borrow().conn().query_row("SELECT item FROM products WHERE id = ?1", [m.product_id], |r| r.get(0)).unwrap_or_default();
    let scopes = c.store.borrow().count_scopes().unwrap_or_default();
    let Some(at) = scopes.iter().skip(1).position(|s| s.scope.includes(&section)).map(|i| i + 1) else {
        check(false, "the item is on the list of things to count", f);
        return;
    };
    check(!k.get_f_open() && k.get_f_scopes().row_count() == scopes.len() && scopes[0].scope.title() == "Whole shop", "the start screen offers the whole shop and each item", f);
    k.set_f_scope(at as i32);
    k.invoke_f_start();
    let rows = |k: &crate::Count| -> Vec<crate::FullRow> {
        let r = k.get_f_rows();
        (0..r.row_count()).filter_map(|i| r.row_data(i)).collect()
    };
    check(k.get_f_open() && rows(&k).iter().any(|r| r.id as i64 == m.variant_id && r.kind == "not"), "the count lists the section's items, not counted yet", f);
    let on_hand = c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).unwrap_or_default();
    k.invoke_f_scan(m.barcode.clone().into());
    check(k.get_f_msg_kind() == "success" && k.get_f_msg().contains(&format!("1 counted, the app says {on_hand}")), "scanning a tag counts one piece", f);
    k.invoke_f_edit(m.variant_id as i32, "2 pcs".into());
    k.invoke_f_review();
    check(!k.get_fr_open() && k.get_f_msg_kind() == "danger" && k.get_f_view() == 1, "a number that is not finished stops the review and shows the item", f);
    let shelf = on_hand - Qty::ONE;
    k.invoke_f_edit(m.variant_id as i32, shelf.to_string().into());
    check(k.get_f_summary().contains("1 item with fewer"), "typing the shelf count shows one item short", f);
    k.invoke_f_review();
    let others = scopes[at].items > 1;
    check(k.get_fr_open() && k.get_fr_ask() == others && k.get_fr_can_post() == !others, "the review asks about items not counted before it can post", f);
    k.set_fr_missing(1);
    k.invoke_fr_changed();
    check(k.get_fr_can_post() && k.get_fr_button() == "Correct stock" && k.get_fr_effect().contains("1 fewer"), "leaving them as they are corrects only the counted item", f);
    k.set_fr_note("Selftest count".into());
    k.invoke_fr_post();
    if !k.get_fr_error().is_empty() {
        eprintln!("       count review says: {}", k.get_fr_error());
    }
    check(!k.get_fr_open() && !k.get_f_open() && k.get_f_result_title() == "Stock corrected" && k.get_f_result().contains("ADJ/"), "posting corrects stock in one document and closes the count", f);
    check(c.store.borrow().variant(m.variant_id).map(|v| v.on_hand).ok() == Some(shelf), "the counted item now has the shelf's figure", f);
    check(c.store.borrow().books_balance().unwrap_or(false), "books balance after the count", f);

    // A whole-shop count left open shows on Home, and discarding it changes nothing.
    k.set_f_scope(0);
    k.invoke_f_start();
    let stock = c.store.borrow().stock_reconciles().unwrap_or_default();
    go(c, "home");
    let work = ui.global::<crate::Home>().get_work();
    check((0..work.row_count()).filter_map(|i| work.row_data(i)).any(|w| w.target == "stock-count" && w.title == "Stock count of the whole shop is open"), "Home reminds the owner of the open count", f);
    ui.global::<crate::Home>().invoke_open("stock-count".into());
    check(ui.global::<crate::App>().get_page() == "stock-count" && k.get_mode() == 1 && k.get_f_open(), "the reminder opens the count", f);
    k.invoke_f_open_discard();
    check(k.get_fd_open() && k.get_fd_text().contains("Nothing in the whole shop has been counted yet"), "discarding says what is thrown away", f);
    k.invoke_f_discard();
    check(!k.get_f_open() && k.get_f_result_title() == "Count discarded" && c.store.borrow().stock_reconciles().unwrap_or_default() == stock, "discarding closes the count without changing stock", f);
    k.set_mode(0);
}

/// Tag design (PRD §7.3, switch-over module §3a): the owner picks the shop's 50.8 × 24 mm
/// roll, two across and upside down, sees it drawn, and saves it; impossible sizes are
/// refused with the saved design kept; the test tag prints and the scan box recognises it;
/// an item's tags then print as QR codes in the saved design.
fn tag_design(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use retail_domain::tags::{TagCode, TagLayout};
    eprintln!("selftest: tag design");
    let ui = c.ui();
    let t = ui.global::<crate::Tags>();
    go(c, "settings");
    check(t.get_summary() == "QR code · 50.8 × 24 mm · 1 across", &format!("a new shop starts on the shop's 50.8 × 24 mm stickers ({})", t.get_summary()), f);
    let a = ui.global::<crate::Admin>();
    a.invoke_test_print("tags".into());
    check(a.get_s_message().starts_with("Test sticker sent."), &format!("Print a test sticker sends one to the sticker printer ({})", a.get_s_message()), f);
    t.invoke_open_design();
    check(t.get_open() && t.get_picture_width() > 0.0 && t.get_error().is_empty(), "Tag design opens with a picture of the tag", f);
    t.invoke_preset(0);
    check(t.get_width() == "50.8" && t.get_height() == "24" && t.get_qr() == "18", &format!("the shop's roll fills in its size and a QR size ({} × {}, QR {})", t.get_width(), t.get_height(), t.get_qr()), f);
    let one_wide = t.get_picture_width();
    t.set_across(1);
    t.set_gap("3".into());
    t.set_upside_down(true);
    t.invoke_changed();
    check(t.get_error().is_empty() && t.get_picture_width() > one_wide * 1.8, "two across draws two labels side by side", f);
    t.invoke_save();
    let saved = c.store.borrow().tag_layout().unwrap_or_default();
    let want = TagLayout { width: 508, height: 240, across: 2, gap: 30, qr: 180, upside_down: true, ..TagLayout::default() };
    check(saved == want && !t.get_open(), &format!("Save keeps the design ({})", saved.summary()), f);
    check(t.get_summary() == "QR code · 50.8 × 24 mm · 2 across · upside down", "the Printers panel shows the saved design", f);

    t.invoke_open_design();
    t.set_width("fifty".into());
    t.invoke_changed();
    check(t.get_error().contains("millimetres"), "a width that is not a number is explained", f);
    t.set_width("60".into());
    t.set_across(2);
    t.invoke_changed();
    check(t.get_error().contains("wider than a label printer"), &format!("three 60 mm labels are too wide ({})", t.get_error()), f);
    t.invoke_save();
    check(t.get_open() && c.store.borrow().tag_layout().ok() == Some(want), "an impossible design is not saved", f);

    // The test tag, printed with the design as typed, and the scanner check.
    t.set_width("50.8".into());
    t.set_across(1);
    t.invoke_changed();
    let test_file = crate::print::temp_pdf("tag-test");
    let _ = std::fs::remove_file(&test_file);
    t.invoke_test_print();
    let pdf = std::fs::read(&test_file).unwrap_or_default();
    check(pdf.starts_with(b"%PDF"), "Print a test tag makes the tag", f);
    t.invoke_scan_done(crate::tags::TEST_CODE.into());
    check(t.get_scan_kind() == "success" && t.get_scan_result().contains("QR codes"), "scanning the test tag says the scanner reads QR codes", f);
    t.invoke_scan_done("200000000017".into());
    check(t.get_scan_kind() == "danger", "scanning something else says so", f);
    // Other details on the tag (the user, 2026-11-26): the section, the category, and the
    // shop's own details are offered; the one ticked shows in the preview and is saved.
    let extras = t.get_extras();
    let labels: Vec<String> = (0..extras.row_count()).filter_map(|i| extras.row_data(i)).map(|x| x.label.to_string()).collect();
    check(labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()), &format!("Tag design offers other details ({labels:?})"), f);
    t.invoke_toggle_extra(0, true);
    check(t.get_error().is_empty() && t.get_picture_width() > 0.0, "ticking one redraws the preview", f);
    t.invoke_save();
    check(c.store.borrow().tag_details().ok() == Some(vec!["section".to_string()]), "Save keeps the details ticked", f);
    t.set_open(false);

    // An item's tags in the saved design.
    // Print tags first shows the item with one tag to start (the user, 2026-11-24: not one per
    // piece in stock); the number can change before printing.
    let file = crate::print::temp_pdf("tags");
    let _ = std::fs::remove_file(&file);
    crate::print::print_tags(c, m.variant_id);
    let tp = ui.global::<crate::TagPrint>();
    check(tp.get_open() && tp.get_lines().row_count() == 1 && tp.get_lines().row_data(0).is_some_and(|l| l.count == "1"), "Print tags on an item starts at one tag", f);
    tp.invoke_count(0, "3".into());
    check(tp.get_total() == "3 tags", "changing the number changes how many print", f);
    // Only the lines on screen are made: the list keeps the number for a line made again.
    check(tp.get_lines().row_data(0).is_some_and(|l| l.count == "3"), "the line keeps the number typed", f);
    tp.invoke_print();
    let tags = std::fs::read(&file).unwrap_or_default();
    check(!tp.get_open(), "printing closes Print tags", f);
    check(tags.starts_with(b"%PDF"), &format!("an item's tags print in the saved design ({} bytes)", tags.len()), f);
    let layout = c.store.borrow().tag_layout().unwrap_or_default();
    check(layout.code == TagCode::Qr, "the item's tags carry a QR code", f);
    if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
        let _ = std::fs::write(format!("{dir}/selftest-tags.pdf"), &tags);
        let _ = std::fs::write(format!("{dir}/selftest-tag-test.pdf"), &pdf);
    }
}

/// Pieces already in the shop (switch-over module §2, §3), on the one Add product page: with
/// "Already in the shop" ticked, a shirt comes in with its pieces at cost as opening stock;
/// one size keeps its old tag; a size whose old tag is already on another item waits for a
/// new tag, shown on Add product and on Home, and printing them takes them off the list.
fn shelf_entry(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: pieces already in the shop");
    let ui = c.ui();
    let p = ui.global::<Products>();
    // The vendor bills added so far lined up their tags (B4); they count as printed here so
    // this part sees only its own.
    let earlier = c.store.borrow().tags_to_print().unwrap_or_default();
    check(earlier.iter().any(|t| t.reason.starts_with("New from METRO's bill")), "vendor bills added to stock lined up their tags", f);
    let ids: Vec<i64> = earlier.iter().map(|t| t.id).collect();
    let _ = c.store.borrow_mut().mark_tags_printed(&c.actor(), &ids);
    go(c, "product-new");
    p.invoke_start_empty();
    p.set_on_shelf(true);
    p.set_item("Shirt".into());
    brand_and_model(c, &p, "Ramraj", "Formal");
    p.set_hsn("6205".into());
    for (slot, v) in [(crate::lists::SIZES, "38"), (crate::lists::SIZES, "40"), (crate::lists::COLOURS, "White")] {
        p.invoke_detail_picked(slot, v.into());
    }
    p.set_price("999".into());
    p.set_mrp("999".into());
    p.set_cost("600".into());
    p.invoke_build_matrix();
    check(p.get_drafts().row_count() == 2 && p.get_drafts().row_data(0).is_some_and(|d| d.cost == "600"), "Make list gives each size the cost typed once", f);
    p.invoke_edit_draft(0, "barcode".into(), m.barcode.clone().into());
    p.invoke_edit_draft(0, "qty".into(), "2".into());
    p.invoke_edit_draft(1, "barcode".into(), "A9999S40999".into());
    p.invoke_edit_draft(1, "qty".into(), "1".into());
    let inventory = c.store.borrow().account_balance(acct::INVENTORY).unwrap_or_default();
    p.invoke_save_and_next();
    let store = c.store.borrow();
    let forty = store.find_by_code("A9999S40999").ok().flatten();
    check(forty.as_ref().is_some_and(|v| v.size == "40" && v.on_hand == Qty(1000) && v.barcode != "A9999S40999"), "the size with its old tag comes in with 1 piece and keeps the tag", f);
    let added = store.account_balance(acct::INVENTORY).unwrap_or_default() - inventory;
    check(added == Paise::from_rupees(1_800), &format!("three pieces at ₹600 go into stock as opening stock ({added})"), f);
    let waiting = store.tags_to_print().unwrap_or_default();
    check(waiting.len() == 1 && waiting[0].qty == Qty(2000) && waiting[0].reason.contains("already on"), "the size whose old tag is on another item waits for a new tag", f);
    drop(store);
    check(p.get_tags_waiting().starts_with("2 pieces wait"), &format!("Add product says what waits ({})", p.get_tags_waiting()), f);
    check(p.get_error().is_empty() && p.get_item().is_empty(), "the page is ready for the next product", f);
    go(c, "home");
    let home = ui.global::<crate::Home>();
    let line = (0..home.get_work().row_count()).filter_map(|i| home.get_work().row_data(i)).find(|w| w.target == "print-tags");
    check(line.is_some_and(|w| w.title.starts_with("2 pieces wait")), "Home lists the pieces waiting for a tag", f);
    let file = crate::print::temp_pdf("tags-waiting");
    let _ = std::fs::remove_file(&file);
    home.invoke_open("print-tags".into());
    let tp = ui.global::<crate::TagPrint>();
    check(tp.get_open() && tp.get_total() == "2 tags", "Print tags shows the waiting pieces, one tag each", f);
    tp.invoke_print();
    check(std::fs::read(&file).unwrap_or_default().starts_with(b"%PDF"), "Print tags makes the new tags", f);
    check(c.store.borrow().tags_to_print().map(|w| w.is_empty()).unwrap_or(false), "printed tags leave the list", f);
    p.set_on_shelf(false);
}

/// The old program's records (switch-over module §4): a records file's preview, bringing it
/// in, something else refused, Bills → Old program finding a bill by number and by day and
/// opening it, Sales by year (and the same days of each year), a past year by month, old
/// days in Sales by day, old vendor bills in Purchases by vendor but not in the year-end
/// pack, the old vendors' spreadsheet passing the vendor import's checks, and the books and
/// stock untouched.
fn old_records(c: &Shared, f: &mut Vec<String>) {
    use crate::admin::{SPAN_DAY, SPAN_MONTH, SPAN_YEAR};
    eprintln!("selftest: old program's records");
    let t = retail_store::clock::today();
    let rec = crate::demo::sample_old_records(t);
    let dir = std::env::temp_dir().join("local-retail-selftest");
    let file = dir.join("sample.oldrecords");
    let written = retail_store::old_records::write_file(&file, &rec).is_ok();
    let balances = |c: &Shared| c.store.borrow().account_balances().unwrap_or_default().into_iter().map(|b| (b.code, b.balance)).collect::<Vec<_>>();
    let before = balances(c);
    let ui = c.ui();
    let o = ui.global::<crate::OldRecordsUi>();
    go(c, "settings");
    let years: std::collections::BTreeSet<&str> = rec.bills.iter().map(|b| b.fy.as_str()).collect();
    let pending = crate::old_records::preview_file(c, file.clone());
    let last_old = rec.bills.last().map(|b| b.date.clone()).unwrap_or_default();
    let overlap = c.store.borrow().first_bill_by(&last_old).ok().flatten().is_some();
    check(
        written && o.get_pv_open() && o.get_pv_years().row_count() == years.len() && o.get_pv_text().contains(&format!("{} bills", rec.bills.len())) && o.get_pv_warning().contains("this app has bills from") == overlap,
        "a records file opens a preview of its years and bills, and says when this app already has bills on its days",
        f,
    );
    crate::old_records::bring_in_pending(c, &pending);
    let people = ui.global::<People>();
    check(!o.get_pv_open() && o.get_has() && o.get_status().starts_with("Brought in on") && people.get_has_old(), "bringing the records in shows them in Settings and opens Bills → Old program", f);
    let txt = dir.join("not-records.txt");
    let _ = std::fs::write(&txt, "hello");
    std::mem::forget(crate::old_records::preview_file(c, txt));
    check(!o.get_pv_open() && o.get_error().contains("not an old records file"), "any other file is refused with a reason", f);
    o.set_error("".into());

    // Bills → Old program.
    go(c, "bills");
    people.set_bill_range(4);
    people.set_bill_search("".into());
    people.invoke_bills_changed();
    check(people.get_bills().row_count() > 0 && people.get_bills_total().starts_with(&format!("{} bills from the old program", rec.bills.len())), "Bills → Old program lists the old bills, newest first", f);
    let target = &rec.bills[rec.bills.len() / 2];
    people.set_bill_search(target.number.trim_start_matches('0').into());
    people.invoke_bills_changed();
    let rows: Vec<crate::ListRow> = (0..people.get_bills().row_count()).filter_map(|i| people.get_bills().row_data(i)).collect();
    let found = rows.iter().find(|r| r.title == format!("{} · {}", target.number, target.fy).as_str()).cloned();
    check(found.as_ref().is_some_and(|r| r.c == target.total.format_inr().as_str()), "an old bill is found by its number without the zeros", f);
    if let Some(r) = found {
        people.invoke_open_bill(r.id);
        check(o.get_ob_open() && o.get_ob_title() == format!("Old bill {} ({})", target.number, target.fy).as_str() && o.get_ob_lines().row_count() == target.lines.len(), "an old bill opens with its lines", f);
        o.set_ob_open(false);
    }
    people.set_bill_search(crate::fmt::date_text(&target.date).into());
    people.invoke_bills_changed();
    let on_day = rec.bills.iter().filter(|b| b.date == target.date).count();
    check(people.get_bills().row_count() == on_day, "old bills are found by their day", f);
    people.set_bill_search("".into());
    people.set_bill_range(0);
    people.invoke_bills_changed();

    // Sales by year, and the same days of each year.
    go(c, "reports");
    let a = ui.global::<crate::Admin>();
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> { (0..a.get_r_rows().row_count()).filter_map(|i| a.get_r_rows().row_data(i)).collect() };
    a.set_report(0);
    a.set_r_sales(0);
    a.set_r_span(SPAN_YEAR);
    a.set_r_same_days(false);
    a.invoke_report_changed();
    let fys = crate::year_pack::sales_years(&c.store.borrow());
    let by_year = rows(&a);
    let fy_total = |fy: &str, to: &str| rec.bills.iter().filter(|b| b.fy == fy && b.date.as_str() <= to).map(|b| b.total).sum::<Paise>();
    let last = &fys[1];
    let running = c.store.borrow().sales_between(fys[0].from, t).unwrap_or_default();
    let prev = c.store.borrow().sales_between(last.from, last.to).unwrap_or_default();
    check(
        by_year.len() == fys.len() + 1
            && by_year[0].title == format!("{} so far", fys[0].label).as_str()
            && by_year[0].c == running.all_total().format_inr().as_str()
            && by_year[0].sub.starts_with("Old program and this app")
            && by_year[1].title == last.label.as_str()
            && by_year[1].c == prev.all_total().format_inr().as_str()
            && prev.old_total == fy_total(&last.label, "9999")
            && by_year.last().is_some_and(|r| r.title == "All years" && r.kind == "group")
            && a.get_r_bars()
            && a.get_r_summary().starts_with("Sales by year: ")
            && a.get_r_summary().contains("come from the old program's records")
            && a.get_r_same_text().starts_with("Only 1 Apr to "),
        "Sales by year lists every financial year, old and new, with the year so far",
        f,
    );
    a.set_r_same_days(true);
    a.invoke_report_changed();
    let same = rows(&a);
    let a_year_ago = retail_store::clock::fmt_date(crate::admin::year_before(t));
    let prev_same = c.store.borrow().sales_between(last.from, crate::admin::year_before(t)).unwrap_or_default();
    check(
        same.len() == by_year.len() && same[1].c == prev_same.all_total().format_inr().as_str() && prev_same.old_total == fy_total(&last.label, &a_year_ago) && crate::admin::report_file_name(c) == format!("sales-by-year-same-days-{}.csv", retail_store::clock::fmt_date(t)),
        "Only 1 Apr to today counts the same days in each year",
        f,
    );
    a.set_r_same_days(false);
    // A past year by month: its months from the old program, with no profit made up.
    a.set_r_span(SPAN_MONTH);
    a.set_r_year(1);
    a.invoke_report_changed();
    let months = rows(&a);
    let old_months = c.store.borrow().sales_by_month_with_old(last.from, last.to).unwrap_or_default().iter().filter(|m| m.bills > 0 && m.old_bills == m.bills).count();
    check(
        a.get_r_years().row_count() == fys.len() && months.len() == 13 && old_months > 0 && months.iter().take(12).filter(|r| r.a == "Not kept" && r.sub.contains("old program")).count() == old_months && a.get_r_summary().contains("old program's records"),
        "a past year by month shows the old program's months, with no profit made up",
        f,
    );
    a.set_r_year(0);
    a.set_r_span(SPAN_DAY);
    a.set_period(crate::admin::P_YEAR);
    a.invoke_report_changed();
    check(rows(&a).iter().any(|r| r.sub.starts_with("Old program")) && a.get_r_summary().contains("from the old program's records"), "this year's days from the old program are in Sales by day", f);
    a.set_report(crate::admin::R_PURCHASES);
    a.set_r_purch(0);
    a.invoke_report_changed();
    let pack = crate::admin::build_report(&c.store.borrow(), &{
        let mut s = crate::admin::ReportSpec::new(2, fys[0].from, t, "", "");
        s.gst = 1;
        s
    });
    check(
        rows(&a).iter().any(|r| r.sub.starts_with("Old program")) && a.get_r_summary().contains("old program's records") && !pack.rows.iter().any(|r| r.sub.starts_with("Old program")),
        "Purchases by vendor lists the old vendor bills apart, and the year-end pack leaves them out",
        f,
    );
    a.set_report(0);
    a.set_period(0);
    a.invoke_report_changed();

    // The old vendors for the vendor import.
    let csv = c.store.borrow().old_vendors_csv().unwrap_or_default();
    let checked = c.store.borrow().check_party_import(retail_store::import_parties::PartyKind::Vendors, &csv);
    check(checked.is_ok_and(|r| r.errors.is_empty() && r.new_rows.len() + r.skipped.len() == rec.vendors.len()), "the old vendors' spreadsheet passes the vendor import's checks", f);

    let store = c.store.borrow();
    let (stock, inv) = store.stock_reconciles().unwrap_or_default();
    check(balances(c) == before && store.books_balance().unwrap_or(false) && stock == inv, "the old records change no account, and the books and stock still agree", f);
}

/// Lifetime sales insights (PRD §19.5, switch-over module §5 item 4): All time and Choose
/// dates on the Period menu, with each financial year's share beside a report over several
/// years. Runs after the old records are in, so All time reaches back to the old program.
/// No returns, the shop's policy (Returns PRD §2): a new bill prints only its exchange date,
/// its totals name the one GST rate, and a refund on Returns becomes a claim the owner
/// approves. Run last, as its bill would be the newest for the steps before it.
fn no_returns(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: no returns");
    let ui = c.ui();
    // Under no returns a new bill prints only its exchange date, and a refund on Returns
    // becomes a claim the owner approves.
    let a = ui.global::<crate::Admin>();
    go(c, "settings");
    a.set_refunds(0);
    a.invoke_save_refunds();
    let v = c.store.borrow().search_variants("kurti", 20).unwrap_or_default().into_iter().find(|v| v.on_hand.is_positive());
    if let Some(v) = v {
        let b = ui.global::<Bill>();
        go(c, "bill");
        b.invoke_scan(v.barcode.clone().into());
        b.set_pay_mode(0);
        b.set_cash_given("".into());
        b.invoke_payment_changed();
        b.invoke_finish();
        b.invoke_new_bill();
        let inv = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().next();
        if let Some(inv) = inv {
            let d = crate::print::invoice_data(&c.store.borrow(), inv.id, "80", false).unwrap_or_default();
            check(d.policy.starts_with("Exchange by ") && !d.policy.contains("Return"), "a bill sold with no returns prints only its exchange date", f);
            // One GST rate: the totals name it, so the receipt has no separate rate line.
            check(d.tax_rows.len() == 1 && d.totals.iter().any(|(l, _)| l.starts_with("CGST ") && l.ends_with('%')), "a one-rate bill names its GST rate in the totals", f);
            // DOCS_SAMPLE_DIR=<folder> keeps the receipt to look at.
            if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                if let Ok(pdf) = crate::print::renderer().lock().map_err(|_| ()).and_then(|r| r.receipt(&d).map_err(|_| ())) {
                    let _ = std::fs::write(format!("{dir}/receipt-no-returns-selftest.pdf"), pdf);
                }
            }
            go(c, "returns");
            let r = ui.global::<Returns>();
            r.invoke_choose(inv.id as i32);
            check(r.get_return_by() == "No returns, exchange only", "Returns says the bill was sold with no returns", f);
            let line = r.get_lines().row_data(0).map(|l| l.id).unwrap_or(0);
            r.invoke_set_qty(line, "1".into());
            r.set_settle(0);
            r.invoke_submit();
            check(r.get_lc_open() && r.get_lc_message().starts_with("This bill was sold with no returns. An exchange is possible until "), "a refund under no returns needs the owner's claim", f);
            r.set_lc_open(false);
        }
    } else {
        check(false, "a kurti in stock to sell", f);
    }
    go(c, "settings");
    a.set_refunds(1);
    a.invoke_save_refunds();
}

fn lifetime_sales(c: &Shared, f: &mut Vec<String>) {
    use crate::admin::{P_ALL, P_DATES, S_CUSTOMERS, S_DAYS, S_ITEMS};
    use retail_store::clock::{display_date, fmt_date, today};
    eprintln!("selftest: lifetime sales");
    let t = today();
    go(c, "reports");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let rows = |a: &crate::Admin| -> Vec<crate::ListRow> { (0..a.get_r_rows().row_count()).filter_map(|i| a.get_r_rows().row_data(i)).collect() };
    let first = c.store.borrow().first_record_date().ok().flatten().unwrap_or(t);
    let fys = crate::year_pack::sales_years(&c.store.borrow());
    let this_fy = fys[0].clone();

    // Sales by day over all time: the old program's bills join the shop's totals.
    a.set_report(0);
    a.set_r_sales(S_DAYS);
    a.set_r_span(crate::admin::SPAN_DAY);
    crate::admin::show_all(&a);
    a.set_period(P_ALL);
    a.invoke_report_changed();
    let all = c.store.borrow().sales_between(first, t).unwrap_or_default();
    check(
        first < this_fy.from
            && all.old_bills > 0
            && a.get_r_summary().starts_with(&format!("Sales since {}: {} from ", display_date(first), all.all_total().format_inr()))
            && crate::admin::report_file_name(c) == format!("sales-{}-to-{}.csv", fmt_date(first), fmt_date(t))
            && crate::admin::report_doc(c).is_ok_and(|d| d.period == format!("All time, {} to {}", display_date(first), display_date(t))),
        "All time runs from the first day anything was recorded, the old program's bills included",
        f,
    );

    // Sales by brand over all time: each brand's years under it, and a column per year.
    a.set_r_sales(S_ITEMS);
    a.set_r_cut(2);
    a.invoke_report_changed();
    let brands = rows(&a);
    let sold = c.store.borrow().item_sales(first, t, retail_store::cuts::ItemCut::Brand, None).unwrap_or_default();
    let spec = {
        let mut s = crate::admin::ReportSpec::new(0, first, t, "", "");
        s.sales = S_ITEMS;
        s.cut = 2;
        s
    };
    let csv = crate::admin::report_csv(&crate::admin::build_report(&c.store.borrow(), &spec));
    let head: Vec<&str> = csv.lines().next().unwrap_or_default().split(',').collect();
    let year_cols = head.iter().filter(|h| h.starts_with("Sales before GST 20")).count();
    let sales_col = head.iter().position(|h| *h == "Sales before GST").unwrap_or(0);
    // Each line's years add up to its sales before GST.
    let adds_up = csv.lines().skip(1).all(|l| {
        let cells: Vec<&str> = l.split(',').collect();
        let num = |x: &str| x.parse::<f64>().unwrap_or(f64::NAN);
        let years: f64 = cells[cells.len() - year_cols..].iter().map(|x| num(x)).sum();
        cells.len() == head.len() && (years - num(cells[sales_col])).abs() < 0.005
    });
    let this_year = format!("{} ₹", this_fy.label);
    // Each brand that sold this year has this year's sales under it.
    let this_years: Vec<(String, String)> = c
        .store
        .borrow()
        .item_sales(this_fy.from, t, retail_store::cuts::ItemCut::Brand, None)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !r.sales.is_zero())
        .map(|r| (r.name, format!("{} {}", this_fy.label, crate::admin::whole_rupees(r.sales))))
        .collect();
    check(
        brands.len() == sold.len()
            && !brands.is_empty()
            && a.get_r_summary().starts_with(&format!("Sales by brand since {}, best sellers first: ", display_date(first)))
            && a.get_r_summary().contains("By financial year: ")
            && a.get_r_summary().contains("The old program's ")
            && a.get_r_summary().ends_with(" Click a brand to see its items.")
            && this_years.iter().all(|(name, line)| brands.iter().any(|r| r.title == name.as_str() && r.sub.contains(line.as_str())))
            && !this_years.is_empty()
            && year_cols == crate::admin::year_parts(first, t, time::Month::April).len()
            && year_cols > 1
            && adds_up,
        "Sales by brand over all time has each year under each brand and a spreadsheet column per year",
        f,
    );

    // Choose dates: the fields start at this financial year; a wrong day is explained.
    a.set_r_from("".into());
    a.set_r_to("".into());
    a.set_period(P_DATES);
    a.invoke_report_changed();
    check(
        a.get_r_from() == display_date(this_fy.from).as_str()
            && a.get_r_to() == display_date(t).as_str()
            && a.get_r_summary().starts_with(&format!("Sales by brand from {} to {}, best sellers first: ", display_date(this_fy.from), display_date(t)))
            && !a.get_r_summary().contains("By financial year")
            && rows(&a).len() <= brands.len(),
        "Choose dates starts at this financial year so far, with no yearly lines inside one year",
        f,
    );
    a.set_r_from("31-02-2026".into());
    a.invoke_r_dates_edited();
    let kept = a.get_r_summary().starts_with("Sales by brand from ");
    a.invoke_report_changed();
    check(
        kept && a.get_r_summary() == "'31-02-2026' is not a date. Type it like 01-04-2026 and press Enter." && a.get_r_rows().row_count() == 0 && a.get_r_h_title() == "Brand" && crate::admin::report_doc(c).is_err(),
        "a day that is not a date waits for Enter, then says so instead of a report, and nothing prints",
        f,
    );
    a.set_r_from(display_date(t).into());
    a.set_r_to(display_date(this_fy.from).into());
    a.invoke_report_changed();
    check(a.get_r_summary().starts_with("The first day, ") && a.get_r_summary().ends_with(" Swap them and press Enter."), "a first day after the last is explained", f);
    let from = fys[1].from;
    a.set_r_from(fmt_date(from).split('-').rev().collect::<Vec<_>>().join("-").into());
    a.set_r_to(display_date(t).into());
    a.invoke_r_dates_edited();
    check(
        a.get_r_summary().starts_with(&format!("Sales by brand from {} to {}", display_date(from), display_date(t)))
            && crate::admin::report_file_name(c) == format!("sales-by-brand-{}-to-{}.csv", fmt_date(from), fmt_date(t))
            && crate::admin::report_doc(c).is_ok_and(|d| d.period == format!("Chosen dates, {} to {}", display_date(from), display_date(t))),
        "typed days across two years show as soon as both read as dates",
        f,
    );

    // Top customers over all time: what each spent in each year.
    a.set_r_sales(S_CUSTOMERS);
    a.set_r_cust(1);
    a.set_period(P_ALL);
    a.invoke_report_changed();
    let top = rows(&a);
    check(
        !top.is_empty() && a.get_r_summary().contains("Under each name, what they spent in each financial year.") && top.iter().any(|r| r.sub.contains(&this_year)),
        "Top customers over all time has each year's spend under each name",
        f,
    );
    // Discount Watch by brand over all time.
    a.set_report(1);
    a.set_r_tops(false);
    a.set_r_group(4);
    a.invoke_report_changed();
    check(a.get_r_summary().starts_with(&format!("Discount Watch by brand since {}: ", display_date(first))), "Discount Watch by brand covers all time", f);
    a.set_r_group(0);
    a.set_report(0);
    a.set_r_sales(S_DAYS);
    a.set_r_cut(0);
    a.set_r_cust(0);
    a.set_period(0);
    a.set_r_from("".into());
    a.set_r_to("".into());
    a.invoke_report_changed();
}

/// Credit limits (PRD §14, richer credit): the shop's usual limit in Settings, a customer's
/// own on their page (owner only), the owner's PIN when a bill would leave more due, the
/// counter card, and Customer dues by age. Runs after customers_and_reminders, whose
/// Selftest Asha owes money.
fn credit_limits(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use crate::{Admin, App, Crm};
    eprintln!("selftest: credit limits");
    let ui = c.ui();
    let (a, crm, p, b, app) = (ui.global::<Admin>(), ui.global::<Crm>(), ui.global::<People>(), ui.global::<Bill>(), ui.global::<App>());
    let Some(asha) = c.store.borrow().customer_by_phone("9811122233").ok().flatten() else { return check(false, "Selftest Asha is there to give a limit", f) };
    let usual = Paise::from_rupees(1_000);

    // Settings: the usual limit; a wrong amount is explained and nothing changes.
    go(c, "settings");
    a.set_cl_usual("lots".into());
    a.invoke_save_usual_limit();
    check(a.get_s_message_kind() == "danger" && c.store.borrow().usual_credit_limit().ok().flatten().is_none(), "a usual limit that is not an amount is explained", f);
    a.set_cl_usual("1000".into());
    a.invoke_save_usual_limit();
    check(
        a.get_s_message_kind() == "success" && a.get_s_message().contains("₹1,000.00") && c.store.borrow().usual_credit_limit().ok().flatten() == Some(usual) && a.get_cl_usual() == "1000",
        "the owner sets the usual most a customer may owe",
        f,
    );

    // The customer's own limit, in Edit details.
    p.invoke_open_customer(asha.id as i32);
    crm.invoke_edit_details();
    check(crm.get_ed_limit().is_empty() && crm.get_ed_limit_help() == "Empty: the shop's usual ₹1,000.00", "Edit details says an empty limit is the shop's usual one", f);
    crm.set_ed_limit("-5".into());
    crm.invoke_save_details();
    check(crm.get_ed_open() && crm.get_ed_error().contains("below zero"), "a limit below zero is refused", f);
    let dues = c.store.borrow().customer(asha.id).map(|x| x.dues).unwrap_or_default();
    crm.set_ed_limit(crate::fmt::limit_text(dues).into());
    crm.invoke_save_details();
    let owes = crm.get_cd_facts().row_data(0);
    check(
        !crm.get_ed_open() && c.store.borrow().customer_credit_limit(asha.id).is_ok_and(|l| l.own == Some(dues)) && owes.is_some_and(|o| o.sub.contains("allowed")),
        "the owner gives a customer a limit of their own, shown under Owes",
        f,
    );

    // At the counter: a bill leaving more due asks for the owner's PIN and a reason.
    go(c, "bill");
    b.invoke_new_bill();
    b.invoke_scan(m.barcode.clone().into());
    b.set_cust_phone("9811122233".into());
    b.invoke_customer_phone_changed("9811122233".into());
    b.invoke_customer_save();
    let card = b.get_card_lines();
    check((0..card.row_count()).filter_map(|i| card.row_data(i)).any(|l| l.title.ends_with(", all they may owe")), "the counter card says the customer is at their limit", f);
    b.set_part_paid(true);
    b.set_paid_now("100".into());
    b.invoke_payment_changed();
    b.invoke_finish();
    check(app.get_pin_open() && app.get_pin_title().contains("Selftest Asha would owe ") && app.get_pin_title().contains("they may owe"), "leaving more due than the limit asks for the owner's PIN", f);
    app.set_pin_reason("Pays at the month end".into());
    app.invoke_pin_submitted("4826".into());
    let after = c.store.borrow().customer(asha.id).map(|x| x.dues).unwrap_or_default();
    let reason: String = c.store.borrow().conn().query_row("SELECT override_reason FROM sales_invoices WHERE customer_id = ?1 ORDER BY id DESC LIMIT 1", [asha.id], |r| r.get(0)).unwrap_or_default();
    check(!app.get_pin_open() && after > dues && reason == "Pays at the month end", "with the owner's PIN the bill is made and the reason kept", f);
    b.invoke_new_bill();

    // Customer dues by age marks who owes more than they may.
    go(c, "reports");
    a.set_report(7);
    a.set_r_acct(1);
    a.invoke_report_changed();
    let rows: Vec<crate::ListRow> = (0..a.get_r_rows().row_count()).filter_map(|i| a.get_r_rows().row_data(i)).collect();
    check(
        rows.iter().any(|r| r.title == "Selftest Asha" && r.tag == "Over limit" && r.sub.contains("they may owe")) && a.get_r_summary().contains("more than the most they may owe"),
        "Customer dues by age marks a customer over their limit",
        f,
    );
    a.set_r_acct(0);
    a.set_report(0);
    a.invoke_report_changed();

    // Back to no limits, from the same places.
    p.invoke_open_customer(asha.id as i32);
    crm.invoke_edit_details();
    crm.set_ed_limit("".into());
    crm.invoke_save_details();
    go(c, "settings");
    a.set_cl_usual("".into());
    a.invoke_save_usual_limit();
    let left = c.store.borrow().customer_credit_limit(asha.id).unwrap_or_default();
    check(left.own.is_none() && left.usual.is_none() && a.get_s_message().starts_with("Saved. No usual limit"), "emptying both limits leaves dues unlimited again", f);
}

/// Change customer in a bill's window: a walk-in's bill given to someone new, corrected, and
/// made a walk-in's again. The bill window and what prints follow.
fn change_customer_checks(c: &Shared, bill: i64, f: &mut Vec<String>) {
    let ui = c.ui();
    let p = ui.global::<crate::People>();
    let w = ui.global::<crate::Whose>();
    go(c, "bills");
    let prints = || crate::print::invoice_data(&c.store.borrow(), bill, "80", false).map(|d| d.customer_name).unwrap_or_default();
    p.invoke_open_bill(bill as i32);
    p.invoke_bd_change_customer();
    check(p.get_bd_can_rename() && w.get_open() && w.get_walk_in() && w.get_choice() == 1, "a walk-in's bill asks whose it was", f);
    w.invoke_save(false);
    check(w.get_open() && w.get_error().starts_with("Choose the customer"), "nobody chosen is refused", f);
    w.set_find("Lakshmi".into());
    w.invoke_find_edited("Lakshmi".into());
    let found = w.get_matches().row_count() > 0 && !w.get_ask_name();
    w.set_find("9876500011".into());
    w.invoke_find_edited("9876500011".into());
    check(found && w.get_ask_name(), "a name finds customers, and a new mobile asks for theirs", f);
    w.set_new_name("Selftest Nila".into());
    let waiting = waiting_to_print();
    w.invoke_save(true);
    check(
        !w.get_open() && prints() == "Selftest Nila" && p.get_bd_open() && p.get_bd_info().contains("Selftest Nila") && p.get_bd_history().row_data(0).is_some_and(|h| h.contains("Selftest Nila")) && waiting_to_print() != waiting,
        &format!("the bill is theirs, says so, and prints again ({})", w.get_error()),
        f,
    );
    p.invoke_bd_change_customer();
    let three = !w.get_walk_in() && w.get_choices().row_count() == 3 && w.get_choice() == 0;
    w.set_phone("9845012345".into());
    w.invoke_save(false);
    let theirs = w.get_open() && w.get_error().contains("That number is");
    w.set_phone("9876500012".into());
    w.invoke_save(false);
    check(three && theirs && c.store.borrow().customer_by_phone("9876500012").ok().flatten().is_some_and(|x| x.name == "Selftest Nila"), &format!("a wrong mobile is corrected, unless it is someone else's ({three}, {theirs})"), f);
    p.invoke_bd_change_customer();
    w.set_choice(2);
    w.invoke_save(false);
    check(!w.get_open() && prints() == "Walk-in customer" && c.store.borrow().books_balance().unwrap_or(false), "and it can be nobody's by name", f);
    p.set_bd_open(false);
}

/// Vendor bill photos and PDFs (PRD §9.3): attached while the bill is entered and kept when
/// the draft is saved; an iPhone photo is refused with what to do; the bill in stock opens
/// to look at again with its files, from Add stock and from the vendor's statement; the owner
/// removes one after saying so; the accountant sees the files and cannot change them.
fn bill_photos(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: vendor bill photos and PDFs");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let dir = std::env::temp_dir().join("local-retail-selftest").join("bill-files");
    let _ = std::fs::create_dir_all(&dir);
    let photo = dir.join("IMG-20261121-WA0003.jpg");
    let pdf = dir.join("Metro M-2.pdf");
    let heic = dir.join("IMG_0042.HEIC");
    let _ = std::fs::write(&photo, crate::demo::sample_bill_photo(4));
    let _ = std::fs::write(&pdf, crate::demo::sample_bill_pdf("Metro - Invoice M-2"));
    let _ = std::fs::write(&heic, [&[0u8, 0, 0, 0x18][..], b"ftypheic", &[0; 40]].concat());

    go(c, "stock");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("M-2".into());
    s.invoke_scan(m.barcode.clone().into());
    s.invoke_edit_line(0, "qty".into(), "2".into());
    s.invoke_edit_line(0, "rate".into(), "520".into());
    crate::bill_files::editor_add(c, &[photo.clone(), heic, pdf.clone()]);
    check(
        s.get_files().row_count() == 2 && s.get_file_error().contains("HEIC") && s.get_files_note().contains("when you save"),
        "a photo and a PDF are attached on the new bill; the iPhone photo is refused with what to do",
        f,
    );
    s.invoke_drop_file(-1);
    let left: Vec<String> = (0..s.get_files().row_count()).filter_map(|i| s.get_files().row_data(i)).map(|r| r.name.to_string()).collect();
    check(left == ["Metro M-2.pdf"] && s.get_files().row_data(0).is_some_and(|r| r.id == -1), "the photo is taken off again before saving", f);
    crate::bill_files::editor_add(c, &[photo.clone()]);
    s.invoke_save_draft();
    let draft = c.store.borrow().purchase_bills(Some("draft")).unwrap_or_default().into_iter().find(|b| b.supplier_bill_no == "M-2");
    let Some(draft) = draft else { return check(false, "the draft with files was saved", f) };
    let kept = c.store.borrow().bill_files(draft.id).unwrap_or_default();
    check(kept.len() == 2 && draft.files == 2 && kept[1].name == "IMG-20261121-WA0003.jpg", "saving the draft keeps both files with it", f);
    let photo_ok = kept.iter().find(|k| k.kind.is_photo()).and_then(|k| c.store.borrow().bill_file(k.id).ok()).and_then(|(_, b)| image::load_from_memory(&b).ok()).is_some_and(|i| i.width().max(i.height()) <= crate::bill_files::PHOTO_SIDE);
    check(photo_ok, "the photo is kept as a JPG of at most 2000 pixels", f);

    // The draft opens with its files; one opens in the computer's viewer (a copy in the
    // temporary folder; nothing is shown during the self-test).
    s.invoke_open_bill(draft.id as i32);
    check(s.get_files().row_count() == 2 && s.get_files_note().is_empty(), "the saved draft shows its files", f);
    s.invoke_open_file(kept[0].id as i32);
    let opened = std::env::temp_dir().join("local-retail-bill-files-test").join("M-2 Metro M-2.pdf");
    check(std::fs::read(&opened).ok() == std::fs::read(&pdf).ok(), "Open writes a copy for the computer's own viewer", f);
    our_tags(&s);
    s.invoke_review();
    s.invoke_post();

    // In stock: it opens to look at, with its files; the owner adds and removes.
    s.invoke_open_bill(draft.id as i32);
    check(s.get_vb_open() && s.get_vb_files().row_count() == 2 && s.get_vb_can_change() && s.get_vb_posted() && s.get_vb_title().contains("M-2"), "the bill in stock opens with its photo and PDF", f);
    crate::bill_files::bill_add_paths(c, &[pdf.clone()]);
    check(s.get_vb_error().contains("already kept"), "the same PDF twice is refused", f);
    s.invoke_vb_remove(kept[0].id as i32);
    check(s.get_vb_confirm() == kept[0].id as i32 && s.get_vb_confirm_text().contains("Metro M-2.pdf"), "removing asks first, naming the file", f);
    s.invoke_vb_remove_confirmed();
    check(c.store.borrow().bill_files(draft.id).map(|k| k.len()).ok() == Some(1) && s.get_vb_files().row_count() == 1, "the owner removes the PDF", f);
    s.set_vb_open(false);

    // The vendor's statement: the bill line opens the same window.
    go(c, "vendors");
    let p = ui.global::<People>();
    let vendor = c.store.borrow().purchase_bill_view(draft.id).map(|v| v.vendor_id).unwrap_or(0);
    p.invoke_open_statement("vendor".into(), vendor as i32);
    let row = (0..p.get_st_rows().row_count()).filter_map(|i| p.get_st_rows().row_data(i)).find(|r| r.id == draft.id as i32);
    check(row.as_ref().is_some_and(|r| r.title.contains("M-2") && r.sub.contains("photo of the bill kept")), "the vendor's statement marks the bill with its photo", f);
    s.invoke_open_bill(draft.id as i32);
    check(s.get_vb_open() && s.get_vb_files().row_count() == 1, "the statement's bill line opens the bill with its photo", f);
    s.set_vb_open(false);
    p.set_st_open(false);

    // The accountant looks and changes nothing.
    ui.global::<crate::App>().invoke_sign_out();
    sign_in_as(c, "CA Mehta", "2468");
    s.invoke_open_bill(draft.id as i32);
    check(c.store.borrow().is_read_only() && s.get_vb_open() && s.get_vb_files().row_count() == 1 && !s.get_vb_can_change(), "the accountant sees the photo and cannot change it", f);
    s.set_vb_open(false);
    ui.global::<crate::App>().invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
}

/// Leaving Add new item by the menu ends the vendor bill's trip (the user, 2026-12-06: Edit
/// product showed another vendor's bill banner, its Qty and Cost columns, and a cost of ₹810).
/// Edit product never shows a bill, even one left over; the next Add product is a plain one.
fn bill_trip_ends(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: leaving Add new item by the menu ends the vendor bill's trip");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let p = ui.global::<Products>();
    let app = ui.global::<crate::App>();
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_search_changed("green linen kurta".into());
    s.invoke_add_new_item();
    check(app.get_page() == "product-new" && p.get_for_bill() && !p.get_for_bill_vendor().is_empty() && p.get_with_qty(), "Add new item opens for the vendor bill", f);
    p.set_cost("810".into());
    app.invoke_navigate("products".into());
    check(app.get_page() == "products" && !p.get_for_bill() && p.get_for_bill_vendor().is_empty() && p.get_cost().is_empty(), "leaving it by the menu ends the bill's trip", f);
    let pid = c.store.borrow().products("").ok().and_then(|v| v.first().map(|x| x.id)).unwrap_or(0);
    open_detail(c, pid);
    p.invoke_edit_product();
    let plain = |p: &Products| !p.get_for_bill() && p.get_for_bill_vendor().is_empty() && !p.get_with_qty() && p.get_cost().is_empty() && p.get_pending_barcode().is_empty();
    check(app.get_page() == "product-new" && p.get_editing() == pid as i32 && plain(&p), "Edit product then shows no bill banner, no Qty or Cost columns, and no cost", f);
    p.invoke_cancel();
    // A trip left over (as an older version could leave one) never reaches Edit product.
    p.set_for_bill(true);
    p.set_for_bill_vendor("Old vendor".into());
    p.set_on_shelf(true);
    p.set_cost("810".into());
    p.invoke_edit_product();
    check(app.get_page() == "product-new" && plain(&p), "Edit product clears a bill left over from before", f);
    p.invoke_cancel();
    app.invoke_navigate("product-new".into());
    check(app.get_page() == "product-new" && p.get_editing() == 0 && plain(&p), "the next Add product is a plain one", f);
    p.invoke_cancel();
}

/// New items inside the vendor bill (B2): a scan that finds nothing offers Add new item, the
/// one Add product opens with a quantity and the vendor's rate on each size, a line with a
/// quantity needs its rate, and saving comes back to the bill with what was typed on it and
/// the new lines added; Cancel also comes back with nothing lost.
fn new_item_on_vendor_bill(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: new items inside the vendor bill");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let p = ui.global::<Products>();
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("NEW-7".into());
    s.invoke_scan("8901234567890".into());
    check(s.get_not_found() == "8901234567890", "a scan that finds nothing offers Add new item", f);
    s.invoke_add_new_item();
    check(p.get_for_bill() && p.get_pending_barcode() == "8901234567890", "Add product opens for the vendor bill with the scanned code", f);
    p.invoke_cancel();
    check(!p.get_for_bill() && s.get_supplier_no() == "NEW-7", "Cancel goes back to the bill with nothing lost", f);
    s.invoke_search_changed("blue denim jacket".into());
    check(s.get_not_found() == "blue denim jacket", "typed words that match nothing offer Add new item", f);
    s.invoke_add_new_item();
    p.invoke_start_empty();
    let _ = c.store.borrow_mut().add_detail_value(&c.actor(), retail_store::details::Detail::Item, "Jacket");
    p.set_item("Jacket".into());
    p.invoke_detail_picked(crate::lists::ITEM, "Jacket".into());
    brand_and_model(c, &p, "Wrogn", "Denim");
    for (slot, v) in [(crate::lists::SIZES, "M"), (crate::lists::SIZES, "L"), (crate::lists::SIZES, "XL"), (crate::lists::COLOURS, "Blue")] {
        p.invoke_detail_picked(slot, v.into());
    }
    p.set_price("1999".into());
    p.set_cost("".into());
    p.invoke_build_matrix();
    p.invoke_edit_draft(0, "qty".into(), "4".into());
    p.invoke_edit_draft(1, "qty".into(), "2".into());
    p.invoke_save();
    check(p.get_error().contains("cost price"), &format!("a line with a quantity needs its cost price ({})", p.get_error()), f);
    p.invoke_edit_draft(0, "cost".into(), "1100".into());
    p.invoke_edit_draft(1, "cost".into(), "1150".into());
    p.invoke_save();
    check(p.get_error().is_empty() && !p.get_for_bill(), &format!("saving goes back to the bill ({})", p.get_error()), f);
    let lines = s.get_lines();
    let rows: Vec<_> = (0..lines.row_count()).filter_map(|i| lines.row_data(i)).collect();
    check(rows.len() == 2 && rows[0].qty == "4" && rows[0].rate == "1100.00" && rows[1].qty == "2" && rows[1].rate == "1150.00", &format!("the sizes that came are on the bill at the typed rates ({:?})", rows.iter().map(|r| (r.qty.to_string(), r.rate.to_string())).collect::<Vec<_>>()), f);
    check(s.get_supplier_no() == "NEW-7", "what was typed on the bill is kept", f);
    let made = c.store.borrow().search_variants("jacket", 10).unwrap_or_default();
    check(made.len() == 3, "all three sizes are made, the one that did not come too", f);
    s.invoke_save_draft();
    check(s.get_error().is_empty(), &format!("the bill saves as a draft ({})", s.get_error()), f);

    // Clearing the waiting tags (the user, 2026-11-26), after a question.
    let waiting = c.store.borrow().tags_to_print().map(|t| t.len()).unwrap_or(0);
    if waiting > 0 {
        go(c, "stock");
        check(!s.get_tags_waiting().is_empty(), "Add stock says tags are waiting", f);
        s.set_tc_open(true);
        s.invoke_clear_tags();
        check(!s.get_tc_open() && s.get_tags_waiting().is_empty() && c.store.borrow().tags_to_print().map(|t| t.is_empty()).unwrap_or(false), "Clear list takes them off without printing, and the message goes", f);
    }

    // Leaving a bill being entered, to look at Products (the user, 2026-11-25), keeps it.
    let drafts = |s: &Stock| {
        let b = s.get_bills();
        (0..b.row_count()).filter_map(|i| b.row_data(i)).filter(|r| r.draft && r.number == "LEAVE-1").count()
    };
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("LEAVE-1".into());
    s.invoke_scan(made[0].barcode.clone().into());
    s.invoke_edit_line(0, "qty".into(), "3".into());
    s.invoke_edit_line(0, "rate".into(), "1100".into());
    go(c, "products");
    go(c, "stock");
    check(drafts(&s) == 1 && s.get_unsaved().is_empty(), "leaving a vendor bill saves it as a draft", f);
    s.invoke_new_bill();
    check(s.get_lines().row_count() == 0, "a new vendor bill starts empty after that", f);
    s.set_vendor_index(-1);
    s.invoke_scan(made[0].barcode.clone().into());
    go(c, "products");
    go(c, "stock");
    check(s.get_unsaved().contains("Choose the vendor"), "a bill that cannot be saved yet is kept, and Add stock says so", f);
    s.invoke_continue_bill();
    check(s.get_lines().row_count() == 1 && s.get_unsaved().is_empty(), "Continue it goes back to the same bill", f);
    s.invoke_delete_draft();
    go(c, "stock");
    check(s.get_unsaved().is_empty(), "nothing is left over after the bill is dropped", f);
}

/// Brand barcodes on each piece (PRD §7.3a, the user 2026-11-25): Jockey US 20 has a barcode
/// per colour, so the M line gets one slot per piece; every code sells the size.
fn piece_barcodes(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: brand barcodes on each piece");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let owner = c.store.borrow().owner().ok();
    let Some(owner) = owner else { return check(false, "the owner is there", f) };
    *c.user.borrow_mut() = Some(owner.clone());
    use retail_store::details::Detail;
    let made = {
        let mut st = c.store.borrow_mut();
        for (d, v) in [(Detail::Brand, "Jockey"), (Detail::Item, "Vest"), (Detail::Model("Jockey".into()), "US 20"), (Detail::Size, "M"), (Detail::Size, "L")] {
            let _ = st.add_detail_value(&owner, d, v);
        }
        let input = retail_store::catalog::ProductInput {
            item: "Vest".into(),
            model: "US 20".into(),
            brand: "Jockey".into(),
            kind: retail_store::catalog::ProductKind::Garment,
            hsn: "610910".into(),
            unit: "PCS".into(),
            variants: ["M", "L"].iter().map(|z| retail_store::catalog::VariantInput { size: (*z).into(), price: Paise::from_rupees(450), mrp: Paise::from_rupees(499), ..Default::default() }).collect(),
            ..Default::default()
        };
        st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid))
    };
    let Ok(v) = made else { return check(false, &format!("Jockey US 20 made ({:?})", made.err()), f) };
    let (m, l) = (v[0].clone(), v[1].clone());
    let _ = c.store.borrow_mut().attach_barcode(&owner, l.variant_id, "8901000000505");

    // A model number typed in digits is searched like words (the user, 2026-12-06); a long
    // run of digits waits for its Enter as a barcode.
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_search_changed("20".into());
    let found = |s: &Stock| (0..s.get_results().row_count()).filter_map(|i| s.get_results().row_data(i).map(|r| (i, r))).find(|(_, r)| r.name.contains("US 20"));
    let row = found(&s);
    check(
        row.as_ref().is_some_and(|(_, r)| r.sizes == 2 && r.detail == "2 sizes: M, L") && s.get_not_found().is_empty(),
        &format!("typing the model number 20 finds Jockey US 20 once, with its two sizes ({:?})", row.as_ref().map(|(_, r)| r.detail.to_string())),
        f,
    );

    // Choosing it asks which sizes are on their bill (the user, 2026-12-06: searching again for
    // each size was slow): the ones ticked go on, then Add all puts on the rest.
    if let Some((i, _)) = row {
        s.invoke_pick_item(i as i32);
        check(s.get_sz_open() && s.get_sz_rows().row_count() == 2 && s.get_sz_new() == 2, "an item with two sizes opens Which sizes with both", f);
        s.invoke_sz_set(1, true);
        check(s.get_sz_ticked() == 1, "ticking L counts one ticked", f);
        s.invoke_sz_add(false);
        let names = |s: &Stock| (0..s.get_lines().row_count()).filter_map(|i| s.get_lines().row_data(i)).map(|l| l.detail.to_string()).collect::<Vec<_>>();
        check(!s.get_sz_open() && s.get_lines().row_count() == 1 && s.get_search().is_empty(), &format!("Add puts the ticked size on the bill and empties the search ({:?})", names(&s)), f);
        s.invoke_search_changed("jockey 20".into());
        s.invoke_pick_item(0);
        let l_on = s.get_sz_rows().row_data(1).is_some_and(|r| r.on_bill) && s.get_sz_new() == 1;
        check(l_on, "chosen again, L says it is on the bill already and Add all counts only M", f);
        s.invoke_sz_add(true);
        check(s.get_lines().row_count() == 2, &format!("Add all puts on the size not on the bill yet ({:?})", names(&s)), f);
        let qty_l = s.get_lines().iter().find(|l| l.detail.starts_with("Size L ")).map(|l| l.qty.to_string());
        check(qty_l.as_deref() == Some("1"), &format!("and leaves L's line as it was ({qty_l:?})"), f);
        s.invoke_search_changed("jockey 20 l".into());
        check(s.get_results().row_count() == 1 && s.get_results().row_data(0).is_some_and(|r| r.sizes == 1), "words down to one size list it as that size, to add at once", f);
    }
    s.invoke_search_changed("89010000".into());
    check(s.get_results().row_count() == 0, "eight digits are a barcode being scanned, not searched", f);
    let b = ui.global::<crate::Bill>();
    b.invoke_search_changed("20".into());
    let on_bill = (0..b.get_results().row_count()).filter_map(|i| b.get_results().row_data(i)).filter(|r| r.name.contains("US 20")).count();
    check(on_bill == 2 && b.get_result_index() == -1, &format!("New bill finds it too, with no row chosen so Enter still scans ({on_bill}, {})", b.get_result_index()), f);
    b.invoke_search_changed("".into());

    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan(m.barcode.clone().into());
    s.invoke_edit_line(0, "tag".into(), "2".into());
    s.invoke_edit_line(0, "qty".into(), "5".into());
    s.invoke_edit_line(0, "rate".into(), "260".into());
    let slots = |s: &Stock| s.get_lines().row_data(0).map(|r| r.slots.to_string()).unwrap_or_default();
    check(slots(&s) == "0 of 5", &format!("Code on each piece gives the M line a slot a piece, none of 5 scanned ({})", slots(&s)), f);
    check(s.get_lines().row_data(0).is_some_and(|r| r.tag == 2), "the line on screen shows that choice", f);
    s.invoke_open_tags(0);
    check(s.get_pc_open() && s.get_pc_tag() == 2 && s.get_pc_slots().row_count() == 5, "Tags opens with one slot per piece", f);
    for code in ["8901000000101", "8901000000202", "8901000000202", "8901000000303"] {
        s.invoke_pc_scan(code.into());
    }
    check(s.get_pc_count() == "4 of 5" && s.get_pc_error().is_empty(), &format!("four pieces scanned, two the same colour ({}, {})", s.get_pc_count(), s.get_pc_error()), f);
    s.invoke_pc_scan("8901000000505".into());
    check(s.get_pc_error().contains("US 20 · L") && s.get_pc_error().contains("not this item") && s.get_pc_count() == "4 of 5", &format!("a barcode on the L is refused, naming it ({})", s.get_pc_error()), f);
    s.invoke_pc_scan("8901000000404".into());
    s.invoke_pc_scan("8901000000606".into());
    let qty = s.get_lines().row_data(0).map(|r| r.qty.to_string()).unwrap_or_default();
    check(qty == "6" && s.get_pc_count() == "6 of 6", &format!("a sixth piece scanned makes the quantity 6 ({qty}, {})", s.get_pc_count()), f);
    s.invoke_pc_clear(5);
    s.invoke_edit_line(0, "qty".into(), "5".into());
    s.set_pc_open(false);
    check(slots(&s) == "5 of 5", &format!("the line shows 5 of 5 ({})", slots(&s)), f);
    s.set_supplier_no("PB-1".into());
    s.invoke_review();
    s.invoke_post();
    check(s.get_error().is_empty(), &format!("the bill goes into stock ({})", s.get_error()), f);
    let st = c.store.borrow();
    let sells: Vec<_> = ["8901000000101", "8901000000202", "8901000000303", "8901000000404"].iter().map(|x| st.find_by_code(x).ok().flatten().map(|v| v.variant_id)).collect();
    check(sells.iter().all(|x| *x == Some(m.variant_id)), "every piece's barcode sells US 20 M", f);
    check(st.variant(m.variant_id).map(|v| v.on_hand).ok() == Some(Qty::units(5)), "the 5 pieces are 5 of US 20 M", f);
    drop(st);

    // The next bill: a known code scanned goes on its size as their code.
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan("8901000000202".into());
    let chosen = s.get_lines().row_data(0).map(|r| (r.tag, r.one.to_string())).unwrap_or_default();
    check(chosen == (1, "8901000000202".to_string()), &format!("a known barcode on the next bill goes on its line as their code ({chosen:?})"), f);
    s.invoke_delete_draft();

    // The counter sells the size by any of them.
    go(c, "bill");
    let b = ui.global::<crate::Bill>();
    b.invoke_scan("8901000000303".into());
    let row = b.get_rows().row_data(0).map(|r| r.name.to_string()).unwrap_or_default();
    check(row.contains("US 20"), &format!("the counter finds US 20 M by a piece's barcode ({row})"), f);
    b.invoke_new_bill();

    // Edit product lists the size's barcodes and takes off a mistaken one.
    let p = ui.global::<Products>();
    p.invoke_open_codes(m.variant_id as i32);
    check(p.get_bc_codes().row_count() == 5, &format!("Edit lists the size's own code and the four brand codes ({})", p.get_bc_codes().row_count()), f);
    p.invoke_remove_code("8901000000404".into());
    check(p.get_bc_codes().row_count() == 4 && c.store.borrow().find_by_code("8901000000404").ok().flatten().is_none(), "a mistaken barcode comes off", f);
    p.invoke_remove_code(m.barcode.clone().into());
    check(p.get_bc_error().contains("own code"), "the size's own code stays", f);
    p.set_bc_open(false);
    go(c, "stock");
    one_code_and_qr(c, &m, &l, f);
}

/// Chooses our tag on every vendor bill line not chosen yet, as the shop does before adding it.
fn our_tags(s: &Stock) {
    for i in 0..s.get_lines().row_count() {
        if s.get_lines().row_data(i).is_some_and(|r| r.tag < 0) {
            s.invoke_edit_line(i as i32, "tag".into(), "0".into());
        }
    }
}

/// One code for all the pieces, and makers' QR codes (the owner, 2026-11-29: chosen on
/// purpose; "I cannot register the QR code"): warned until chosen and scanned; a long web
/// address goes in, sells at the counter, and an unknown one is offered to keep; a second
/// code scanned means a code on each; a new item from a scanned code keeps it on its line.
fn one_code_and_qr(c: &Shared, m: &retail_store::catalog::VariantInfo, l: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    eprintln!("selftest: one code for all, and QR codes");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let row = |s: &Stock, i: usize| s.get_lines().row_data(i).unwrap_or_default();
    go(c, "stock");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("QR-1".into());
    s.invoke_add_item(l.variant_id as i32);
    s.invoke_edit_line(0, "qty".into(), "10".into());
    s.invoke_edit_line(0, "rate".into(), "260".into());
    check(row(&s, 0).tag == -1, "a new line has nothing chosen", f);
    s.invoke_edit_line(0, "tag".into(), "1".into());
    s.invoke_review();
    check(!s.get_review_open() && s.get_error().contains("scan the barcode or QR code"), &format!("their code chosen but not scanned is warned about ({})", s.get_error()), f);
    let url = "https://qr.example.in/garment/8901000000606?size=L&colour=NAVY%20BLUE&batch=2026-11";
    // The Tags window (the user, 2026-12-22): a code on another item is refused there and the
    // window stays; the right one closes it and stands on the line.
    s.invoke_open_tags(0);
    s.invoke_pc_done("8901000000202".into());
    check(s.get_pc_open() && s.get_pc_error().contains("not this item") && row(&s, 0).one.is_empty(), &format!("a code on another item is refused in the Tags window ({})", s.get_pc_error()), f);
    s.invoke_pc_done(url.into());
    check(!s.get_pc_open() && row(&s, 0).one == url && !row(&s, 0).wanted, "Done closes it with their code on the line", f);
    s.invoke_open_tags(0);
    check(s.get_pc_tag() == 1 && s.get_pc_one() == url, "opened again, it holds the code to change", f);
    s.invoke_pc_choose(0);
    s.invoke_pc_done("".into());
    check(!s.get_pc_open() && row(&s, 0).tag == 0, "Our tag chosen there changes the line", f);
    s.invoke_open_tags(0);
    s.invoke_pc_choose(1);
    s.invoke_pc_done(url.into());
    s.invoke_review();
    s.invoke_post();
    let owner = c.store.borrow().find_by_code(url).ok().flatten().map(|v| v.variant_id);
    check(s.get_error().is_empty() && owner == Some(l.variant_id), &format!("a long QR web address goes into stock on the size ({})", s.get_error()), f);

    go(c, "bill");
    let b = ui.global::<Bill>();
    b.invoke_clear();
    b.invoke_scan(format!("{url}\r\n").into());
    check(b.get_rows().row_count() == 1, "the counter sells the size by its QR code", f);
    b.invoke_clear();
    b.invoke_scan("https://qr.example.in/garment/new-one?x=1".into());
    check(b.get_unknown_open(), "a QR code not on any item is offered to be kept", f);
    b.set_unknown_open(false);

    go(c, "stock");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan("8901000000101".into());
    s.invoke_scan("8901000000202".into());
    check(row(&s, 0).tag == 2 && row(&s, 0).slots == "2 of 2" && m.variant_id > 0, &format!("a second code scanned means a code on each piece ({} {})", row(&s, 0).tag, row(&s, 0).slots), f);
    s.invoke_remove_line(0);

    // A new item for a barcode the bill could not find keeps it on its line.
    s.invoke_scan("8901999999990".into());
    s.invoke_add_new_item();
    let p = ui.global::<Products>();
    p.invoke_start_empty();
    p.set_item("Vest".into());
    p.invoke_detail_picked(crate::lists::ITEM, "Vest".into());
    brand_and_model(c, &p, "Jockey", "US 30");
    p.invoke_detail_picked(crate::lists::SIZES, "M".into());
    p.set_price("399".into());
    p.set_cost("250".into());
    p.invoke_build_matrix();
    p.invoke_edit_draft(0, "qty".into(), "3".into());
    p.invoke_save();
    check(p.get_error().is_empty() && row(&s, 0).tag == 1 && row(&s, 0).one == "8901999999990", &format!("the new item's line has the scanned barcode on it ({}, {:?})", p.get_error(), (row(&s, 0).tag, row(&s, 0).one)), f);
    s.invoke_delete_draft();
}

/// Selling price, margin, and the vendor's codes on vendor bill lines (B3): the price now
/// shows until a new one is typed, the owner sees the margin or the safe price a line is
/// below, the review says which prices change, adding to stock sets them, and the vendor's
/// code finds the item on their next bill, filled in on the line.
fn bill_line_prices(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: selling price and the vendor's code on bill lines");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let Some(jacket) = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().find(|v| v.size == "M") else {
        return check(false, "the jacket made on the vendor bill is there", f);
    };
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("M-9".into());
    s.invoke_add_item(jacket.variant_id as i32);
    s.invoke_edit_line(0, "rate".into(), "1100".into());
    let row = |s: &Stock| s.get_lines().row_data(0).unwrap_or_default();
    check(row(&s).price_now == "1999" && row(&s).sell.is_empty(), "the line shows the price now until a new one is typed", f);
    check(row(&s).margin.ends_with("margin") && !row(&s).below, &format!("the owner sees the margin ({})", row(&s).margin), f);
    s.invoke_edit_line(0, "rate".into(), "2000".into());
    check(row(&s).below && row(&s).margin.starts_with("Below safe"), &format!("a rate that leaves the price below the safe price is flagged ({})", row(&s).margin), f);
    s.invoke_edit_line(0, "rate".into(), "1100".into());
    s.invoke_edit_line(0, "sell".into(), "2199".into());
    s.invoke_edit_line(0, "code".into(), "DJ-44".into());
    our_tags(&s);
    s.invoke_review();
    check(s.get_review_text().contains("selling price changes on 1 item"), "the review says which prices change", f);
    s.invoke_post();
    // With older pieces in the shop the new ones go on a row of their own (PRD §28): the
    // older pieces keep their price, the size's current row has the new one.
    let older = c.store.borrow().variant(jacket.variant_id).ok();
    let now = older.as_ref().and_then(|v| v.newer_id).and_then(|id| c.store.borrow().variant(id).ok()).or(older.clone());
    let held = jacket.on_hand > Qty::ZERO;
    check(s.get_error().is_empty() && now.as_ref().is_some_and(|v| v.price == Paise::from_rupees(2_199)), &format!("adding to stock sets the new price ({})", s.get_error()), f);
    check(!held || older.as_ref().is_some_and(|v| v.price == jacket.price && v.newer_id.is_some()), "the older pieces keep their price on their own row", f);
    let new_id = now.as_ref().map_or(jacket.variant_id, |v| v.variant_id);
    let waiting = c.store.borrow().tags_to_print().unwrap_or_default();
    check(waiting.iter().any(|t| t.variant_id == new_id && t.qty == Qty::units(1)), "adding to stock lines up a tag for each piece received", f);
    go(c, "stock");
    check(s.get_tags_waiting().contains("wait"), "Add stock offers Print tags", f);
    // A brand's barcode on the pieces: the line starts with no tags.
    let _ = c.store.borrow_mut().attach_barcode(&c.actor(), jacket.variant_id, "8901030865278");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan("8901030865278".into());
    check(s.get_lines().row_count() == 1 && row(&s).tag == 1 && row(&s).one == "8901030865278", "scanning the maker's barcode chooses their code and keeps it", f);
    s.invoke_edit_line(0, "tag".into(), "0".into());
    s.invoke_remove_line(0);
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.invoke_scan("dj 44".into());
    check(s.get_lines().row_count() == 1 && row(&s).code == "DJ-44" && row(&s).name.contains("Jacket"), "the vendor's code finds the item on their next bill, with the code on the line", f);
    s.invoke_remove_line(0);
}

/// A discount on the whole vendor bill (the user, 2026-12-06): typed as rupees or a
/// percentage, off the value before GST, shared over the lines so each line's own cost is
/// after it; kept with the draft as typed, said in the check, and shown on the bill in stock.
fn whole_bill_discount(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: a discount on the whole vendor bill");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let Some(jacket) = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().find(|v| v.size == "M") else {
        return check(false, "the jacket is there for the bill discount", f);
    };
    go(c, "stock-new");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("M-12".into());
    s.invoke_add_item(jacket.variant_id as i32);
    s.invoke_edit_line(0, "qty".into(), "2".into());
    s.invoke_edit_line(0, "rate".into(), "1000".into());
    s.invoke_edit_line(0, "gst".into(), "5".into());
    let set = |text: &str| {
        s.set_bill_discount(text.into());
        s.invoke_edit_line(-1, "billdisc".into(), text.into());
    };
    set("10%");
    let rs = |r: i64| crate::fmt::money(Paise::from_rupees(r));
    check(s.get_bill_off() == rs(200) && s.get_taxable() == rs(1_800) && s.get_gst() == rs(90), &format!("10% off the whole bill comes off before GST ({} off, {} before GST, {} GST)", s.get_bill_off(), s.get_taxable(), s.get_gst()), f);
    let row = s.get_lines().row_data(0).unwrap_or_default();
    check(row.our_cost.contains("900") || row.our_cost.contains("945"), &format!("the line's own cost is after the bill's discount ({})", row.our_cost), f);
    set("two");
    check(s.get_error().contains("not an amount or a percentage") && s.get_total() == "–", &format!("a discount that is not a number is named ({})", s.get_error()), f);
    set("150");
    check(s.get_bill_off() == rs(150) && s.get_taxable() == rs(1_850), "a discount in rupees comes off as typed", f);
    our_tags(&s);
    s.invoke_save_draft();
    let draft = c.store.borrow().purchase_bills(Some("draft")).unwrap_or_default().into_iter().find(|b| b.supplier_bill_no == "M-12");
    let Some(draft) = draft else { return check(false, "the draft with a bill discount was saved", f) };
    s.invoke_new_bill();
    check(s.get_bill_discount().is_empty(), "a new bill starts with no discount on the whole bill", f);
    s.invoke_open_bill(draft.id as i32);
    check(s.get_bill_discount() == "150" && s.get_bill_off() == rs(150), &format!("the draft opens with its discount as typed ({})", s.get_bill_discount()), f);
    s.invoke_review();
    check(s.get_review_open() && s.get_review_text().contains("discount on the whole bill") && s.get_review_text().contains("150"), "the check says the discount on the whole bill", f);
    s.invoke_post();
    let total = c.store.borrow().purchase_bill_view(draft.id).map(|v| (v.status, v.bill_discount, v.total)).ok();
    check(total.as_ref().is_some_and(|(st, off, t)| st == "posted" && *off == Paise::from_rupees(150) && *t == Paise::from_rupees(1_850) + Paise(9_250)), &format!("the bill goes into stock after the discount ({total:?})"), f);
    s.invoke_open_bill(draft.id as i32);
    check(s.get_vb_open() && s.get_vb_totals().starts_with("Discount on the bill"), &format!("the bill in stock shows its discount ({})", s.get_vb_totals()), f);
    s.set_vb_open(false);
    check(c.store.borrow().books_balance().unwrap_or(false), "the books balance after a bill with a discount on the whole bill", f);
}

/// A new selling price on a vendor bill, an item's sizes added up, and the screen size (the
/// user, 2026-12-06): the MRP moves with the price; pieces already in the shop keep their
/// price and the new ones are kept apart, each price its own choice on both bills; an item's
/// sizes stay together with their total under the last; Screen size is kept for the shop.
fn new_prices_and_item_totals(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: new prices kept apart, item totals, and screen size");
    let ui = c.ui();
    let s = ui.global::<Stock>();
    let owner = c.actor();
    use retail_store::details::Detail;
    let made = {
        let mut st = c.store.borrow_mut();
        for (d, v) in [(Detail::Brand, "Comfy"), (Detail::Item, "Brief"), (Detail::Model("Comfy".into()), "C 4"), (Detail::Size, "S"), (Detail::Size, "M"), (Detail::Size, "L")] {
            let _ = st.add_detail_value(&owner, d, v);
        }
        let input = retail_store::catalog::ProductInput {
            item: "Brief".into(),
            model: "C 4".into(),
            brand: "Comfy".into(),
            kind: retail_store::catalog::ProductKind::Garment,
            hsn: "610711".into(),
            unit: "PCS".into(),
            variants: ["S", "M", "L"].iter().map(|z| retail_store::catalog::VariantInput { size: (*z).into(), price: Paise::from_rupees(359), mrp: Paise::from_rupees(359), ..Default::default() }).collect(),
            ..Default::default()
        };
        st.create_product(&owner, &input).and_then(|pid| st.product_variants(pid))
    };
    let Ok(v) = made else { return check(false, &format!("Comfy Brief C 4 made ({:?})", made.err()), f) };
    let (small, medium, large) = (v[0].clone(), v[1].clone(), v[2].clone());
    let other = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().find(|v| v.size == "M");
    let row = |i: usize| s.get_lines().row_data(i).unwrap_or_default();

    // An item's sizes stay together, with all of them added up under the last.
    go(c, "stock-new");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("NP-1".into());
    s.invoke_add_item(small.variant_id as i32);
    if let Some(o) = &other {
        s.invoke_add_item(o.variant_id as i32);
    }
    s.invoke_add_item(medium.variant_id as i32);
    check(row(1).detail.contains("Size M") && row(0).detail.contains("Size S"), "a size of an item already on the bill goes after its other sizes", f);
    for i in 0..2 {
        s.invoke_edit_line(i, "qty".into(), "4".into());
        s.invoke_edit_line(i, "rate".into(), "200".into());
    }
    if other.is_some() {
        s.invoke_edit_line(2, "rate".into(), "1100".into());
    }
    check(row(1).item_total.starts_with("All sizes of") && row(1).item_total.contains("8 pieces") && row(0).item_total.is_empty(), &format!("under the item's last size, all its sizes added up ({})", row(1).item_total), f);
    if other.is_some() {
        s.invoke_remove_line(2);
    }
    our_tags(&s);
    s.invoke_review();
    s.invoke_post();
    let held = c.store.borrow().variant(medium.variant_id).map(|v| v.on_hand).unwrap_or(Qty::ZERO);
    check(s.get_error().is_empty() && held == Qty::units(4), &format!("the first bill puts 4 of each size in the shop ({})", s.get_error()), f);

    // A new price with pieces in the shop: the new pieces are kept apart, at the new MRP too.
    go(c, "stock-new");
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_supplier_no("NP-2".into());
    s.invoke_add_item(medium.variant_id as i32);
    s.invoke_add_item(large.variant_id as i32);
    s.invoke_edit_line(0, "qty".into(), "6".into());
    s.invoke_edit_line(0, "rate".into(), "220".into());
    s.invoke_edit_line(0, "sell".into(), "399".into());
    s.invoke_edit_line(1, "rate".into(), "220".into());
    s.invoke_edit_line(1, "sell".into(), "399".into());
    check(row(0).price_note.contains("kept apart") && row(0).price_note.contains("4 in the shop stay at ₹359"), &format!("the line says the new pieces are kept apart ({})", row(0).price_note), f);
    // L has none in the shop yet, so its price changes on the same row.
    let large_now = c.store.borrow().variant(large.variant_id).map(|v| v.on_hand).unwrap_or(Qty::ZERO);
    if large_now.is_zero() {
        check(row(1).price_note == "Price and MRP become ₹399", &format!("with none in the shop the price and MRP change together ({})", row(1).price_note), f);
    }
    our_tags(&s);
    s.invoke_review();
    let text = s.get_review_text().to_string();
    check(text.contains("the 6 new pieces sell at ₹399 (MRP ₹399) with new tags; the 4 older pieces stay at ₹359 until sold"), &format!("the check says which pieces sell at which price ({text})"), f);
    s.invoke_post();
    let older = c.store.borrow().variant(medium.variant_id).ok();
    let newer = older.as_ref().and_then(|v| v.newer_id).and_then(|id| c.store.borrow().variant(id).ok());
    check(
        older.as_ref().is_some_and(|v| v.price == Paise::from_rupees(359) && v.on_hand == Qty::units(4))
            && newer.as_ref().is_some_and(|n| n.price == Paise::from_rupees(399) && n.mrp == Paise::from_rupees(399) && n.on_hand == Qty::units(6))
            && newer.as_ref().zip(older.as_ref()).is_some_and(|(n, o)| n.barcode != o.barcode && !n.barcode.is_empty()),
        &format!("the older pieces keep ₹359 and the new ones sell at ₹399 with a code of their own ({:?})", newer.as_ref().map(|n| (n.price, n.on_hand))),
        f,
    );
    let Some(newer) = newer else { return };

    // Each price is its own choice on the next vendor bill.
    s.invoke_new_bill();
    s.set_vendor_index(0);
    s.set_search("comfy brief".into());
    s.invoke_search_changed("comfy brief".into());
    let found = s.get_results().row_data(0).unwrap_or_default();
    check(found.detail.contains("M: 4 at ₹359, 6 at ₹399"), &format!("the item found says how many pieces of M are at each price ({})", found.detail), f);
    s.invoke_pick_item(0);
    let picks: Vec<crate::SizePick> = s.get_sz_rows().iter().collect();
    check(
        picks.iter().any(|p| p.size == "M · ₹399") && picks.iter().any(|p| p.size == "M · ₹359" && p.stock == "4" && p.detail.starts_with("Older price")),
        &format!("Which sizes has M at each price ({:?})", picks.iter().map(|p| p.size.to_string()).collect::<Vec<_>>()),
        f,
    );
    s.set_sz_open(false);
    s.set_search("".into());
    s.invoke_search_changed("".into());
    s.invoke_add_item(newer.variant_id as i32);
    check(row(0).price_note == "In the shop: 4 at ₹359 · 6 at ₹399", &format!("a line of a size at two prices says how many pieces are at each ({})", row(0).price_note), f);
    s.invoke_edit_line(0, "sell".into(), "429".into());
    check(row(0).price_note.contains("kept apart: in the shop 4 at ₹359 · 6 at ₹399 stay at their prices"), &format!("a third price keeps both in the shop at theirs ({})", row(0).price_note), f);
    s.invoke_remove_line(0);

    // On the counter too, each price is a row of its own; a scan finds its exact row.
    let b = ui.global::<Bill>();
    go(c, "bill");
    b.invoke_search_changed("comfy brief".into());
    let rows: Vec<crate::SearchRow> = b.get_results().iter().collect();
    check(
        rows.iter().any(|r| r.id == newer.variant_id as i32 && r.price.contains("399")) && rows.iter().any(|r| r.id == medium.variant_id as i32 && r.detail.contains("Older price")),
        "New bill's search lists M at each price, the older one said so",
        f,
    );
    b.invoke_search_changed("".into());
    b.invoke_pick_result(medium.variant_id as i32);
    let line = b.get_rows().row_data(0).unwrap_or_default();
    check(line.note == "4 at ₹359 · 6 at ₹399" && !line.warn, &format!("the bill line says how many pieces are at each price ({})", line.note), f);
    b.invoke_clear();
    let scanned = c.store.borrow().find_by_code(&medium.barcode).ok().flatten();
    check(medium.barcode.is_empty() || scanned.is_some_and(|v| v.variant_id == medium.variant_id), "an older tag still scans to its own pieces", f);

    // The product page lists the older pieces, not to be priced again.
    open_detail(c, small.product_id);
    let p = ui.global::<Products>();
    let shown: Vec<crate::VariantRow> = p.get_variants().iter().collect();
    check(shown.iter().filter(|r| r.older).count() == 1 && shown.iter().position(|r| r.older) == shown.iter().position(|r| r.id == newer.variant_id as i32).map(|i| i + 1), "the product page shows the older price under its size", f);
    let again = c.store.borrow_mut().update_variant_price(&owner, medium.variant_id, Paise::from_rupees(399), Paise::from_rupees(399));
    check(again.is_err_and(|e| e.to_string().contains("older price")), "the older pieces' price cannot be changed", f);

    // Edit product lists each price of a size, which pieces it is and since when (the user,
    // 2026-12-06): the price now is changed there, the older price only shown, and the keys
    // go past it.
    p.invoke_edit_product();
    let drafts: Vec<crate::VariantDraft> = p.get_drafts().iter().collect();
    let at = |id: i64| drafts.iter().position(|d| d.id == id as i32);
    let pieces = |id: i64| c.store.borrow().variant(id).map(|v| v.on_hand.to_string()).unwrap_or_default();
    let pair = at(newer.variant_id).zip(at(medium.variant_id));
    check(
        p.get_has_older()
            && pair.is_some_and(|(n, o)| {
                o == n + 1
                    && !drafts[n].older
                    && drafts[n].which.starts_with("Price now, since ")
                    && drafts[n].in_shop.as_str() == pieces(newer.variant_id)
                    && drafts[o].older
                    && drafts[o].which.starts_with("Older price, since ")
                    && drafts[o].in_shop.as_str() == pieces(medium.variant_id)
                    && drafts[o].price == "₹359"
            }),
        &format!("Edit product lists M at each price with its date and pieces ({:?})", drafts.iter().map(|d| (d.size.to_string(), d.which.to_string(), d.in_shop.to_string(), d.price.to_string())).collect::<Vec<_>>()),
        f,
    );
    check(
        pair.is_some_and(|(n, o)| match drafts.get(o + 1) {
            Some(next) => drafts[n].down == (o + 1) as i32 && next.up == n as i32,
            None => drafts[n].down == -1,
        }),
        "the keys go from the price now to the next line, past the older price",
        f,
    );
    if let Some((n, _)) = pair {
        p.invoke_edit_draft(n as i32, "price".into(), "409".into());
        p.invoke_edit_draft(n as i32, "mrp".into(), "409".into());
    }
    p.invoke_save();
    let (new_price, old_price) = (c.store.borrow().variant(newer.variant_id).map(|v| v.price).ok(), c.store.borrow().variant(medium.variant_id).map(|v| v.price).ok());
    check(
        p.get_error().is_empty() && new_price == Some(Paise::from_rupees(409)) && old_price == Some(Paise::from_rupees(359)),
        &format!("saving changes the price now only; the older pieces stay at ₹359 ({} {new_price:?} {old_price:?})", p.get_error()),
        f,
    );
    check(c.store.borrow().books_balance().unwrap_or(false) && c.store.borrow().stock_reconciles().is_ok_and(|(a, b)| a == b), "the books balance and stock reconciles with two prices of a size", f);

    // Screen size, kept for the whole shop.
    go(c, "settings");
    let a = ui.global::<crate::Admin>();
    a.invoke_zoom_changed(0);
    check(c.store.borrow().setting("ui.zoom").ok().flatten().as_deref() == Some("80"), "Screen size Smallest is kept for the shop as 80%", f);
    a.invoke_zoom_changed(2);
    crate::admin::refresh_settings(c);
    check(c.store.borrow().setting("ui.zoom").ok().flatten().as_deref() == Some("100") && a.get_zoom() == 2, "Screen size back to Normal", f);
}

/// Expense receipts (PRD §15): attached on Money's Record an expense and kept when it is
/// saved, seen again from Reports → Books → Expenses (a head opens to its expenses, an
/// expense to its receipts) and from today's list on Money, where the owner adds another.
fn expense_receipts(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: expense receipts");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let s = ui.global::<Stock>();
    let dir = std::env::temp_dir().join("local-retail-selftest").join("receipts");
    let _ = std::fs::create_dir_all(&dir);
    let photo = dir.join("BESCOM November.jpg");
    let pdf = dir.join("Rent receipt.pdf");
    let _ = std::fs::write(&photo, crate::demo::sample_bill_photo(7));
    let _ = std::fs::write(&pdf, crate::demo::sample_bill_pdf("Rent receipt November"));
    go(c, "money");
    let head = retail_store::money::EXPENSE_HEADS.iter().position(|(code, _)| *code == retail_domain::accounting::acct::ELECTRICITY).unwrap_or(0);
    a.set_exp_head(head as i32);
    a.set_exp_amount("2340".into());
    a.set_exp_mode(1);
    a.set_exp_note("November".into());
    crate::bill_files::receipts_add(c, std::slice::from_ref(&photo));
    check(a.get_exp_files().row_count() == 1, "a receipt is attached before saving the expense", f);
    a.invoke_save_expense();
    let today = retail_store::clock::today();
    let saved = c.store.borrow().expenses(today, today, Some("Electricity")).unwrap_or_default();
    check(saved.first().is_some_and(|e| e.files == 1 && e.note == "November") && a.get_exp_files().row_count() == 0, "saving the expense keeps its receipt with it", f);
    let Some(id) = saved.first().map(|e| e.id) else { return };
    go(c, "reports");
    a.set_report(8);
    a.set_r_book(3);
    crate::admin::show_all(&a);
    a.set_period(0);
    a.invoke_report_changed();
    check(a.get_r_drill(), "each head opens to its expenses", f);
    let rows = a.get_r_rows();
    let at = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Electricity").map(|r| r.id);
    a.invoke_r_open(at.unwrap_or(-1));
    let rows = a.get_r_rows();
    let line = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.id as i64 == id);
    check(line.is_some_and(|r| r.title == "November" && r.sub == "Receipt kept") && a.get_r_back() == "All expenses", "the head lists its expenses with which keep a receipt", f);
    a.invoke_r_open(id as i32);
    check(s.get_vb_open() && s.get_vb_expense() && s.get_vb_files().row_count() == 1 && s.get_vb_title().contains("Electricity"), "an expense opens to its receipt", f);
    s.set_vb_open(false);
    crate::admin::show_all(&a);
    go(c, "money");
    a.invoke_pay_open(id as i32);
    check(s.get_vb_open() && s.get_vb_can_change(), "today's list opens the expense for the owner", f);
    crate::bill_files::bill_add_paths(c, std::slice::from_ref(&pdf));
    check(c.store.borrow().expense_files(id).map(|v| v.len()).unwrap_or(0) == 2 && s.get_vb_files().row_count() == 2, "the owner adds another receipt later", f);
    s.set_vb_open(false);

    // The year's files for the accountant: in the year-end pack's Bills and receipts folder,
    // named by date, vendor or expense, and bill number.
    let years = crate::year_pack::shop_years(&c.store.borrow());
    let Some(year) = years.first() else { return };
    match crate::year_pack::build(&c.store.borrow(), year) {
        Ok(pack) => {
            let day = retail_store::clock::fmt_date(today);
            let bills: Vec<&str> = pack.files.iter().map(|(n, _)| n.as_str()).filter(|n| n.starts_with("Bills and receipts/")).collect();
            check(
                bills.contains(&format!("Bills and receipts/{day} Electricity November.jpg").as_str()) && bills.contains(&format!("Bills and receipts/{day} Electricity November.pdf").as_str()),
                &format!("the year-end pack carries each receipt named by date and expense ({} files)", bills.len()),
                f,
            );
            check(bills.iter().any(|n| n.ends_with(" KANCHI SILKS M-2.jpg")), &format!("and the vendor bills' photos named by date, vendor, and bill number ({bills:?})"), f);
            let readme = pack.files.first().map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            check(readme.contains("Bills and receipts (folder)"), "the read-me lists the folder", f);
            let dir = std::env::temp_dir().join("local-retail-selftest").join("year-pack");
            let _ = std::fs::remove_dir_all(&dir);
            let written = crate::year_pack::write(&dir, &pack).map(|d| d.join("Bills and receipts").read_dir().map(|r| r.count()).unwrap_or(0)).unwrap_or(0);
            check(written == bills.len(), "saving writes them in their own folder", f);
        }
        Err(e) => check(false, &format!("the year-end pack with bills: {e}"), f),
    }
}

/// Price lists (PRD §12): none at first; the owner makes Wholesale in Settings, puts a customer
/// on it from their page, and the counter gives that customer the list's price, named on the
/// line; stopping it gives the usual price again.
fn price_lists(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: price lists");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let crm = ui.global::<crate::Crm>();
    let b = ui.global::<Bill>();
    go(c, "settings");
    check(a.get_pl_rows().row_count() == 0, "the shop starts with no price list", f);
    a.set_pl_name("Wholesale".into());
    a.set_pl_off("10".into());
    a.invoke_pl_save();
    let row = a.get_pl_rows().row_data(0);
    check(a.get_pl_error().is_empty() && row.as_ref().is_some_and(|r| r.title == "Wholesale" && r.a == "10% off" && r.tag == "On"), &format!("the owner makes a price list ({})", a.get_pl_error()), f);
    let Some(list) = row.map(|r| r.id as i64) else { return };
    let user = c.actor();
    let customer = c.store.borrow_mut().save_customer(&user, None, &retail_store::parties::CustomerInput { name: "Selftest Traders".into(), phone: "9822200001".into(), ..Default::default() });
    let Ok(customer) = customer else { return check(false, "a customer for the price list", f) };
    ui.global::<People>().invoke_open_customer(customer as i32);
    crm.invoke_edit_details();
    check(crm.get_ed_lists().row_count() == 2 && crm.get_ed_list() == 0, "the customer's details offer the price list", f);
    crm.set_ed_list(1);
    crm.invoke_save_details();
    check(c.store.borrow().customer_price_list(customer).ok().flatten().is_some_and(|l| l.0 == list), "Edit details puts the customer on Wholesale", f);
    // The jacket has a cost from its vendor bill, so its list price can be checked.
    let Some(jacket) = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().find(|v| v.size == "M") else { return };
    go(c, "bill");
    b.invoke_new_bill();
    b.invoke_scan(jacket.sku.clone().into());
    b.set_cust_phone("9822200001".into());
    b.invoke_customer_phone_changed("9822200001".into());
    b.invoke_customer_save();
    let note = b.get_rows().row_data(0).map(|r| r.note.to_string()).unwrap_or_default();
    check(note.starts_with("Wholesale price: ₹1,979.10 each"), &format!("the counter gives the customer the list price ({note})"), f);
    b.invoke_new_bill();
    let user = c.actor();
    let _ = c.store.borrow_mut().edit_price_list(&user, list, "Wholesale", 1_000, false);
    go(c, "offers");
    check(a.get_pl_rows().row_data(0).is_some_and(|r| r.tag == "Stopped"), "a stopped list says so", f);
}

/// Size curves (PRD §24 Phase 3): Bought against sold by category, one category opened, then
/// its sizes: which sizes sold, with each size's numbers adding up to the category's.
fn size_curves(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: sizes that sell");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    go(c, "reports");
    a.set_report(0);
    a.set_r_sales(crate::admin::S_BOUGHT);
    a.set_period(crate::admin::P_YEAR);
    a.set_r_cut(retail_store::cuts::ItemCut::Name.index(&[]));
    crate::admin::show_all(&a);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let groups: Vec<_> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).collect();
    let Some(first) = groups.iter().find(|r| r.id >= 0).cloned() else { return check(false, "Bought against sold by item name has an item to open", f) };
    a.invoke_r_open(first.id);
    let items = a.get_r_rows().row_count();
    a.set_r_cut(retail_store::cuts::ItemCut::Size.index(&[]));
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let sizes: Vec<_> = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).collect();
    check(items > 0 && !sizes.is_empty() && a.get_r_h_title() == "Size" && a.get_r_summary().contains(&first.title.to_string()), &format!("an opened category shows its sizes ({} sizes of {})", sizes.len(), first.title), f);
    crate::admin::show_all(&a);
}

/// Multi-buy (Promotion PRD §5.2): a sale planned with "When buying at least 2" says so, and
/// the counter gives it only once the bill has two of its pieces.
fn multi_buy(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: multi-buy");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    let b = ui.global::<Bill>();
    let Some(jacket) = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().find(|v| v.size == "M") else { return };
    go(c, "settings");
    p.invoke_plan();
    p.set_name("Two jackets".into());
    p.set_off_value("5".into());
    p.set_min_pieces("x".into());
    p.set_scope_kind(0);
    p.invoke_scope_changed();
    p.invoke_approve();
    check(p.get_open() && p.get_error().contains("Buy at least"), &format!("a wrong number of pieces is refused ({})", p.get_error()), f);
    p.set_min_pieces("2".into());
    p.invoke_changed();
    p.invoke_approve();
    let rows = p.get_rows();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Two jackets");
    check(!p.get_open() && row.as_ref().is_some_and(|r| r.sub.contains("when buying 2 or more")), "the sale says it needs two pieces", f);
    go(c, "bill");
    b.invoke_new_bill();
    b.invoke_scan(jacket.sku.clone().into());
    let note = b.get_rows().row_data(0).map(|r| r.note.to_string()).unwrap_or_default();
    check(note.starts_with("Two jackets: buy 2 or more for 5% off (1 on this bill)"), &format!("one piece is not enough, and the counter says so ({note})"), f);
    b.invoke_new_bill();
    // Two pieces (more than the one in stock, so checked as the counter would price them).
    let line = retail_store::sales::CartLine { variant_id: Some(jacket.variant_id), description: jacket.display_name(), hsn: jacket.hsn.clone(), is_service: false, unit_price: jacket.price.0, qty: Qty::units(2).0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None };
    let notes = c.store.borrow().sales_on_bill(&retail_store::sales::Cart { lines: vec![line], ..Default::default() }).unwrap_or_default();
    check(notes.first().is_some_and(|n| n.note == "Two jackets: 5% off" && n.applied.is_some()), "two pieces bring the sale on", f);
    if let Some(r) = row {
        go(c, "settings");
        p.invoke_end(r.id);
    }

    // Buy 2 get 1 free: three jackets, the cheapest one free, spread as one share off each.
    go(c, "settings");
    p.invoke_plan();
    p.set_name("Jacket offer".into());
    p.set_off_kind(2);
    p.set_off_value("2".into());
    p.set_free_pieces("1".into());
    p.set_scope_kind(0);
    p.invoke_scope_changed();
    p.invoke_approve();
    let rows = p.get_rows();
    let offer = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Jacket offer");
    check(!p.get_open() && offer.as_ref().is_some_and(|r| r.sub.starts_with("Buy 2 get 1 free on anything (the cheapest free)")), &format!("the owner plans buy 2 get 1 free ({})", p.get_error()), f);
    let three = retail_store::sales::CartLine { variant_id: Some(jacket.variant_id), description: jacket.display_name(), hsn: jacket.hsn.clone(), is_service: false, unit_price: jacket.price.0, qty: Qty::units(3).0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None };
    let notes = c.store.borrow().sales_on_bill(&retail_store::sales::Cart { lines: vec![three], ..Default::default() }).unwrap_or_default();
    let given = notes.first().and_then(|n| n.applied.as_ref()).map(|a| a.amount);
    let price = c.store.borrow().variant(jacket.variant_id).map(|v| v.price).unwrap_or_default();
    check(given.is_some_and(|g| (g - price).abs() <= Paise(1)) && notes[0].note == "Jacket offer: buy 2 get 1 free", &format!("three jackets get one free ({given:?} of {price})"), f);
    if let Some(r) = offer {
        p.invoke_end(r.id);
    }

    // A spend threshold: one jacket is not enough for a ₹4,000 bill; two are.
    p.invoke_plan();
    p.set_name("Big bill".into());
    p.set_off_kind(0);
    p.set_off_value("5".into());
    p.set_min_spend("four thousand".into());
    p.set_scope_kind(0);
    p.invoke_scope_changed();
    p.invoke_approve();
    check(p.get_open() && p.get_error().contains("When the bill reaches"), "a wrong bill amount is refused", f);
    p.set_min_spend("4000".into());
    p.invoke_changed();
    // Try on a bill… before approving (Promotion PRD §6 step 9): one jacket is under the bill
    // amount and the line says so, three are over it; nothing is saved.
    let bills_before = c.store.borrow().conn().query_row("SELECT COUNT(*) FROM sales_invoices", [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
    p.invoke_try_bill(false);
    let line0 = |p: &crate::Promo| p.get_tb_lines().row_data(0).unwrap_or_default();
    crate::test_bill::add_item(c, &jacket);
    let one = p.get_tb_summary_kind() == "warning" && line0(&p).sub.contains("on bills with ₹4,000 or more");
    crate::test_bill::add_item(c, &jacket);
    crate::test_bill::add_item(c, &jacket);
    let three = p.get_tb_summary_kind() == "success" && p.get_tb_lines().row_count() == 1 && line0(&p).title.contains("× 3") && line0(&p).kind == "success";
    let bills_after = c.store.borrow().conn().query_row("SELECT COUNT(*) FROM sales_invoices", [], |r| r.get::<_, i64>(0)).unwrap_or(-2);
    check(
        p.get_tb_open() && one && three && bills_before == bills_after,
        &format!("the test bill shows the sale off one jacket and on three, saving nothing ({})", p.get_tb_summary()),
        f,
    );
    p.invoke_tb_remove(0);
    check(p.get_tb_lines().row_count() == 0 && p.get_tb_summary().is_empty(), "an item comes off the test bill", f);
    p.set_tb_open(false);
    p.invoke_approve();
    let rows = p.get_rows();
    let big = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Big bill");
    check(!p.get_open() && big.as_ref().is_some_and(|r| r.sub.contains("when the bill has ₹4,000 or more of it")), "the owner plans a sale for bills of ₹4,000 or more", f);
    let line = |n: i64| retail_store::sales::CartLine { variant_id: Some(jacket.variant_id), description: jacket.display_name(), hsn: jacket.hsn.clone(), is_service: false, unit_price: jacket.price.0, qty: Qty::units(n).0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None };
    let on = |n: i64| c.store.borrow().sales_on_bill(&retail_store::sales::Cart { lines: vec![line(n)], ..Default::default() }).unwrap_or_default().first().is_some_and(|x| x.applied.is_some());
    check(!on(1) && on(2), "one jacket is not enough for it, two are", f);
    if let Some(r) = big {
        p.invoke_end(r.id);
        // The end-of-sale review: how it went, and the owner's call on it.
        p.invoke_open_review(r.id);
        check(p.get_rv_open() && p.get_rv_title().starts_with("Big bill: how it went") && p.get_rv_verdict() == -1, "a sale that is over opens its review", f);
        p.invoke_rv_save();
        check(p.get_rv_error().starts_with("Choose"), "the review asks for a call before saving", f);
        p.set_rv_verdict(2);
        p.set_rv_note("Too few bills that big".into());
        p.invoke_rv_save();
        let rows = p.get_rows();
        let after = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|x| x.id == r.id);
        check(!p.get_rv_open() && after.is_some_and(|x| x.results.contains("Your call: Do not repeat: Too few bills that big")), "the owner's call shows on the sale", f);

        // Run again… (Promotion PRD §11.3): the same terms as a new sale from today, with the
        // owner's call from last time.
        p.invoke_again(r.id);
        check(
            p.get_open() && p.get_change_id() == 0 && p.get_name() == "Big bill" && p.get_min_spend() == "4000" && p.get_progress().contains("Last time you said: Do not repeat (Too few bills that big)"),
            &format!("Run again… opens the sale as a new one ({})", p.get_progress()),
            f,
        );
        p.invoke_approve();
        let rows = p.get_rows();
        let again = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|x| x.title == "Big bill" && x.id != r.id && x.state == "On now");
        check(!p.get_open() && again.is_some(), "it is approved as a new sale, the old one kept as it ran", f);

        // The same items on the same days: the plan says only one sale goes on a piece.
        p.invoke_plan();
        p.set_name("Jacket days".into());
        p.set_off_value("5".into());
        p.set_scope_kind(0);
        p.invoke_scope_changed();
        p.invoke_changed();
        check(p.get_check_kind() == "warning" && p.get_check().contains("Same items on the same days as Big bill"), &format!("a sale on the same items and days is pointed out ({})", p.get_check()), f);
        p.set_open(false);

        // The year's sales: both Big bills on the calendar, the new one on now.
        let cal = p.get_cal_rows();
        let bigs: Vec<_> = (0..cal.row_count()).filter_map(|i| cal.row_data(i)).filter(|x| x.title == "Big bill").collect();
        check(bigs.len() == 2 && bigs.iter().any(|x| x.kind == "success" && x.sub.starts_with("On now")) && p.get_cal_today() >= 0.0 && p.get_cal_months().row_count() == 12, "the year's sales show both on the calendar", f);
        if let Some(x) = again {
            p.invoke_end(x.id);
        }
    }
}

/// Combos (Promotion PRD §5.3): the planner shows each part's prices and costs, says a price
/// below the safe price does not make sense, suggests one that does, approves it, and the
/// counter gives the combo price once the bill has one of each.
fn combos(c: &Shared, f: &mut Vec<String>) {
    use retail_store::combos::PartKind;
    eprintln!("selftest: combos");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "settings");
    crate::combo_plan::plan(c, &[(PartKind::Item, "Kurti"), (PartKind::Item, "Jacket")], "100");
    check(p.get_cb_open() && p.get_cb_facts().row_count() == 2 && p.get_cb_name() == "Kurti + Jacket", "the combo planner shows each part", f);
    let advice: Vec<_> = (0..p.get_cb_advice().row_count()).filter_map(|i| p.get_cb_advice().row_data(i)).collect();
    check(!p.get_cb_can_approve() && advice.iter().any(|a| a.kind == "danger" && a.title.contains("below the safe price")), "a price below the safe price cannot be approved", f);
    p.invoke_cb_use_suggested();
    let advice: Vec<_> = (0..p.get_cb_advice().row_count()).filter_map(|i| p.get_cb_advice().row_data(i)).collect();
    check(p.get_cb_can_approve() && !p.get_cb_price().is_empty() && p.get_cb_at().contains("the customer saves"), &format!("the suggested price makes sense ({} {:?})", p.get_cb_price(), advice.iter().map(|a| a.title.to_string()).collect::<Vec<_>>()), f);
    let price = Paise::parse(&p.get_cb_price()).unwrap_or_default();
    // The combo tried on a bill: a kurti and a jacket take the combo price.
    p.invoke_try_bill(true);
    crate::test_bill::add_found(c, "kurti");
    crate::test_bill::add_found(c, "jacket");
    let off = crate::test_bill::shown_off(c).unwrap_or_default();
    check(p.get_tb_open() && p.get_tb_summary_kind() == "success" && off.0 > 0, &format!("the combo is tried on a bill before approving ({})", p.get_tb_summary()), f);
    p.set_tb_open(false);
    p.invoke_cb_approve();
    let rows = p.get_rows();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Kurti + Jacket");
    check(!p.get_cb_open() && row.as_ref().is_some_and(|r| r.sub.contains("(one of each)") && !r.can_change), "the owner approves the combo", f);
    let store = c.store.borrow();
    let kurti = store.search_variants("kurti", 10).unwrap_or_default().into_iter().find(|v| v.product_name.contains("Kurti"));
    let jacket = store.search_variants("jacket", 10).unwrap_or_default().into_iter().next();
    let (Some(k), Some(j)) = (kurti, jacket) else { return };
    let line = |v: &retail_store::catalog::VariantInfo| retail_store::sales::CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None };
    let alone = store.sales_on_bill(&retail_store::sales::Cart { lines: vec![line(&k)], ..Default::default() }).unwrap_or_default();
    check(alone.first().is_some_and(|n| n.note.ends_with("add Jacket for the combo price")), "a kurti alone: the counter says to add a jacket", f);
    let pair = retail_store::sales::Cart { lines: vec![line(&k), line(&j)], ..Default::default() };
    let total = store.preview_sale(&pair).map(|r| r.totals.grand_total).unwrap_or_default();
    check((total - price).abs() <= Paise(100), &format!("a kurti and a jacket come to the combo price ({total} for {price})"), f);
    drop(store);
    if let Some(r) = row {
        p.invoke_end(r.id);
        // Run again… on a combo opens the planner with its parts and price, checked today.
        p.invoke_again(r.id);
        check(
            p.get_cb_open() && p.get_cb_name() == "Kurti + Jacket" && p.get_cb_parts().row_count() == 2 && p.get_cb_note().starts_with("Planned again from the Kurti + Jacket") && p.get_cb_can_approve(),
            &format!("Run again… on a combo opens the planner with its parts ({})", p.get_cb_note()),
            f,
        );
        p.set_cb_open(false);
    }
}

/// Curated sets and items that go together (Promotion PRD §5.5, §7.2): the owner adds a pair,
/// starts a combo from it in one click, and approves a set of one kurti's chosen sizes with a
/// jacket, which the counter gives only for those sizes.
fn sets_and_pairs(c: &Shared, f: &mut Vec<String>) {
    use retail_store::combos::PartKind;
    eprintln!("selftest: sets and pairs");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "offers");
    crate::combo_plan::open_pairs(c);
    let items: Vec<String> = (0..p.get_pr_items().row_count()).filter_map(|i| p.get_pr_items().row_data(i)).map(|s| s.to_string()).collect();
    let at = |n: &str| items.iter().position(|i| i == n).map(|i| i as i32).unwrap_or(-1);
    p.set_pr_lead(at("Kurti"));
    p.set_pr_companion(at("Jacket"));
    p.set_pr_note("Winter wear".into());
    p.invoke_pr_add();
    let rows = p.get_pr_rows();
    let pair = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Kurti + Jacket");
    check(p.get_pr_open() && pair.as_ref().is_some_and(|r| r.sub == "Winter wear"), &format!("the owner adds Kurti with Jacket to the items that go together ({})", p.get_pr_error()), f);
    if let Some(r) = pair {
        p.invoke_cb_use_pair(r.id);
        check(!p.get_pr_open() && p.get_cb_open() && p.get_cb_parts().row_count() == 2 && p.get_cb_name() == "Kurti + Jacket", "a pair starts Plan a combo in one click", f);
        p.set_cb_open(false);
    }
    let kurti = c.store.borrow().search_variants("kurti", 20).unwrap_or_default().into_iter().find(|v| v.product_name.contains("Kurti"));
    let Some(k) = kurti else { return check(false, "a kurti for the set", f) };
    let first = [k.size.as_str(), k.color.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
    crate::combo_plan::plan_set(c, k.product_id, &[first.as_str()], &[(PartKind::Item, "Jacket")], "100");
    p.invoke_cb_use_suggested();
    p.set_cb_set_note("Pair the jacket colour to the kurti".into());
    let facts = p.get_cb_facts();
    let sizes = p.get_cb_parts().row_data(0).map_or(0, |part| part.lines.row_count());
    check(p.get_cb_has_set() && sizes >= 1 && facts.row_data(0).is_some_and(|r| r.title.contains(first.as_str())) && p.get_cb_can_approve(), "a set takes one kurti's chosen size with any jacket", f);
    p.set_cb_name("Winter set".into());
    p.invoke_cb_approve();
    let rows = p.get_rows();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Winter set");
    let kept = row.as_ref().and_then(|r| c.store.borrow().sale_campaign(r.id as i64).ok());
    check(kept.as_ref().is_some_and(|k| k.terms.plan.note == "Pair the jacket colour to the kurti"), "the set is approved with its notes", f);
    // Another size of the same kurti is not in the set.
    let other = c.store.borrow().product_variants(k.product_id).unwrap_or_default().into_iter().find(|v| v.variant_id != k.variant_id && v.active);
    let jacket = c.store.borrow().search_variants("jacket", 10).unwrap_or_default().into_iter().next();
    if let (Some(o), Some(j)) = (other, jacket) {
        let line = |v: &retail_store::catalog::VariantInfo| retail_store::sales::CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None };
        let notes = c.store.borrow().sales_on_bill(&retail_store::sales::Cart { lines: vec![line(&o), line(&j)], ..Default::default() }).unwrap_or_default();
        check(notes.iter().all(|n| n.applied.as_ref().is_none_or(|a| Some(a.campaign_id) != row.as_ref().map(|r| r.id as i64))), "another size of the kurti does not make the set", f);
    }
    if let Some(r) = row {
        p.invoke_end(r.id);
    }
}

/// Start from a goal and compare offers (Promotion PRD §6 steps 1 and 6, §16): Bring in cash
/// opens a week's sale with the comparison; the owner takes the deeper offer into the plan.
fn compare_offers(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: compare offers");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "offers");
    p.invoke_open_goals();
    check(p.get_goal_open() && p.get_goal_rows().row_count() == 5, "Start from a goal lists five goals", f);
    p.invoke_goal_pick(1);
    let heads: Vec<String> = (0..p.get_cmp_heads().row_count()).filter_map(|i| p.get_cmp_heads().row_data(i)).map(|s| s.to_string()).collect();
    check(
        !p.get_goal_open() && p.get_open() && p.get_name() == "Cash week" && p.get_cmp_open() && heads.len() >= 2 && p.get_cmp_typed() >= 0 && p.get_cmp_rows().row_count() >= 5,
        &format!("Bring in cash opens a week's sale with offers side by side ({heads:?}; {})", p.get_cmp_note()),
        f,
    );
    // A bigger guess at the rise changes the guesses, not the offers.
    let before = p.get_cmp_rows().row_data(5).map(|r| r.a.to_string()).unwrap_or_default();
    p.set_cmp_lift("100".into());
    p.invoke_cmp_changed();
    let after = p.get_cmp_rows().row_data(5).map(|r| r.a.to_string()).unwrap_or_default();
    check(before != after || before.starts_with("0 pieces"), &format!("the owner's guess changes the expected sales ({before} → {after})"), f);
    let offers = crate::compare::shown();
    let pick = offers.iter().position(|o| *o != retail_store::campaigns::SaleOff::Percent(1_000));
    if let Some(i) = pick {
        p.invoke_cmp_use(i as i32);
        let want = match offers[i] {
            retail_store::campaigns::SaleOff::Percent(b) => retail_domain::gst::pct(b),
            _ => String::new(),
        };
        check(!p.get_cmp_open() && p.get_off_value() == want.as_str(), &format!("Use this puts the offer in the plan ({} for {want})", p.get_off_value()), f);
    }
    p.set_open(false);
}

/// Vendor-funded sales (Promotion PRD §6, §9): the owner names a vendor paying half the
/// discount, a kurti sells in it, and Claim takes the vendor's part off what the shop owes.
fn vendor_funded(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: vendor-funded sales");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "offers");
    crate::campaigns::open_plan(c);
    p.set_name("Metro kurti week".into());
    p.set_off_value("10".into());
    p.set_scope_kind(0);
    let names: Vec<String> = (0..p.get_vendor_names().row_count()).filter_map(|i| p.get_vendor_names().row_data(i)).map(|s| s.to_string()).collect();
    let metro = names.iter().position(|n| n == "METRO");
    check(names.first().is_some_and(|n| n == "No vendor") && metro.is_some(), &format!("the sale dialog offers the shop's vendors ({names:?})"), f);
    p.set_vendor_index(metro.unwrap_or(0) as i32);
    p.set_vendor_share("50".into());
    p.invoke_approve();
    let rows = p.get_rows();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Metro kurti week");
    let Some(row) = row else { return check(false, &format!("the vendor-funded sale is approved ({})", p.get_error()), f) };
    let vendor_id = c.store.borrow().vendors("Metro").unwrap_or_default().into_iter().next().map(|v| v.id).unwrap_or_default();
    let before = c.store.borrow().vendor(vendor_id).map(|v| v.payable).unwrap_or_default();
    let kurti = c.store.borrow().search_variants("kurti", 20).unwrap_or_default().into_iter().find(|v| v.product_name.contains("Kurti") && v.on_hand.is_positive());
    if let Some(k) = kurti {
        let owner = c.actor();
        let cart = retail_store::sales::Cart { lines: vec![retail_store::sales::CartLine { variant_id: Some(k.variant_id), description: k.display_name(), hsn: k.hsn.clone(), is_service: false, unit_price: k.price.0, qty: Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None }], ..Default::default() };
        let total = c.store.borrow().preview_sale(&cart).map(|x| x.totals.grand_total).unwrap_or_default();
        let co = retail_store::sales::Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(retail_domain::accounting::PaymentMode::Cash, total)], client_key: retail_store::sales::new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
        let _ = c.store.borrow_mut().finalize_sale(&owner, &cart, &co);
    }
    crate::campaigns::refresh(c);
    let rows = p.get_rows();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.id == row.id).unwrap_or(row);
    check(row.can_claim && row.results.contains("METRO pays 50% of the discount"), &format!("the sale's row says what the vendor owes ({})", row.results), f);
    let owed = c.store.borrow().sale_funding(row.id as i64).ok().flatten().map(|x| x.to_claim()).unwrap_or_default();
    p.invoke_claim(row.id);
    let after = c.store.borrow().vendor(vendor_id).map(|v| v.payable).unwrap_or_default();
    check(owed.0 > 0 && before - after == owed, &format!("Claim takes the vendor's part off what the shop owes ({before} → {after}, {owed})"), f);
    p.invoke_end(row.id);
}

/// The year's sales (Promotion PRD §11.3): a festival on the calendar, a sale with a budget kept
/// as a template, started again from the template, and a festival sale aimed at the festival.
fn year_plan(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: templates, festivals, and budgets");
    let ui = c.ui();
    let p = ui.global::<crate::Promo>();
    go(c, "offers");
    let day = retail_store::clock::today() + time::Duration::days(20);
    crate::campaigns::open_festivals(c);
    p.set_fest_name("Onam".into());
    p.set_fest_day(retail_store::clock::display_date(day).into());
    p.invoke_fest_add();
    let cal = p.get_cal_rows();
    check(p.get_fest_rows().row_count() == 1 && (0..cal.row_count()).filter_map(|i| cal.row_data(i)).any(|r| r.title == "Onam" && r.kind == "festival"), &format!("the owner adds Onam and it is on the calendar ({})", p.get_fest_error()), f);
    p.set_fest_open(false);
    // A festival sale aims at it.
    crate::compare::pick_goal(c, 4);
    check(p.get_open() && p.get_name() == "Onam sale" && p.get_ends() == retail_store::clock::display_date(day).as_str(), &format!("a festival sale aims at Onam ({} to {})", p.get_starts(), p.get_ends()), f);
    p.set_scope_kind(0);
    p.set_budget("1".into());
    p.set_keep_template(true);
    p.invoke_changed();
    check(p.get_check().contains("more than its budget of ₹1.00"), &format!("the check warns when the sale could pass its budget ({})", p.get_check()), f);
    p.invoke_approve();
    let tpl = c.store.borrow().sale_templates(retail_store::clock::today()).unwrap_or_default();
    check(!p.get_open() && tpl.iter().any(|t| t.name == "Onam sale" && t.terms.plan.budget == Paise::from_rupees(1)), "the sale is approved and kept as a template", f);
    let row = (0..p.get_rows().row_count()).filter_map(|i| p.get_rows().row_data(i)).find(|r| r.title == "Onam sale");
    if let Some(r) = &row {
        check(r.results.contains("Budget ₹1: ₹0 given"), &format!("the sale's row shows its budget ({})", r.results), f);
        p.invoke_end(r.id);
    }
    p.invoke_open_goals();
    let t = (0..p.get_tpl_rows().row_count()).filter_map(|i| p.get_tpl_rows().row_data(i)).find(|r| r.title == "Onam sale");
    check(t.is_some(), "Start from a goal lists the template", f);
    if let Some(t) = t {
        p.invoke_tpl_start(t.id);
        check(!p.get_goal_open() && p.get_open() && p.get_name() == "Onam sale" && p.get_progress().starts_with("From your template Onam sale"), "a template starts a new sale, checked again", f);
        p.set_open(false);
        p.invoke_tpl_remove(t.id);
    }
    let onam = c.store.borrow().festivals().unwrap_or_default().first().map(|x| x.id);
    if let Some(id) = onam {
        p.invoke_fest_remove(id as i32);
    }
}

/// The files on their way to a printer, and when each was written: the same before and after a
/// step that prints nothing. The folder keeps what earlier runs and the shop's app printed
/// (2026-12-20: an old bill with the same number was taken for one printed at hand over).
fn waiting_to_print() -> Vec<(std::ffi::OsString, Option<std::time::SystemTime>)> {
    let files = std::fs::read_dir(std::env::temp_dir().join("local-retail-print")).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.map(|e| (e.file_name(), e.metadata().and_then(|m| m.modified()).ok())).collect();
    files.sort();
    files
}

/// When a file was last written.
fn written(file: &std::path::Path) -> Option<std::time::SystemTime> {
    file.metadata().and_then(|m| m.modified()).ok()
}

/// Bills to a thermal printer as printer dots (PRD §18.2), and the short bill barcode: a
/// receipt goes out as ESC/POS that reads back the print line wide with a cut, and the bill's
/// scanned code finds it in Bills and in Returns.
fn printer_dots(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: printer dots and bill codes");
    let Some(inv) = c.store.borrow().invoices("", None, None, 1).unwrap_or_default().into_iter().find(|i| i.status == "final") else { return check(false, "a bill to print", f) };
    let _ = c.store.borrow_mut().set_setting("printer.thermal_mode", "escpos");
    let _ = c.store.borrow_mut().set_setting("printer.thermal_width", "58");
    crate::print::print_invoice(c, inv.id, "receipt");
    let bin = std::env::temp_dir().join("local-retail-print").join(format!("{}-receipt.bin", inv.number.replace('/', "-")));
    let dots = std::fs::read(&bin).ok().and_then(|b| retail_docs::escpos::decode(&b));
    check(dots.as_ref().is_some_and(|(page, cut)| *cut && page.width == 384 && page.height > 200), &format!("a receipt goes to the bill printer as dots 48 mm wide, and cuts ({})", bin.display()), f);
    let (dots_at, pdf_at) = (written(&bin), written(&bin.with_extension("pdf")));
    check(pdf_at.is_some() && pdf_at >= dots_at, "the receipt's PDF is kept, made after its dots went", f);
    let _ = c.store.borrow_mut().set_setting("printer.thermal_mode", "driver");
    let _ = c.store.borrow_mut().set_setting("printer.thermal_width", "80");
    // Tags as label printer commands (TSPL), the way the shop's old program printed them.
    // A dry run prints here and now, so the result is in before the check.
    let result = std::sync::Arc::new(std::sync::Mutex::new(None));
    let r2 = result.clone();
    crate::tags::test_sticker(c, "", Some((retail_docs::tspl::Feed::Steps, retail_docs::tspl::Heat::DARK)), move |_, sent| *r2.lock().unwrap() = Some(sent));
    let sent = result.lock().unwrap().take().unwrap_or_else(|| Err("no answer".into()));
    let bin = std::env::temp_dir().join("local-retail-print").join("sticker-test.bin");
    let job = std::fs::read(&bin).unwrap_or_default();
    let rows = retail_docs::tspl::decode(&job).unwrap_or_default();
    check(
        sent.is_ok() && job.starts_with(b"SIZE ") && rows.len() == 1 && rows[0].bits.iter().any(|b| *b != 0),
        &format!("a test sticker goes to the label printer as TSPL commands ({})", bin.display()),
        f,
    );
    lined_up_stickers(c, f);
    let code = retail_domain::numbering::bill_scan_code(&inv.number).unwrap_or_default();
    let found = c.store.borrow().invoices(&code, None, None, 5).unwrap_or_default();
    let back = c.store.borrow().find_bills_for_return(&code).unwrap_or_default();
    check(
        code.len() >= 8 && found.first().is_some_and(|i| i.id == inv.id) && (back.is_empty() || back[0].invoice_id == inv.id),
        &format!("the bill's barcode {code} finds {} in Bills and Returns", inv.number),
        f,
    );
}

/// Line up on every sticker (Settings → Printers; the user, 2026-12-19: tags slid up and down
/// the roll). Ticked, the test sticker makes the printer measure the roll first, and the tags
/// after it go with the sticker and its gap apart; the tick is kept; a design without a gap is
/// refused; and unticked, the printer steps from sticker to sticker as it always did.
fn lined_up_stickers(c: &Shared, f: &mut Vec<String>) {
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let folder = std::env::temp_dir().join("local-retail-print");
    let job = |name: &str| std::fs::read(folder.join(format!("{name}.bin"))).unwrap_or_default();
    let has = |job: &[u8], part: &str| job.windows(part.len()).any(|w| w == part.as_bytes());
    let layout = c.store.borrow().tag_layout().unwrap_or_default();
    let mm = |tenths: u32| retail_domain::tags::show_mm(tenths as i32);
    let gap = format!("GAP {} mm,0 mm\r\n", mm(layout.gap_down));
    let sticker = format!(" mm,{} mm\r\n{gap}", mm(layout.height));
    let step = format!(" mm,{} mm\r\nGAP 0,0\r\n", mm(layout.height + layout.gap_down));
    let print = |name: &str| {
        let tag = retail_docs::Tag { shop_name: "Demo Silks".into(), name: "Cotton Kurti".into(), price: "₹949".into(), code: "200000000017".into(), ..Default::default() };
        let Ok(tag) = tag.with_code(&layout) else { return Vec::new() };
        crate::print::print_tag_sheet(c, &retail_docs::TagSheet::new(&layout, vec![tag; 3 * layout.across as usize]), name, "tags");
        job(name)
    };

    go(c, "settings");
    a.set_p_tags_mode(1);
    a.set_p_tags_gaps(true);
    a.invoke_test_print("tags".into());
    let test = job("sticker-test");
    check(
        layout.gap_down > 0 && has(&test, &format!("{gap}GAPDETECT\r\n")) && has(&test, &sticker) && a.get_s_message().contains("measures the roll"),
        &format!("a test sticker lined up on every sticker measures the roll first ({})", a.get_s_message()),
        f,
    );
    a.invoke_save_printers();
    a.set_p_tags_mode(0);
    a.set_p_tags_gaps(false);
    go(c, "settings");
    check(a.get_p_tags_mode() == 1 && a.get_p_tags_gaps(), "Line up on every sticker stays ticked after saving", f);
    let tags = print("tags-lined-up");
    let rows = retail_docs::tspl::decode(&tags).unwrap_or_default();
    check(has(&tags, &sticker) && !has(&tags, "GAPDETECT") && rows.len() == 3, &format!("tags go with the sticker and its gap apart, without measuring again ({} rows)", rows.len()), f);

    let user = c.actor();
    let saved = c.store.borrow_mut().save_tag_layout(&user, &retail_domain::tags::TagLayout { gap_down: 0, ..layout });
    a.invoke_save_printers();
    check(saved.is_ok() && a.get_s_message_kind() == "danger" && a.get_s_message().contains("no gap down the roll"), &format!("lining up needs the gap in the sticker design ({})", a.get_s_message()), f);
    let _ = c.store.borrow_mut().save_tag_layout(&user, &layout);

    // Darkness: Dark until chosen; the test sticker tries the choice before it is saved, and
    // every tag after it follows. It changes the heat and speed alone.
    let dark = |job: &[u8], heat: &str| has(job, heat) && job.windows(7).filter(|w| w == b"DENSITY").count() == 1;
    check(dark(&tags, "SPEED 3\r\nDENSITY 12\r\n"), "tags print Dark when nobody chose", f);
    a.set_p_tags_darkness(2);
    a.invoke_test_print("tags".into());
    check(dark(&job("sticker-test"), "SPEED 2\r\nDENSITY 15\r\n"), "the test sticker prints as dark as the screen shows, before saving", f);
    check(dark(&print("tags-not-saved"), "SPEED 3\r\nDENSITY 12\r\n"), "tags stay as saved until then", f);
    a.invoke_save_printers();
    a.set_p_tags_darkness(0);
    go(c, "settings");
    let darkest = print("tags-darkest");
    check(a.get_p_tags_darkness() == 2 && dark(&darkest, "SPEED 2\r\nDENSITY 15\r\n"), "Darkest stays chosen, and tags print with it", f);
    check(retail_docs::tspl::decode(&darkest).unwrap_or_default() == rows, "the dots are the same however dark", f);
    a.set_p_tags_darkness(0);
    a.invoke_save_printers();
    check(dark(&print("tags-normal"), "SPEED 4\r\nDENSITY 10\r\n"), "Normal prints as the old program did", f);
    a.set_p_tags_darkness(1);

    a.set_p_tags_gaps(false);
    a.invoke_save_printers();
    let tags = print("tags-by-steps");
    check(has(&tags, &step) && a.get_s_message_kind() == "success", "unticked, the printer steps a sticker and its gap at a time as before", f);
    a.set_p_tags_mode(0);
    a.invoke_save_printers();
}

/// Settings opens without waiting for the computer to say which printers it has (that is asked
/// in the background, 2026-11-28): the printer saved is shown straight away, even one the
/// computer does not have now, and saving keeps it.
fn printers_kept(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: printers in Settings");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let _ = c.store.borrow_mut().set_setting("printer.thermal", "Counter Printer Not Here");
    let started = std::time::Instant::now();
    go(c, "settings");
    let took = started.elapsed();
    let shown = a.get_printers().row_data(a.get_p_thermal() as usize).map(|s| s.to_string()).unwrap_or_default();
    check(shown == "Counter Printer Not Here" && a.get_p_a4() == 0, &format!("Settings shows the bill printer saved, found or not ({shown}, opened in {} ms)", took.as_millis()), f);
    a.invoke_save_printers();
    let kept = c.store.borrow().setting("printer.thermal").ok().flatten().unwrap_or_default();
    check(kept == "Counter Printer Not Here", &format!("saving the printers keeps one that is not found now ({kept})"), f);
    let _ = c.store.borrow_mut().set_setting("printer.thermal", "");
}

/// People and PINs (Users and Access PRD §8, §10): a cashier given a first PIN chooses their
/// own at the first sign-in, a PIN that is too easy is refused, the owner gives a new first
/// PIN, and a person switched off cannot sign in.
fn people_pins(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: people and PINs");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let app = ui.global::<crate::App>();
    go(c, "settings");
    a.set_user_role(0);
    a.set_cashier_name("Meena".into());
    a.set_cashier_pin("1111".into());
    a.invoke_add_cashier();
    let easy_refused = !c.store.borrow().people().unwrap_or_default().iter().any(|p| p.user.name == "Meena");
    a.set_cashier_pin("6183".into());
    a.invoke_add_cashier();
    let meena = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Meena");
    check(easy_refused && meena.as_ref().is_some_and(|p| p.must_change_pin), "a PIN that is too easy is refused; the first PIN is temporary", f);
    let Some(meena) = meena else { return };
    app.invoke_sign_out();
    sign_in_as(c, "Meena", "6183");
    check(app.get_cp_open() && app.get_cp_mode() == 1 && app.get_user_name() == "Meena", "at her first sign-in Meena is asked to choose her own PIN", f);
    app.set_cp_new("7294".into());
    app.set_cp_again("7249".into());
    app.invoke_cp_save();
    let mismatch = app.get_cp_open() && app.get_cp_error().contains("not the same");
    app.set_cp_again("7294".into());
    app.invoke_cp_save();
    check(mismatch && !app.get_cp_open() && !c.store.borrow().must_change_pin(meena.user.id).unwrap_or(true), "she chooses her own PIN (the two must match)", f);
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    go(c, "settings");
    let rows = a.get_users();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Meena");
    check(row.as_ref().is_some_and(|r| r.sub.starts_with("Last signed in") && r.a == "reset" && r.b == "Switch off"), "Settings shows when Meena last signed in, with New PIN and Switch off", f);
    a.invoke_reset_pin(meena.user.id as i32);
    app.set_cp_new("5307".into());
    app.invoke_cp_save();
    check(!app.get_cp_open() && c.store.borrow().must_change_pin(meena.user.id).unwrap_or(false), "the owner gives Meena a new first PIN", f);
    a.invoke_toggle_person(meena.user.id as i32);
    check(c.store.borrow().sign_in(meena.user.id, "5307").is_err(), "switched off, her PIN no longer works", f);
    app.invoke_change_my_pin();
    check(app.get_cp_open() && app.get_cp_mode() == 0, "Change my PIN opens for the owner", f);
    app.invoke_cp_cancel();

    // Remove (the user, 2026-11-26): a person added by mistake, switched off, comes off the
    // list after a question.
    a.set_user_role(0);
    a.set_cashier_name("Arjnu".into());
    a.set_cashier_pin("3958".into());
    a.invoke_add_cashier();
    let typo = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Arjnu").map(|p| p.user.id as i32);
    let Some(typo) = typo else { return check(false, "Arjnu added", f) };
    let row_of = |name: &str| {
        let rows = a.get_users();
        (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == name)
    };
    check(row_of("Arjnu").is_some_and(|r| r.c != "remove"), "a person who is on has no Remove", f);
    a.invoke_toggle_person(typo);
    check(row_of("Arjnu").is_some_and(|r| r.c == "remove"), "switched off, Remove… shows", f);
    a.invoke_ask_remove_person(typo);
    check(a.get_rp_open() && a.get_rp_name() == "Arjnu", "Remove asks first, naming the person", f);
    a.invoke_remove_person();
    check(!a.get_rp_open() && row_of("Arjnu").is_none() && a.get_s_message().contains("Arjnu is removed"), &format!("removed, Arjnu is off the list ({})", a.get_s_message()), f);
}

/// Pricing stays private across the screen, report explanations, paper and spreadsheets.
fn accountant_pricing(c: &Shared, f: &mut Vec<String>) {
    use crate::admin::{build_report, doc_from, report_csv, screen_spec};
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    a.set_period(crate::admin::P_YEAR);
    for (report, sub) in [(0, 0), (0, 1), (0, 5), (1, 0), (1, 2), (1, 3), (1, 4), (9, 0)] {
        a.set_report(report);
        report_switch(&a, report, sub);
        a.set_r_outcomes(report == 1 && sub == 4);
        a.set_r_act_view(0);
        a.invoke_report_changed();
        let spec = screen_spec(c);
        let store = c.store.borrow();
        let v = build_report(&store, &spec);
        let doc = doc_from(&store, &spec, &v);
        let help = crate::explain::explain(&store, &spec, &v);
        let output = format!("{doc:?} {} {:?} {}", report_csv(&v), help.terms, help.about).to_lowercase();
        let private = ["margin", "safe price", " floor ", "% of sales before gst", "profit after discount"];
        check(!spec.owner && !private.iter().any(|term| output.contains(term))
            && (report != 0 || sub == 0 || (a.get_r_h_e().is_empty() && a.get_r_h_c().is_empty() && !v.rows.is_empty()))
            && (report != 1 || sub == 4 || v.rows.iter().all(|r| r.c.is_empty())),
            &format!("accountant report {report}/{sub} omits owner pricing from all outputs"), f);
    }
    a.set_report(0);
    sales_switch(&a, 0);
    a.invoke_report_changed();
    go(c, "vendors");
    let p = ui.global::<People>();
    let vendors = c.store.borrow().vendors("").unwrap_or_default();
    if let Some(v) = vendors.first() {
        p.invoke_open_vendor(v.id as i32);
        check(p.get_vh_margin().is_empty() && p.get_vh_items().iter().all(|row| row.c.is_empty()),
            "vendor history keeps margins private", f);
        p.set_vh_open(false);
    }
    p.invoke_open_compare();
    check(p.get_vc_rows().iter().all(|row| row.b.is_empty()), "vendor comparisons omit margins for the accountant", f);
    p.set_vc_open(false);
}

/// An employee sees only counter work (Users and Access PRD §5, §7, §12): the menu and pages
/// they can open, a report read refused by the store itself, their own bills on Home, and the
/// owner's session back to normal after.
fn employee_session(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: an employee's session");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let owner = c.actor();
    let _ = c.store.borrow_mut().add_cashier(&owner, "Kiran", "3907");
    // Locked on Dues: the owner comes back to it as it was; for anyone else it is empty.
    let d = ui.global::<crate::Dues>();
    app.invoke_navigate("dues".into());
    d.set_note("Half typed".into());
    ui.global::<People>().invoke_collect(d.get_chosen());
    app.invoke_sign_out();
    check(app.get_page() == "signin" && !ui.global::<People>().get_collect_open(), "locking leaves nothing of Dues over the sign-in screen", f);
    sign_in_as(c, "Owner", "4826");
    check(app.get_page() == "dues" && d.get_note() == "Half typed" && d.get_rows().row_count() > 0, "the owner comes back to Dues and the note being typed", f);
    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "3907");
    check(d.get_rows().row_count() == 0 && d.get_chosen() == 0 && d.get_name().is_empty() && d.get_message().is_empty() && d.get_total().is_empty() && app.get_dues_attention() == 0, "nothing of Dues is left for the next person", f);
    app.set_cp_new("8316".into());
    app.set_cp_again("8316".into());
    app.invoke_cp_save();
    check(app.get_is_employee() && !app.get_cp_open() && c.store.borrow().is_counter_only(), "Kiran signs in to an employee's session", f);
    let mut refused = Vec::new();
    for page in ["reports", "money", "settings", "products", "stock", "customers", "vendors", "backup", "offers", "dues"] {
        app.invoke_navigate(page.into());
        if app.get_page() != page {
            refused.push(page);
        }
    }
    check(refused.len() == 10, &format!("reports, money, settings, stock, customers, vendors, backup, and offers stay closed ({refused:?})"), f);
    app.invoke_navigate("bill".into());
    let bill_ok = app.get_page() == "bill";
    app.invoke_navigate("bills".into());
    check(bill_ok && app.get_page() == "bills", "New bill and today's bills open", f);
    let t = retail_store::clock::today();
    let read = c.store.borrow().item_sales(t, t, retail_store::cuts::ItemCut::Name, None);
    check(matches!(read, Err(retail_store::StoreError::NeedsApproval(_))), "the store itself refuses a report in an employee's session", f);
    go(c, "home");
    check(ui.global::<crate::Home>().get_counter_note().starts_with("Your bills today"), "Home shows Kiran's own bills, not the shop's takings", f);
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    check(c.is_owner() && !c.store.borrow().is_counter_only() && c.store.borrow().item_sales(t, t, retail_store::cuts::ItemCut::Name, None).is_ok(), "the owner's session reads reports again", f);
}

/// Auto-lock (Users and Access PRD §8): the owner sets the times; an idle employee's session
/// locks with the bill held under their name, the owner's PIN window closed, and the bill back on
/// the counter when they sign in again; another person signing in does not get it.
fn auto_lock(c: &Shared, m: &retail_store::catalog::VariantInfo, f: &mut Vec<String>) {
    use std::time::Duration;
    eprintln!("selftest: auto-lock");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let a = ui.global::<crate::Admin>();
    let si = ui.global::<SignIn>();
    let b = ui.global::<Bill>();
    go(c, "settings");
    check(a.get_lock_choices().row_count() == 7 && a.get_lock_owner() == 1 && a.get_lock_counter() == 4, "Settings shows the lock times: 5 minutes for the owner, 30 for counter staff", f);
    a.set_lock_counter(2);
    a.invoke_save_lock_times();
    check(c.store.borrow().lock_times().map(|t| t.counter).unwrap_or(0) == 10, "the owner sets counter staff's lock time to 10 minutes", f);

    // Kiran (from the employee session above) starts a bill and walks away.
    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    go(c, "bill");
    b.invoke_scan(m.barcode.clone().into());
    let lines = |c: &Shared| c.bill_state.borrow().as_ref().map(|s| s.borrow().cart.lines.len()).unwrap_or(0);
    check(lines(c) == 1, "Kiran has one item on the bill", f);
    for off in ["10%", "60%"] {
        b.invoke_set_discount(0, off.into());
        b.invoke_finish();
        check(b.get_message() == "Owner approval required" && app.get_pin_title() == "Owner approval required"
            && app.get_pin_open() && b.get_rows().iter().all(|r| !r.note.to_lowercase().contains("price")),
            &format!("cashier gets the same neutral approval message at {off}"), f);
        app.invoke_pin_cancelled();
    }
    let state = c.bill_state.borrow().as_ref().unwrap().clone();
    ui.global::<crate::Phones>().set_reviewers(1);
    b.invoke_finish();
    b.invoke_review("ask".into());
    b.invoke_review("hold".into());
    let waiting = c.store.borrow().held_bills().unwrap()[0].id;
    check(crate::bill::review::pending_version(&state).is_some() && b.get_review_stage().is_empty(),
        "staff can hold a discount exception while the owner reviews it", f);
    ui.global::<crate::Phones>().set_reviewers(0);
    b.invoke_scan(m.barcode.clone().into());
    b.invoke_set_discount(0, "".into());
    check(!crate::lock::check(c, Duration::from_secs(9 * 60)), "nine minutes without use: still open", f);
    app.set_pin_open(true);
    ui.global::<People>().set_collect_open(true);
    ui.global::<crate::Whose>().set_open(true);
    check(crate::lock::check(c, Duration::from_secs(10 * 60)), "ten minutes without use: the app locks itself", f);
    check(!ui.global::<People>().get_collect_open(), "no money can be collected from the sign-in screen", f);
    check(!ui.global::<crate::Whose>().get_open(), "nor a customer changed or looked up there", f);
    let held = c.store.borrow().held_bills().unwrap_or_default();
    check(
        app.get_page() == "signin" && c.user().is_none() && !app.get_pin_open() && lines(c) == 0 && held.first().is_some_and(|h| h.by == "Kiran" && h.at_lock),
        "locked: the bill is held under Kiran's name, the counter is clear, and the owner's PIN window is closed",
        f,
    );
    check(crate::bill::review::pending_version(&state).is_none() && c.store.borrow_mut().resume_bill(waiting).is_ok(),
        "locking cancels phone authority and preserves the held original", f);
    check(si.get_note().contains("Kiran's bill is held"), "the sign-in screen says why it locked and whose bill is held", f);
    // Pick your name, then your PIN (Users and Access PRD §8a): everyone is listed, and the
    // person whose session locked is picked; a PIN opens only the person picked.
    let people = si.get_people();
    let names: Vec<String> = (0..people.row_count()).filter_map(|i| people.row_data(i)).map(|p| p.name.to_string()).collect();
    let picked = people.row_data(si.get_chosen() as usize).map(|p| p.name.to_string()).unwrap_or_default();
    check(names.contains(&"Owner".to_string()) && names.contains(&"Kiran".to_string()) && picked == "Kiran", &format!("the sign-in screen lists everyone and picks Kiran, whose session locked ({names:?}, {picked})"), f);
    sign_in_as(c, "Owner", "8316");
    check(c.user().is_none() && si.get_error().contains("not correct"), "Kiran's PIN with the owner picked opens nothing", f);

    // The owner signing in does not get Kiran's bill.
    sign_in_as(c, "Owner", "4826");
    check(c.is_owner() && lines(c) == 0 && app.get_page() == "bill" && si.get_note().is_empty(), "the owner signs in to New bill, empty; Kiran's bill stays held", f);
    b.invoke_open_held();
    let rows = b.get_held();
    check((0..rows.row_count()).filter_map(|i| rows.row_data(i)).any(|r| r.sub.starts_with("Kiran · ") && r.sub.contains("At lock")), "Held bills says whose it is and that the app held it", f);
    b.set_held_open(false);

    // Kiran comes back: the bill is on the counter again.
    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    check(app.get_page() == "bill" && lines(c) == 1 && c.store.borrow().bill_held_at_lock(c.actor().id).ok().flatten().is_none(), "Kiran signs in again and the bill is back as it was", f);
    // The lock button holds it too; the owner's time is still 5 minutes.
    app.invoke_sign_out();
    check(lines(c) == 0 && c.store.borrow().held_bills().unwrap_or_default().first().is_some_and(|h| h.by == "Kiran"), "the lock button holds the bill as well", f);
    sign_in_as(c, "Kiran", "8316");
    b.invoke_new_bill();
    let _ = c.bill_state.borrow().as_ref().map(|s| s.borrow_mut().cart.lines.clear());
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    go(c, "settings");
    check(!crate::lock::check(c, Duration::from_secs(4 * 60)) && c.is_owner(), "the owner's session stays open at four minutes", f);
    a.set_lock_counter(4);
    a.invoke_save_lock_times();
}

/// Allowances (Users and Access PRD §6): Kiran starts as Counter staff (no stitching, no
/// discount without the owner, own bills only); the owner moves Kiran to Senior staff in Settings
/// and the counter follows at the next sign-in.
fn allowances(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: allowances");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let a = ui.global::<crate::Admin>();
    let b = ui.global::<Bill>();
    let kiran = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Kiran");
    let Some(kiran) = kiran else {
        check(false, "Kiran is on the list of people", f);
        return;
    };
    go(c, "settings");
    let rows = a.get_users();
    let row = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Kiran");
    check(row.is_some_and(|r| r.c == "allow" && r.tag == "Counter staff"), "Settings shows Kiran as Counter staff, with What they may do…", f);

    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    app.invoke_navigate("tailoring".into());
    check(!app.get_can_stitch() && app.get_page() != "tailoring", "as Counter staff, Kiran has no stitching orders", f);
    check(app.get_discount_note().starts_with("Any discount needs the owner"), "the discount box says any discount needs the owner", f);
    go(c, "bill");
    b.invoke_scan("2999999999999".into());
    let unknown = b.get_unknown_open();
    b.invoke_unknown_new_product();
    check(unknown && app.get_pin_open() && app.get_page() == "bill", "a barcode the shop does not know asks the owner before a product is added", f);
    app.invoke_pin_cancelled();
    // Changing whose bill it is needs the owner's PIN, over the window; going back keeps it.
    let bill = c.store.borrow().invoices("", None, None, 20).unwrap_or_default().into_iter().find(|i| i.status == "final" && !i.number.starts_with("TL/"));
    if let Some(bill) = bill {
        let p = ui.global::<crate::People>();
        let w = ui.global::<crate::Whose>();
        let who = || c.store.borrow().invoice(bill.id).map(|d| d.customer_name).unwrap_or_default();
        go(c, "bills");
        p.invoke_open_bill(bill.id as i32);
        p.invoke_bd_change_customer();
        w.set_choice(1);
        w.set_find("9876500013".into());
        w.invoke_find_edited("9876500013".into());
        w.set_new_name("Selftest Kavita".into());
        w.invoke_save(false);
        let asked = app.get_pin_open() && w.get_open() && who() != "Selftest Kavita";
        app.invoke_pin_cancelled();
        let kept = w.get_open() && who() != "Selftest Kavita";
        w.invoke_save(false);
        app.invoke_pin_submitted("4826".into());
        check(asked && kept && !app.get_pin_open() && !w.get_open() && who() == "Selftest Kavita", &format!("staff change a bill's customer with the owner's PIN ({asked}, {kept}, {})", w.get_error()), f);
        p.set_bd_open(false);
    }

    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    go(c, "settings");
    a.invoke_open_allowances(kiran.user.id as i32);
    let opened = a.get_al_open() && a.get_al_preset() == 0 && !a.get_al_stitching();
    a.invoke_al_preset_picked(1);
    let senior = a.get_al_stitching() && a.get_al_discount() == 2;
    a.set_al_tags(false);
    a.invoke_al_changed();
    let own = a.get_al_preset() == 2;
    a.set_al_tags(true);
    a.invoke_al_changed();
    a.invoke_save_allowances();
    check(opened && senior && own && !a.get_al_open(), "the owner picks Senior staff (a changed switch makes it Own choice) and saves", f);
    check(c.store.borrow().allowances(&kiran.user).is_ok_and(|x| x.preset_name() == "Senior staff"), "Kiran is Senior staff now", f);

    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    app.invoke_navigate("tailoring".into());
    check(app.get_can_stitch() && app.get_page() == "tailoring" && app.get_discount_note().contains("up to 5%"), "at the next sign-in Kiran has stitching orders and up to 5% off", f);

    // Dues collected at the counter card (§6.1).
    let owing = c.store.borrow().customers("").unwrap_or_default().into_iter().find(|x| x.dues.0 > 1_000);
    if let (Some(cust), Some(st)) = (owing, c.bill_state.borrow().clone()) {
        go(c, "bill");
        st.borrow_mut().cart.customer = Some(retail_store::sales::CartCustomer { id: Some(cust.id), name: cust.name.clone(), phone: cust.phone.clone(), ..Default::default() });
        crate::bill::refresh(c, &st);
        let shown = b.get_card_dues() && app.get_can_collect_dues();
        b.invoke_card_collect();
        let p = ui.global::<crate::People>();
        let opened = p.get_collect_open();
        p.set_collect_amount("10".into());
        p.set_collect_mode(0);
        p.invoke_save_collect();
        let after = c.store.borrow().customer(cust.id).map(|x| x.dues).unwrap_or_default();
        check(shown && opened && !p.get_collect_open() && after == cust.dues - Paise::from_rupees(10), "Kiran collects ₹10 of dues from the customer card on the bill", f);
        b.invoke_new_bill();
    } else {
        check(false, "a demo customer owes money", f);
    }
    // Price tags for an item in the shop, from Home (§6.1).
    go(c, "home");
    let h = ui.global::<crate::Home>();
    h.set_pt_search("kurti".into());
    h.invoke_pt_changed();
    let rows = h.get_pt_results();
    check(app.get_can_print_tags() && rows.row_count() > 0 && rows.row_data(0).is_some_and(|r| r.a.starts_with("Print")), "Print price tags finds an item by name, with one tag per piece", f);
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
}

/// Oversight (Users and Access PRD §11): pieces Kiran takes off a bill are recorded; the owner
/// filters the activity log by person and kind, and By person counts them.
fn oversight(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: activity log and By person");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let b = ui.global::<Bill>();
    let a = ui.global::<crate::Admin>();
    let code = c.store.borrow().search_variants("kurti", 1).unwrap_or_default().first().map(|v| v.barcode.clone()).unwrap_or_default();
    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    go(c, "bill");
    b.invoke_scan(code.clone().into());
    b.invoke_scan(code.into());
    b.invoke_step_qty(0, -1);
    b.invoke_remove(0);
    let empty = c.bill_state.borrow().as_ref().is_some_and(|s| s.borrow().cart.lines.is_empty());
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    go(c, "reports");
    a.set_period(0);
    a.set_report(9);
    a.set_r_act_view(0);
    a.invoke_report_changed();
    let who = a.get_r_act_who_names();
    let kiran = (0..who.row_count()).position(|i| who.row_data(i).is_some_and(|n| n == "Kiran"));
    a.set_r_act_who(kiran.unwrap_or(0) as i32);
    a.set_r_act_kind(2);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let removed = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).filter(|r| r.title == "Taken off a bill before finishing").count();
    let only_kiran = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).all(|r| r.sub.contains("· Kiran ·"));
    check(empty && kiran.is_some() && removed == 2 && only_kiran, &format!("Activity for Kiran, bills and stitching, shows the two pieces taken off ({removed})"), f);
    a.set_r_act_view(1);
    a.invoke_report_changed();
    let rows = a.get_r_rows();
    let k = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.title == "Kiran");
    check(k.is_some_and(|r| r.c.starts_with("2 lines")) && a.get_r_h_c() == "Taken off bills", "By person counts the lines Kiran took off a bill today", f);
    a.set_r_act_view(0);
    a.set_r_act_who(0);
    a.set_r_act_kind(0);
}

/// The blind drawer count and small expenses (Users and Access PRD §6.1): Kiran counts without
/// seeing what the app expects, and the owner sees the difference when closing the day; with a
/// daily limit Kiran pays small expenses from the drawer, and no more than the limit.
fn drawer_and_expenses(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: drawer count and small expenses");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let a = ui.global::<crate::Admin>();
    let h = ui.global::<crate::Home>();
    let Some(kiran) = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Kiran") else {
        return check(false, "Kiran is on the list of people", f);
    };
    // The owner gives Kiran ₹100 a day for small expenses.
    go(c, "settings");
    a.invoke_open_allowances(kiran.user.id as i32);
    a.set_al_expense("100".into());
    a.invoke_al_changed();
    let own = a.get_al_preset() == 2 && a.get_al_drawer();
    a.invoke_save_allowances();
    check(own && c.store.borrow().allowances(&kiran.user).is_ok_and(|x| x.expense_limit == Paise::from_rupees(100) && x.count_drawer), "the owner allows Kiran ₹100 a day of small expenses (Own choice)", f);

    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    go(c, "home");
    check(app.get_can_count_drawer() && app.get_can_small_expenses(), "Kiran's Home offers Count the drawer and Small expense", f);
    h.set_dc_amount("2500".into());
    h.set_dc_open(true);
    h.invoke_dc_save();
    check(!h.get_dc_open(), "Kiran saves a drawer count without seeing what the app expects", f);
    h.invoke_se_open_now();
    let left = h.get_se_left().contains("₹100.00 is left today");
    h.set_se_head(0);
    h.set_se_amount("60".into());
    h.set_se_note("Tea for a wedding party".into());
    h.invoke_se_save();
    let paid = !h.get_se_open();
    h.invoke_se_open_now();
    h.set_se_amount("50".into());
    h.set_se_note("Auto".into());
    h.invoke_se_save();
    check(left && paid && h.get_se_open() && h.get_se_error().contains("₹40.00 is left today"), "Kiran pays ₹60 from the drawer; ₹50 more is refused with what is left", f);
    h.set_se_open(false);

    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    go(c, "money");
    check(a.get_cl_expected().contains("Kiran counted ₹2,500.00"), "the owner's day closing shows Kiran's count against what was expected then", f);
    check(c.store.borrow().books_balance().unwrap_or(false), "books balance after the small expense", f);
}

/// Stock and Vendor Intelligence PRD §15 Stage A: a vendor's history from their row, their
/// terms noted by the owner, and Compare vendors.
fn vendor_history(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: vendor history and comparison");
    let ui = c.ui();
    let p = ui.global::<crate::People>();
    let Some(v) = c.store.borrow().vendors("").unwrap_or_default().into_iter().next() else {
        return check(false, "a vendor to look at", f);
    };
    go(c, "vendors");
    p.set_vh_range(2);
    p.invoke_open_vendor(v.id as i32);
    check(p.get_vh_open() && p.get_vh_title() == v.name.as_str() && p.get_vh_items().row_count() > 0 && p.get_vh_bought_note().contains("bill"), "a vendor's row opens what they supplied", f);
    p.invoke_vt_open_now();
    p.set_vt_lead("7".into());
    p.set_vt_min("12000".into());
    p.invoke_save_terms();
    let t = c.store.borrow().vendor_terms(v.id).unwrap_or_default();
    check(!p.get_vt_open() && t.lead_days == 7 && t.min_order == Paise::from_rupees(12_000) && p.get_vh_terms().contains("rrive in about 7 days"), "the owner notes the vendor's days to arrive and smallest order", f);
    p.invoke_vt_open_now();
    p.set_vt_lead("soon".into());
    p.invoke_save_terms();
    check(p.get_vt_open() && p.get_dialog_error().contains("number of days"), "days to arrive that are not a number are refused", f);
    p.set_vt_open(false);
    p.set_vh_open(false);
    p.invoke_open_compare();
    check(p.get_vc_open() && !p.get_vc_summary().is_empty(), "Compare vendors opens", f);
    p.set_vc_open(false);
}

/// Users and access 4c (Users and Access PRD §15 Q3, Q7, Q8): a second owner added from
/// Settings gets a recovery code after choosing their PIN, uses it from the sign-in screen, and
/// a sign-in outside the shop's hours is marked.
fn owners_4c(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: second owner, recovery code, shop hours");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    let si = ui.global::<SignIn>();
    let a = ui.global::<crate::Admin>();
    go(c, "settings");
    check(a.get_can_add_owner(), "Settings offers a second owner while there is one", f);
    a.set_user_role(2);
    a.set_cashier_name("Arjun".into());
    a.set_cashier_pin("6391".into());
    a.invoke_add_cashier();
    let added = c.store.borrow().people().unwrap_or_default().into_iter().any(|p| p.user.name == "Arjun" && p.user.is_owner());
    check(added && !a.get_can_add_owner(), "the owner adds a second owner; no third is offered", f);

    // The second owner's first sign-in: their own PIN, then their recovery code.
    app.invoke_sign_out();
    sign_in_as(c, "Arjun", "6391");
    let first = app.get_cp_open() && app.get_cp_mode() == 1;
    app.set_cp_new("5092".into());
    app.set_cp_again("5092".into());
    app.invoke_cp_save();
    let code = app.get_rc_code().to_string();
    check(first && !app.get_cp_open() && app.get_rc_open() && code.len() == 14, "the second owner chooses a PIN and is shown a recovery code", f);
    app.set_rc_open(false);

    // Forgot your PIN?: the code and a new PIN sign them in, and a new code is shown.
    app.invoke_sign_out();
    choose(c, "Arjun");
    si.set_fg_open(true);
    si.set_fg_code("ABCD-EFGH-JKMN".into());
    si.set_fg_pin("7315".into());
    si.set_fg_pin2("7315".into());
    si.invoke_fg_submit();
    let refused = si.get_fg_open() && si.get_fg_error().contains("not right");
    si.set_fg_code(code.to_lowercase().into());
    si.invoke_fg_submit();
    let back = c.user().is_some_and(|u| u.name == "Arjun") && !si.get_fg_open();
    check(refused && back && app.get_rc_open() && app.get_rc_code().as_str() != code, "a wrong code is refused; the right one signs the owner in with a new PIN and a new code", f);
    app.set_rc_open(false);
    let arjun = c.store.borrow().users().unwrap_or_default().into_iter().find(|u| u.name == "Arjun").map(|u| u.id).unwrap_or(0);
    check(c.store.borrow().sign_in(arjun, "7315").is_ok_and(|u| u.name == "Arjun"), "the new PIN works", f);

    // Five wrong PINs for Arjun pause his name only (the user, 2026-12-14: counted for each
    // person); even his right PIN waits, and the owner signs in at once.
    app.invoke_sign_out();
    for _ in 0..5 {
        sign_in_as(c, "Arjun", "2222");
    }
    sign_in_as(c, "Arjun", "7315");
    let said = si.get_error().to_string();
    let paused = c.user().is_none() && said.starts_with("Too many wrong PINs for Arjun. Try again in ");
    sign_in_as(c, "Owner", "4826");
    check(paused && c.user().is_some_and(|u| u.name == "Owner"), &format!("five wrong PINs pause that name only ({said})"), f);

    // Shop hours that leave out now: Kiran's sign-in is marked.
    go(c, "settings");
    let now = retail_store::clock::now_string();
    let m: u32 = now[11..13].parse::<u32>().unwrap_or(0) * 60 + now[14..16].parse::<u32>().unwrap_or(0);
    let choices = retail_store::owners::ShopHours::choices();
    let i = (0..choices.len() - 1).find(|i| !(choices[*i]..choices[*i] + 30).contains(&m)).unwrap_or(0);
    a.set_sh_open(i as i32 + 1);
    a.set_sh_close(i as i32 + 2);
    a.invoke_save_shop_hours();
    let set = c.store.borrow().shop_hours().ok().flatten().is_some();
    app.invoke_sign_out();
    sign_in_as(c, "Kiran", "8316");
    let t = retail_store::clock::today();
    app.invoke_sign_out();
    sign_in_as(c, "Owner", "4826");
    let kiran = c.store.borrow().by_person(t, t).unwrap_or_default().into_iter().find(|p| p.name == "Kiran");
    check(set && kiran.is_some_and(|k| k.outside_hours >= 1 && k.note.contains("outside shop hours")), "a sign-in outside the shop's hours is marked in By person", f);
    go(c, "settings");
    a.set_sh_open(0);
    a.set_sh_close(0);
    a.invoke_save_shop_hours();
    check(c.store.borrow().shop_hours().ok().flatten().is_none(), "the owner clears the shop's hours", f);
}

/// PRD §24 Release hardening R3: a failure leaves a note without shop data, and the owner's
/// Home says so until they press Got it.
fn crash_note(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: a note when the app closes unexpectedly");
    let dir = std::env::temp_dir().join("local-retail-selftest").join("crash-notes-test");
    let _ = std::fs::remove_dir_all(&dir);
    crate::crash::install(&dir);
    let _ = std::panic::catch_unwind(|| panic!("a made-up failure for the self-test"));
    let notes = crate::crash::unseen(&dir);
    let text = notes.first().and_then(|(p, _)| std::fs::read_to_string(p).ok()).unwrap_or_default();
    check(notes.len() == 1 && text.contains("made-up failure") && text.contains(env!("CARGO_PKG_VERSION")), "a failure leaves a note with the time, version, and what failed", f);
    *c.data_dir.borrow_mut() = Some(dir.clone());
    go(c, "home");
    let ui = c.ui();
    let h = ui.global::<crate::Home>();
    let shown = (0..h.get_work().row_count()).filter_map(|i| h.get_work().row_data(i)).any(|w| w.target == "crash-seen" && w.title.contains("closed unexpectedly"));
    h.invoke_open("crash-seen".into());
    let gone = !(0..h.get_work().row_count()).filter_map(|i| h.get_work().row_data(i)).any(|w| w.target == "crash-seen");
    check(shown && gone && crate::crash::unseen(&dir).is_empty(), "the owner's Home says the app closed unexpectedly, until Got it", f);
    *c.data_dir.borrow_mut() = None;
}

/// PRD §24 Release hardening R4: with the computer's date before the last bill, Home says so
/// and a new bill is refused with what to do.
/// Mistakes put right (the user, 2026-11-24): a size's stock corrected on the product page,
/// and a product nothing used deleted.
fn mistakes(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: mistakes put right");
    let ui = c.ui();
    let p = ui.global::<Products>();
    let with_stock = c.store.borrow().products("").unwrap_or_default().into_iter().find_map(|x| c.store.borrow().product_variants(x.id).ok()?.into_iter().find(|v| v.on_hand.milli() > 0));
    let Some(v) = with_stock else { return check(false, "a size with stock to correct", f) };
    open_detail(c, v.product_id);
    p.invoke_open_correct(v.variant_id as i32);
    let up = retail_domain::Qty(v.on_hand.milli() + 1000);
    p.set_cs_count(up.to_string().into());
    p.set_cs_why("Found one more on the shelf".into());
    p.invoke_save_correct();
    let now = c.store.borrow().variant(v.variant_id).map(|x| x.on_hand).unwrap_or_default();
    check(!p.get_cs_open() && now == up && c.store.borrow().books_balance().unwrap_or(false), "Correct stock sets a size's stock, and the books stay balanced", f);
    p.invoke_open_correct(v.variant_id as i32);
    p.set_cs_count(v.on_hand.to_string().into());
    p.invoke_save_correct();
    // A product added by mistake goes; one with stock does not.
    p.invoke_delete_product();
    check(!p.get_del_open(), "a product with stock cannot be deleted", f);
    let owner = c.actor();
    let pid = c.store.borrow().products("bedsheet").ok().and_then(|v| v.first().map(|x| x.id));
    if let Some(pid) = pid {
        open_detail(c, pid);
        let _ = owner;
        p.invoke_delete_product();
        p.invoke_delete_confirmed();
        check(c.store.borrow().products("bedsheet").unwrap_or_default().is_empty(), "a product nothing used is deleted", f);
    }
    go(c, "home");
}

/// The shop's own words for the boxes (PRD §7.1a), from Settings to Add product and back.
fn box_names(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: the shop's words for the boxes");
    let ui = c.ui();
    let a = ui.global::<crate::Admin>();
    let p = ui.global::<crate::Products>();
    go(c, "settings");
    a.set_s_name_brand("Company".into());
    a.set_s_name_model("Design".into());
    a.invoke_save_box_names();
    check(p.get_brand_label() == "Company" && p.get_model_label() == "Design" && p.get_item_label() == "Item", "Settings renames Brand and Model on Add product", f);
    a.set_s_name_brand("".into());
    a.set_s_name_model("".into());
    a.invoke_save_box_names();
    check(p.get_brand_label() == "Brand" && p.get_model_label() == "Model or design", "empty names go back to the usual ones", f);
    go(c, "home");
}

/// Puts a brand and a model on Add product, adding them to the lists first: every product
/// has both (the user, 2026-11-24).
fn brand_and_model(c: &Shared, p: &Products, brand: &str, model: &str) {
    use retail_store::details::Detail;
    let owner = c.actor();
    let _ = c.store.borrow_mut().add_detail_value(&owner, Detail::Brand, brand);
    let _ = c.store.borrow_mut().add_detail_value(&owner, Detail::Model(brand.into()), model);
    p.set_brand(brand.into());
    p.set_model(model.into());
}

/// The item decides how it is sold, and items have sub-items (PRD §7.1a), on Add product.
fn items_decide(c: &Shared, f: &mut Vec<String>) {
    use crate::lists::{ITEM, SUB_ITEM};
    eprintln!("selftest: items decide how they are sold");
    let ui = c.ui();
    let p = ui.global::<crate::Products>();
    go(c, "product-new");
    p.invoke_start_empty();
    // A new item asks how it is sold.
    p.set_item("Bedsheet".into());
    p.invoke_detail_add(ITEM, "Bedsheet".into());
    check(p.get_is_open() && p.get_is_item() == "Bedsheet", "adding an item asks how it is sold", f);
    p.set_is_sold(1);
    p.set_is_hsn("6302".into());
    p.invoke_is_save();
    check(!p.get_is_open() && p.get_kind() == 1 && p.get_hsn() == "6302" && p.get_item_sold().contains("one piece per colour"), "the item sets Add product: one piece per colour, its HSN", f);
    // A sub-item of that item, then the product's name.
    p.set_sub_item("Double".into());
    p.invoke_detail_add(SUB_ITEM, "Double".into());
    let subs = c.store.borrow().detail_values(retail_store::details::Detail::SubItem("Bedsheet".into())).unwrap_or_default();
    check(subs.iter().any(|v| v.name == "Double"), "a sub-item goes on its item's own list", f);
    p.invoke_detail_picked(crate::lists::COLOURS, c.store.borrow().detail_values(retail_store::details::Detail::Colour).unwrap_or_default().first().map(|v| v.name.clone()).unwrap_or_default().into());
    p.set_price("899".into());
    // No brand or model: refused (the user, 2026-11-24), then given them.
    p.invoke_save();
    check(!p.get_error().is_empty() && c.store.borrow().products("bedsheet").unwrap_or_default().is_empty(), "a product without a brand and model is refused", f);
    brand_and_model(c, &p, "Bombay Dyeing", "Classic");
    p.invoke_save();
    let made = c.store.borrow().products("bedsheet").unwrap_or_default();
    check(made.first().is_some_and(|x| x.name == "Bombay Dyeing Double Bedsheet CLASSIC" && x.kind == retail_store::catalog::ProductKind::Saree), &format!("the product is named with its sub-item and sold as its item says ({:?})", made.first().map(|x| &x.name)), f);
    go(c, "home");
}

/// Updates (PRD §24 Updates): the self-test never looks on the internet; it checks the card's
/// rules: only the owner installs, and never while a bill is being made.
fn updates(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: updates");
    let ui = c.ui();
    let app = ui.global::<crate::App>();
    check(!app.get_updates_ready() && app.get_update_status().contains("off"), "the self-test does not look for updates", f);
    app.set_update_version("9.9.9".into());
    app.set_toast_text("".into());
    app.invoke_update_ask();
    check(c.is_owner() && !app.get_update_confirm() && app.get_toast_text().contains("Check now"), "Update with nothing downloaded asks to check first", f);
    app.invoke_update_later();
    check(app.get_update_hidden(), "Later hides the update card", f);
    app.set_update_version("".into());
    app.set_update_hidden(false);
}

fn wrong_date(c: &Shared, f: &mut Vec<String>) {
    eprintln!("selftest: a wrong computer date");
    let ahead = retail_store::clock::fmt_date(retail_store::clock::today() + time::Duration::days(3));
    let last: Option<(i64, String)> = c.store.borrow().conn().query_row("SELECT id, date FROM sales_invoices ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).ok();
    let Some((id, was)) = last else { return check(false, "a bill to move", f) };
    let _ = c.store.borrow().conn().execute(&format!("UPDATE sales_invoices SET date = ?1 WHERE id = {id}"), [&ahead]);
    go(c, "home");
    let ui = c.ui();
    let h = ui.global::<crate::Home>();
    let warned = (0..h.get_work().row_count()).filter_map(|i| h.get_work().row_data(i)).any(|w| w.target == "clock");
    let refused = c.store.borrow().clock_behind().ok().flatten().is_some();
    // The app opens on New bill, so it says so there too, before anything is scanned.
    go(c, "bill");
    let on_bill = !ui.global::<crate::Bill>().get_clock_note().is_empty();
    let _ = c.store.borrow().conn().execute(&format!("UPDATE sales_invoices SET date = ?1 WHERE id = {id}"), [&was]);
    go(c, "home");
    let cleared = !(0..h.get_work().row_count()).filter_map(|i| h.get_work().row_data(i)).any(|w| w.target == "clock");
    go(c, "bill");
    let bill_cleared = ui.global::<crate::Bill>().get_clock_note().is_empty();
    check(warned && refused && cleared, "Home says the computer's date is wrong while it is before the last bill", f);
    check(on_bill && bill_cleared, "New bill says it too, and stops saying it once the date is right", f);
}
