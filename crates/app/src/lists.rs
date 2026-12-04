//! The shop's lists on the Products screens (PRD §7.1, §19.5): every detail of a product is
//! picked from a list, never typed freely. This holds the pickers on Add product, Edit details,
//! and Add a size or colour (brand, item, model, sizes and colours as
//! chips, and the product's other details such as fabric), filling Add product in from a
//! picked brand's or item's last product, and the Lists window where the owner adds, renames,
//! merges, and removes values, and adds or removes a detail.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use retail_store::catalog::{ProductKind, ProductTemplate};
use retail_store::cuts::detail_key;
use retail_store::details::{Detail, DetailValue};
use slint::{ComponentHandle, Model, SharedString};

use crate::{DetailRow, ListRow, Products, Shared, Suggestion, fmt};

/// Field ids (see the Products global): Add product.
pub const BRAND: i32 = 0;
pub const SECTION: i32 = 1;
pub const CATEGORY: i32 = 2;
pub const ITEM: i32 = 3;
pub const MODEL: i32 = 4;
pub const SIZES: i32 = 5;
pub const COLOURS: i32 = 6;
/// A kind of the item (PRD §7.1a), from the item's own list.
pub const SUB_ITEM: i32 = 7;
/// Edit details: the same, plus 10.
pub const EDIT: i32 = 10;
/// The other details' rows on Add product and in Edit details.
pub const ROWS: i32 = 100;
pub const EDIT_ROWS: i32 = 200;
/// A list's drop-down shows every value (it scrolls after six).
const LIST_ALL: usize = 1_000;

/// How many field ids have an error slot.
const SLOTS: usize = 30;

/// What the lists remember between callbacks.
#[derive(Default)]
pub struct Lists {
    /// The Lists window's lists, in its menu's order, and the rows of the one shown.
    lists: RefCell<Vec<Detail>>,
    values: RefCell<Vec<DetailValue>>,
    /// The row being renamed.
    renaming: Cell<usize>,
    /// Whose models the Lists window shows (as spelled; empty for those without a brand).
    model_brand: RefCell<String>,
    /// Whose sub-items the Lists window shows (as spelled).
    sub_parent: RefCell<String>,
    /// The item whose setting is being changed, and whether from Edit details.
    setting_item: RefCell<String>,
    /// Whether the window is adding a value rather than renaming one, or adding a detail.
    adding: Cell<bool>,
    adding_kind: Cell<bool>,
    /// The brand and item (as matched) Add product was last filled in from, so picking it
    /// again does not undo changes made since.
    pub filled_brand: RefCell<String>,
    pub filled_item: RefCell<String>,
    /// Sizes and colours picked on Add product.
    pub sizes: RefCell<Vec<String>>,
    pub colours: RefCell<Vec<String>>,
    /// The other details on Add product and in Edit details: (detail, value).
    pub rows: RefCell<Vec<(String, String)>>,
    pub edit_rows: RefCell<Vec<(String, String)>>,
    /// The details the menu under each can add, in its order (after "Add a detail").
    more: RefCell<Vec<String>>,
    edit_more: RefCell<Vec<String>>,
}

/// "1 product", "12 products"
pub fn count_note(n: i64) -> String {
    if n == 1 { "1 product".into() } else { format!("{n} products") }
}

/// A value's words with single spaces.
pub fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The list a field picks from. The model picks from the list of the brand on the same form
/// (Add product or Edit details): each brand has its own models.
fn detail_of(p: &Products, l: &Lists, id: i32) -> Detail {
    match id {
        ROWS..EDIT_ROWS => l.rows.borrow().get((id - ROWS) as usize).map(|r| Detail::Other(r.0.clone())).unwrap_or_default(),
        EDIT_ROWS.. => l.edit_rows.borrow().get((id - EDIT_ROWS) as usize).map(|r| Detail::Other(r.0.clone())).unwrap_or_default(),
        _ => match id % 10 {
            1 => Detail::Section,
            2 => Detail::Category,
            3 => Detail::Item,
            4 => Detail::Model(if id >= EDIT { p.get_ep_brand() } else { p.get_brand() }.to_string()),
            7 => Detail::SubItem(if id >= EDIT { p.get_ep_item() } else { p.get_item() }.to_string()),
            5 => Detail::Size,
            6 => Detail::Colour,
            _ => Detail::Brand,
        },
    }
}

fn is_chips(id: i32) -> bool {
    id == SIZES || id == COLOURS
}

/// What a field holds now.
fn text_of(p: &Products, l: &Lists, id: i32) -> String {
    match id {
        BRAND => p.get_brand().into(),
        SECTION => p.get_department().into(),
        CATEGORY => p.get_category().into(),
        ITEM => p.get_item().into(),
        MODEL => p.get_model().into(),
        SUB_ITEM => p.get_sub_item().into(),
        17 => p.get_ep_sub_item().into(),
        SIZES => p.get_size_text().into(),
        COLOURS => p.get_colour_text().into(),
        10 => p.get_ep_brand().into(),
        11 => p.get_ep_section().into(),
        12 => p.get_ep_category().into(),
        13 => p.get_ep_item().into(),
        14 => p.get_ep_model().into(),
        ROWS..EDIT_ROWS => l.rows.borrow().get((id - ROWS) as usize).map(|r| r.1.clone()).unwrap_or_default(),
        _ => l.edit_rows.borrow().get((id - EDIT_ROWS) as usize).map(|r| r.1.clone()).unwrap_or_default(),
    }
}

/// Puts a value in a field (a chip for sizes and colours).
fn set_text(p: &Products, l: &Lists, id: i32, value: &str) {
    let v: SharedString = value.into();
    match id {
        BRAND => p.set_brand(v),
        SECTION => p.set_department(v),
        CATEGORY => p.set_category(v),
        ITEM => p.set_item(v),
        MODEL => p.set_model(v),
        SUB_ITEM => p.set_sub_item(v),
        17 => p.set_ep_sub_item(v),
        SIZES | COLOURS => {
            let chips = if id == SIZES { &l.sizes } else { &l.colours };
            if !value.is_empty() && !chips.borrow().iter().any(|c| detail_key(c) == detail_key(value)) {
                chips.borrow_mut().push(value.to_string());
            }
            if id == SIZES { p.set_size_text("".into()) } else { p.set_colour_text("".into()) }
            show_chips(p, l);
        }
        10 => p.set_ep_brand(v),
        11 => p.set_ep_section(v),
        12 => p.set_ep_category(v),
        13 => p.set_ep_item(v),
        14 => p.set_ep_model(v),
        ROWS..EDIT_ROWS => {
            if let Some(r) = l.rows.borrow_mut().get_mut((id - ROWS) as usize) {
                r.1 = value.to_string();
            }
        }
        _ => {
            if let Some(r) = l.edit_rows.borrow_mut().get_mut((id - EDIT_ROWS) as usize) {
                r.1 = value.to_string();
            }
        }
    }
}

pub fn show_chips(p: &Products, l: &Lists) {
    p.set_size_chips(fmt::strings(l.sizes.borrow().iter().cloned()));
    p.set_colour_chips(fmt::strings(l.colours.borrow().iter().cloned()));
}

/// Shows a field's error under it ("" clears it).
fn set_error(p: &Products, l: &Lists, id: i32, text: &str) {
    if id >= ROWS {
        let edit = id >= EDIT_ROWS;
        let i = (id - if edit { EDIT_ROWS } else { ROWS }) as usize;
        let model = if edit { p.get_ep_details() } else { p.get_details() };
        if let Some(mut row) = model.row_data(i).filter(|r| r.error != text) {
            row.error = text.into();
            model.set_row_data(i, row);
        }
        let _ = l;
        return;
    }
    let mut v: Vec<SharedString> = (0..p.get_field_errors().row_count()).filter_map(|r| p.get_field_errors().row_data(r)).collect();
    v.resize(SLOTS, SharedString::default());
    if v[id as usize] == text {
        return;
    }
    v[id as usize] = text.into();
    p.set_field_errors(fmt::model(v));
}

fn suggestion_model(list: &[DetailValue]) -> slint::ModelRc<Suggestion> {
    fmt::model(list.iter().map(|v| Suggestion { value: v.name.clone().into(), note: if v.products == 0 { "not used yet".into() } else { count_note(v.products).into() } }).collect())
}

/// Empties every picker's list and error.
pub fn clear(p: &Products) {
    p.set_sug(fmt::model(vec![]));
    p.set_sug_slot(-1);
    p.set_sug_add("".into());
    p.set_sug_note("".into());
    p.set_sug_rename(fmt::model(vec![]));
    p.set_field_errors(fmt::model(vec![SharedString::default(); SLOTS]));
}

/// Fills a picker's list for what is typed: the list values that match, and any it looks
/// like; when it is not on the list, a note saying so and, for the owner, a row to add it.
fn typed(ctx: &Shared, l: &Lists, id: i32, text: &str, limit: usize) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let detail = detail_of(&p, l, id);
    let store = ctx.store.borrow();
    let mut list = store.suggest_detail(detail.clone(), text, limit).unwrap_or_default();
    if is_chips(id) {
        // Values already chosen are not offered again.
        let chosen = if id == SIZES { l.sizes.borrow().clone() } else { l.colours.borrow().clone() };
        list.retain(|v| !chosen.iter().any(|c| detail_key(c) == v.key));
    }
    let t = tidy(text);
    let (mut add, mut note) = (String::new(), String::new());
    if store.listed_value(detail.clone(), &t).ok().flatten().is_none() {
        if t.is_empty() {
            if list.is_empty() {
                note = format!("No {} on your list yet.{}", detail.plural(), if ctx.is_owner() { " Type a name to add one." } else { "" });
            }
        } else {
            // While what is typed still matches values on the list, the matches are enough:
            // no note, and the Add row only from three letters (a new value may start like
            // one already there). When nothing matches, say so and offer any look-alike.
            let matched = !list.is_empty();
            let alikes = store.look_alikes(detail.clone(), &t).unwrap_or_default();
            let all = store.detail_values(detail.clone()).unwrap_or_default();
            for a in &alikes {
                if !list.iter().any(|v| &v.name == a)
                    && let Some(v) = all.iter().find(|v| &v.name == a)
                {
                    list.push(v.clone());
                }
            }
            if !matched {
                note = match alikes.first() {
                    Some(a) => format!("{t} is not on your list of {}. Did you mean {a}?", detail.plural()),
                    None => format!("{t} is not on your list of {}.", detail.plural()),
                };
                if !ctx.is_owner() {
                    note.push_str(" Pick one, or ask the owner to add it.");
                }
            }
            if ctx.is_owner() && (!matched || t.chars().count() >= 3) {
                add = if alikes.is_empty() { format!("Add {t} as a new {}", detail.noun()) } else { format!("Add {t} anyway") };
            }
        }
    }
    drop(store);
    p.set_sug(suggestion_model(&list));
    p.set_sug_slot(id);
    p.set_sug_add(add.into());
    p.set_sug_note(note.into());
    set_error(&p, l, id, "");
}

/// "Jockey, Menswear, Innerwear, HSN 6107, sizes S M L XL"
pub fn template_summary(t: &ProductTemplate, with_brand: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    for v in [if with_brand { t.brand.as_str() } else { "" }] {
        if !v.is_empty() {
            parts.push(v.to_string());
        }
    }
    parts.push(format!("HSN {}", t.hsn));
    if !t.sizes.is_empty() {
        parts.push(format!("sizes {}", t.sizes.join(", ")));
    }
    for (k, v) in &t.attributes {
        parts.push(format!("{} {v}", k.to_lowercase()));
    }
    parts.join(", ")
}

/// The details a product of this type starts with when nothing is filled in from an earlier
/// one: a saree's fabric, weave, and blouse piece; anything else's fabric.
/// The details a new product starts with: every detail the owner has added (the user,
/// 2026-11-21: after brand, item, and model it is up to the owner), each left empty; none
/// for a shop that has added none.
fn default_rows(ctx: &Shared, _kind: ProductKind) -> Vec<(String, String)> {
    ctx.store.borrow().detail_kinds().unwrap_or_default().into_iter().map(|k| (k, String::new())).collect()
}

/// A product's details in the order the shop keeps its details (Fabric, Weave, Blouse
/// piece), not alphabetically as they are saved.
fn in_shop_order(ctx: &Shared, mut rows: Vec<(String, String)>) -> Vec<(String, String)> {
    let kinds = ctx.store.borrow().detail_kinds().unwrap_or_default();
    rows.sort_by_key(|(k, _)| kinds.iter().position(|x| detail_key(x) == detail_key(k)).unwrap_or(usize::MAX));
    rows
}

/// Shows the other details' rows and the menu of details that can be added.
pub fn show_rows(ctx: &Shared, l: &Lists, edit: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let rows = in_shop_order(ctx, if edit { l.edit_rows.borrow().clone() } else { l.rows.borrow().clone() });
    if edit { *l.edit_rows.borrow_mut() = rows.clone() } else { *l.rows.borrow_mut() = rows.clone() }
    let kinds = ctx.store.borrow().detail_kinds().unwrap_or_default();
    let more: Vec<String> = kinds.into_iter().filter(|k| !rows.iter().any(|(r, _)| detail_key(r) == detail_key(k))).collect();
    let model = fmt::model(rows.iter().map(|(k, v)| DetailRow { name: k.clone().into(), value: v.clone().into(), error: "".into() }).collect());
    let menu = fmt::strings(std::iter::once("Add a detail…".to_string()).chain(more.iter().cloned()));
    if edit {
        p.set_ep_details(model);
        p.set_ep_more_details(menu);
        *l.edit_more.borrow_mut() = more;
    } else {
        p.set_details(model);
        p.set_more_details(menu);
        *l.more.borrow_mut() = more;
    }
}

/// Starts Add product's sizes, colours, and details: from a product filled in from, or the
/// type's defaults.
pub fn start_form(ctx: &Shared, l: &Lists, from: Option<&ProductTemplate>, kind: ProductKind) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    l.colours.borrow_mut().clear();
    *l.sizes.borrow_mut() = match from {
        Some(t) if t.kind != ProductKind::Saree => t.sizes.clone(),
        _ => vec![],
    };
    *l.rows.borrow_mut() = match from {
        Some(t) if !t.attributes.is_empty() => t.attributes.clone(),
        _ => default_rows(ctx, kind),
    };
    p.set_size_text("".into());
    p.set_colour_text("".into());
    show_chips(&p, l);
    show_rows(ctx, l, false);
}

/// When the type changes and no detail has a value yet, its default details.
pub fn kind_changed(ctx: &Shared, l: &Lists, kind: ProductKind) {
    if l.rows.borrow().iter().all(|(_, v)| v.trim().is_empty()) {
        *l.rows.borrow_mut() = default_rows(ctx, kind);
        show_rows(ctx, l, false);
    }
    if kind == ProductKind::Saree {
        l.sizes.borrow_mut().clear();
        show_chips(&ctx.ui().global::<Products>(), l);
    }
}

/// Fills Add product from `t`, the last product of a brand or item just picked. With
/// `keep`, a section, category, sizes, or details already chosen stay as they are (picking
/// the item never undoes what was just picked); the type and HSN follow the item.
fn fill_from(ctx: &Shared, l: &Lists, t: &ProductTemplate, what: &str, keep: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    // The type follows too, so a saree's details never sit on a garment.
    p.set_kind(crate::products::KINDS.iter().position(|k| *k == t.kind).unwrap_or(0) as i32);
    p.set_hsn_help(crate::products::hsn_help(t.kind).into());
    p.set_hsn(t.hsn.clone().into());
    if !keep || l.sizes.borrow().is_empty() || t.kind == ProductKind::Saree {
        *l.sizes.borrow_mut() = if t.kind == ProductKind::Saree { vec![] } else { t.sizes.clone() };
    }
    show_chips(&p, l);
    if !keep || l.rows.borrow().iter().all(|(_, v)| v.trim().is_empty()) {
        *l.rows.borrow_mut() = if t.attributes.is_empty() { default_rows(ctx, t.kind) } else { t.attributes.clone() };
    }
    show_rows(ctx, l, false);
    p.set_carried(format!("Filled in from {what}'s last product, {}: {}, {}. Change anything that is different.", t.name, retail_store::items::SoldAs::from_kind(t.kind).label().to_lowercase(), template_summary(t, false)).into());
}

/// Fills Add product's details from the last product of the brand just picked, unless the
/// form was already filled in from that brand.
fn fill_from_brand(ctx: &Shared, l: &Lists, brand: &str) {
    let key = detail_key(brand);
    if key.is_empty() || *l.filled_brand.borrow() == key {
        return;
    }
    *l.filled_brand.borrow_mut() = key;
    if let Some(t) = ctx.store.borrow().last_product(Some(brand)).ok().flatten() {
        fill_from(ctx, l, &t, brand, false);
    }
}

/// Fills Add product's details from the last product of the item just picked (a vest's sizes
/// and section), unless the form was already filled in from that item.
fn fill_from_item(ctx: &Shared, l: &Lists, item: &str) {
    let key = detail_key(item);
    if key.is_empty() || *l.filled_item.borrow() == key {
        return;
    }
    *l.filled_item.borrow_mut() = key;
    let t = ctx.store.borrow().last_product_with(Detail::Item, item).ok().flatten();
    if let Some(t) = t {
        fill_from(ctx, l, &t, item, true);
    }
}

/// After the brand (or the item) changes on Add product (`base` 0) or Edit details (`base`
/// EDIT): a model (or sub-item) that is not on the new brand's (item's) list is marked under
/// its box at once.
fn check_model(ctx: &Shared, l: &Lists, base: i32) {
    check_child(ctx, l, base + MODEL);
}

fn check_child(ctx: &Shared, l: &Lists, id: i32) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let model = text_of(&p, l, id);
    let detail = detail_of(&p, l, id);
    let missing = !model.trim().is_empty() && ctx.store.borrow().listed_value(detail.clone(), &model).ok().flatten().is_none();
    let text = if missing {
        format!("{} is not on your list of {}. Pick one of them, or leave it empty.", tidy(&model), detail.plural())
    } else {
        String::new()
    };
    set_error(&p, l, id, &text);
}

/// Marks every field of the form (`edit` false) or Edit details whose value is not on its
/// list, under the field; true when any is not, or when the item is missing.
pub fn mark_unlisted(ctx: &Shared, l: &Lists, edit: bool) -> bool {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let base = if edit { EDIT } else { 0 };
    let rows_base = if edit { EDIT_ROWS } else { ROWS };
    let n_rows = if edit { l.edit_rows.borrow().len() } else { l.rows.borrow().len() } as i32;
    let ids: Vec<i32> = [BRAND, ITEM, SUB_ITEM, MODEL].iter().map(|i| base + i).chain((0..n_rows).map(|i| rows_base + i)).collect();
    let mut any = false;
    for id in ids {
        let v = text_of(&p, l, id);
        let detail = detail_of(&p, l, id);
        let missing = !v.trim().is_empty() && ctx.store.borrow().listed_value(detail.clone(), &v).ok().flatten().is_none();
        // Brand, item, and model must be filled (the user, 2026-11-24); the sub-item may be
        // left empty.
        let required = id == base + ITEM || id == base + BRAND || id == base + MODEL;
        let text = if required && v.trim().is_empty() {
            let d = detail_of(&p, l, id);
            format!("Pick the {}. Every product has one.", d.noun())
        } else if missing {
            if ctx.is_owner() {
                format!("Not on your list of {}. Pick one, or add it from the list under the box.", detail.plural())
            } else {
                format!("Not on your list of {}. Pick one, or ask the owner to add it.", detail.plural())
            }
        } else {
            String::new()
        };
        any |= !text.is_empty();
        set_error(&p, l, id, &text);
    }
    any
}

fn load_details(ctx: &Shared, l: &Lists) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let lists = ctx.store.borrow().all_details().unwrap_or_default();
    p.set_details_lists(fmt::strings(lists.iter().map(|d| match d {
        Detail::Other(name) => name.clone(),
        // One brand's models, one item's sub-items: named for them all.
        Detail::Model(_) | Detail::SubItem(_) => {
            let n = retail_store::names::current();
            capital(&retail_store::names::plural(if matches!(d, Detail::Model(_)) { &n.model } else { &n.sub_item }))
        }
        d => capital(&d.plural()),
    })));
    let i = (p.get_details_view().max(0) as usize).min(lists.len().saturating_sub(1));
    p.set_details_view(i as i32);
    *l.lists.borrow_mut() = lists;
    // Sub-items are always one item's: the first item until another is chosen.
    if matches!(shown(&p, l), Detail::SubItem(_)) && tidy(&l.sub_parent.borrow()).is_empty() {
        let first = ctx.store.borrow().detail_values(Detail::Item).unwrap_or_default().into_iter().next().map(|v| v.name);
        *l.sub_parent.borrow_mut() = first.unwrap_or_default();
    }
    let detail = shown(&p, l);
    p.set_details_other(matches!(detail, Detail::Other(_)));
    // Models are kept brand by brand, and sub-items item by item: the window shows one
    // brand's or one item's at a time.
    p.set_details_model(matches!(detail, Detail::Model(_) | Detail::SubItem(_)));
    if matches!(detail, Detail::Model(_)) {
        let brands: Vec<String> = ctx.store.borrow().detail_values(Detail::Brand).unwrap_or_default().into_iter().map(|v| v.name).collect();
        let at = brands.iter().position(|b| detail_key(b) == detail_key(&l.model_brand.borrow())).map(|i| i + 1).unwrap_or(0);
        p.set_details_parent(retail_store::names::current().brand.into());
        p.set_details_brands(fmt::strings(std::iter::once(format!("No {}", Detail::Brand.noun())).chain(brands)));
        p.set_details_brand(at as i32);
    }
    if matches!(detail, Detail::SubItem(_)) {
        let items: Vec<String> = ctx.store.borrow().detail_values(Detail::Item).unwrap_or_default().into_iter().map(|v| v.name).collect();
        let at = items.iter().position(|b| detail_key(b) == detail_key(&l.sub_parent.borrow()));
        p.set_details_parent(retail_store::names::current().item.into());
        p.set_details_brands(fmt::strings(items));
        p.set_details_brand(at.map(|i| i as i32).unwrap_or(-1));
    }
    let store = ctx.store.borrow();
    let values = store.detail_values(detail.clone()).unwrap_or_default();
    let without = store.products_without(detail.clone()).unwrap_or(0);
    let used = store.products_with(detail.clone()).unwrap_or(0);
    drop(store);
    let (name, plural) = (detail.noun(), detail.plural());
    let mut summary = match values.len() {
        0 => format!("No {plural} on your list yet."),
        1 => format!("1 {name} on your list, on {}.", count_note(used)),
        n => format!("{n} {plural} on your list, on {}.", count_note(used)),
    };
    if without > 0 {
        summary.push_str(&format!(" {} {} no {name}.", count_note(without), if without == 1 { "has" } else { "have" }));
    }
    if let Detail::SubItem(item) = &detail {
        summary.push_str(&if tidy(item).is_empty() {
            " Each item has its own sub-items (Formal and Casual for Shirt). Choose an item above to see its sub-items.".to_string()
        } else {
            format!(" Each item has its own sub-items: these are offered only for {} products.", tidy(item))
        });
    }
    if detail == Detail::Item {
        summary.push_str(" Click an item to set how it is sold and its usual HSN.");
    }
    if let Detail::Model(brand) = &detail {
        summary.push_str(&if tidy(brand).is_empty() {
            " Each brand has its own models; these are for products without a brand. Choose a brand above to see its models.".to_string()
        } else {
            format!(" Each brand has its own models: these are offered only for {} products.", tidy(brand))
        });
    }
    let a_name = a_or_an(&name);
    summary.push_str(&format!(
        " Adding or editing a product picks from this list, and nothing else can be used. Rename changes {a_name} on every product, and renaming it to another {name}'s name makes the two one. Remove takes off {a_name} no product uses."
    ));
    p.set_details_summary(summary.into());
    p.set_details_name(detail.label().into());
    p.set_add_button(format!("Add {a_name}").into());
    let settings: Vec<String> = if detail == Detail::Item {
        let store = ctx.store.borrow();
        values.iter().map(|v| item_line(&store.item_setting(&v.name).unwrap_or_default())).collect()
    } else {
        vec![]
    };
    p.set_details_rows(fmt::model(
        values
            .iter()
            .enumerate()
            .map(|(i, v)| ListRow {
                id: i as i32,
                title: v.name.clone().into(),
                sub: [
                    settings.get(i).cloned().unwrap_or_default(),
                    if !v.other_spellings.is_empty() {
                        format!("Also written {}", v.other_spellings.join(", "))
                    } else if v.products == 0 {
                        "Not used yet".into()
                    } else {
                        String::new()
                    },
                ]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
                .into(),
                a: v.products.to_string().into(),
                ..Default::default()
            })
            .collect(),
    ));
    *l.values.borrow_mut() = values;
}

/// The list the Lists window shows (for models, the brand chosen above the list).
fn shown(p: &Products, l: &Lists) -> Detail {
    match l.lists.borrow().get(p.get_details_view().max(0) as usize).cloned().unwrap_or_default() {
        Detail::Model(_) => Detail::Model(l.model_brand.borrow().clone()),
        Detail::SubItem(_) => Detail::SubItem(l.sub_parent.borrow().clone()),
        d => d,
    }
}

/// What renaming the chosen value to `typed` will do, and whether it renames or merges.
fn rename_effect(detail: &Detail, values: &[DetailValue], from: &DetailValue, typed: &str) -> (String, &'static str) {
    let (name, to) = (detail.noun(), tidy(typed));
    let key = detail_key(&to);
    let (text, action) = if to.is_empty() {
        (format!("Type the new name of the {name}."), "Rename")
    } else if key == from.key {
        if to == from.name && from.other_spellings.is_empty() {
            ("That is its name now.".to_string(), "Rename")
        } else {
            (format!("It will be spelled \"{to}\" on the list and on all its {}.", count_note(from.products)), "Rename")
        }
    } else if let Some(other) = values.iter().find(|v| v.key == key) {
        (
            format!(
                "{} and {} become one {name}, \"{}\", on {} ({} and {}). Reports show their sales together.",
                from.name,
                other.name,
                other.name,
                count_note(from.products + other.products),
                from.products,
                other.products
            ),
            "Merge",
        )
    } else if from.products == 0 {
        (format!("{} will be called \"{to}\" on the list.", from.name), "Rename")
    } else {
        (format!("The {} with {name} {} will have {name} \"{to}\". Reports show their sales under the new name.", count_note(from.products), from.name), "Rename")
    };
    let names = if detail.in_name() { " Their names change with it." } else { "" };
    (format!("{text}{names} Bills already made are not changed."), action)
}

/// How a box writes a value of `detail` as it is typed, as the store spells it
/// (retail_store::details::spelling): "caps" or "proper".
fn casing_of(detail: &Detail) -> &'static str {
    match detail {
        Detail::Model(_) | Detail::Size | Detail::Colour => "caps",
        _ => "proper",
    }
}

/// What adding `typed` to the list will do.
fn add_effect(ctx: &Shared, detail: &Detail, typed: &str) -> (String, &'static str) {
    let t = tidy(typed);
    let store = ctx.store.borrow();
    if t.is_empty() {
        return (format!("Type the name of the new {}.", detail.noun()), "Add");
    }
    if let Some(name) = store.listed_value(detail.clone(), &t).ok().flatten() {
        return (format!("{name} is already on your list of {}.", detail.plural()), "Add");
    }
    match store.look_alikes(detail.clone(), &t).unwrap_or_default().first() {
        Some(a) => (format!("Looks like {a}, already on your list. Check the spelling before adding {t}."), "Add anyway"),
        None => (format!("Adds {t} to your {}, ready to pick when adding a product.", detail.plural()), "Add"),
    }
}

/// Opens the window's add view, for a value or (`kind`) a new detail.
fn open_add(ctx: &Shared, l: &Lists, kind: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    l.adding.set(true);
    l.adding_kind.set(kind);
    let detail = shown(&p, l);
    p.set_rename_casing(if kind { "proper".into() } else { casing_of(&detail).into() });
    if kind {
        p.set_rename_title("New detail".into());
        p.set_rename_effect("A detail every product can have, such as Sleeve, Fit, or Season. After adding it, add its values to its list; then Add product can pick them.".into());
        p.set_rename_action("Add detail".into());
    } else {
        p.set_rename_title(format!("Add {}", a_or_an(&detail.noun())).into());
        let (effect, action) = add_effect(ctx, &detail, "");
        p.set_rename_effect(effect.into());
        p.set_rename_action(action.into());
    }
    p.set_rename_to("".into());
    p.set_sug_rename(fmt::model(vec![]));
    p.set_dialog_error("".into());
    p.set_rename_open(true);
}

pub fn wire(ctx: &Shared, lists: &Rc<Lists>) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();

    let (c, l) = (ctx.clone(), lists.clone());
    p.on_detail_typed(move |id, text| {
        // Detail rows keep what is typed here; the other fields keep it themselves.
        if id >= ROWS {
            set_text(&c.ui().global::<Products>(), &l, id, &text);
        }
        typed(&c, &l, id, &text, LIST_ALL)
    });
    let (c, l) = (ctx.clone(), lists.clone());
    // The drop-down opened (the arrow, or clicking into the box): the whole list, whatever
    // the box holds, so the owner never has to guess what is on it.
    p.on_detail_open(move |id| typed(&c, &l, id, "", LIST_ALL));
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_detail_picked(move |id, value| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        set_text(&p, &l, id, &value);
        if is_chips(id) {
            typed(&c, &l, id, "", 8);
        }
        // Edit product keeps the product's own details: nothing fills in from another product.
        let editing = p.get_editing() > 0;
        match id {
            BRAND if editing => {}
            ITEM if editing => show_item_line(&c, &value),
            BRAND => {
                fill_from_brand(&c, &l, &value);
                // The item picked still decides how it is sold.
                let item = p.get_item().to_string();
                apply_item(&c, &l, &item, false);
            }
            ITEM => {
                fill_from_item(&c, &l, &value);
                apply_item(&c, &l, &value, true);
            }
            _ => {}
        }
        if id == BRAND || id == EDIT + BRAND {
            check_model(&c, &l, id - BRAND);
        }
        if id == ITEM || id == EDIT + ITEM {
            check_child(&c, &l, id - ITEM + SUB_ITEM);
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_detail_accepted(move |id, text| {
        // Enter on a value that is on the list takes it, and so does Enter on part of a name
        // only one value on the list has ("8820" for RN 8820); anything else is not kept.
        // True when a value was taken, so the keyboard goes on to the next box (Nav).
        let ui = c.ui();
        let p = ui.global::<Products>();
        let detail = detail_of(&p, &l, id);
        let listed = c.store.borrow().listed_value(detail.clone(), &text).ok().flatten();
        let only = || {
            let found = c.store.borrow().suggest_detail(detail.clone(), &text, 2).unwrap_or_default();
            if found.len() == 1 { found.into_iter().next().map(|v| v.name) } else { None }
        };
        let taken = match listed {
            Some(v) => Some(v),
            None if !tidy(&text).is_empty() => only(),
            None => None,
        };
        match taken {
            Some(v) => {
                set_text(&p, &l, id, &v);
                if is_chips(id) {
                    typed(&c, &l, id, "", 8);
                } else {
                    p.invoke_detail_picked(id, v.into());
                }
                true
            }
            None => {
                if !tidy(&text).is_empty() {
                    typed(&c, &l, id, &text, 6);
                }
                false
            }
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_detail_add(move |id, text| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let detail = detail_of(&p, &l, id);
        let user = c.actor();
        let r = c.store.borrow_mut().add_detail_value(&user, detail.clone(), &text);
        match r {
            Ok(name) => {
                set_text(&p, &l, id, &name);
                p.set_sug(fmt::model(vec![]));
                p.set_sug_add("".into());
                p.set_sug_note("".into());
                set_error(&p, &l, id, "");
                if id == BRAND {
                    *l.filled_brand.borrow_mut() = detail_key(&name);
                }
                if id == BRAND || id == EDIT + BRAND {
                    check_model(&c, &l, id - BRAND);
                }
                if id == ITEM {
                    *l.filled_item.borrow_mut() = detail_key(&name);
                    // A new item: the owner says how it is sold.
                    apply_item(&c, &l, &name, true);
                }
                if id == ITEM || id == EDIT + ITEM {
                    check_child(&c, &l, id - ITEM + SUB_ITEM);
                }
                c.toast(format!("{name} added to your {}", detail.plural()), "success");
            }
            Err(e) => p.set_sug_note(e.to_string().into()),
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_remove_chip(move |id, i| {
        let chips = if id == SIZES { &l.sizes } else { &l.colours };
        if (i as usize) < chips.borrow().len() {
            chips.borrow_mut().remove(i as usize);
        }
        show_chips(&c.ui().global::<Products>(), &l);
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_add_detail_row(move |base, i| {
        let edit = base == EDIT_ROWS;
        let kind = if edit { l.edit_more.borrow().get(i as usize).cloned() } else { l.more.borrow().get(i as usize).cloned() };
        if let Some(kind) = kind {
            if edit { l.edit_rows.borrow_mut().push((kind, String::new())) } else { l.rows.borrow_mut().push((kind, String::new())) }
            show_rows(&c, &l, edit);
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_remove_detail_row(move |base, i| {
        let edit = base == EDIT_ROWS;
        let rows = if edit { &l.edit_rows } else { &l.rows };
        if (i as usize) < rows.borrow().len() {
            rows.borrow_mut().remove(i as usize);
        }
        show_rows(&c, &l, edit);
    });

    let (c, l) = (ctx.clone(), lists.clone());
    p.on_open_details(move || {
        if !c.is_owner() {
            return;
        }
        let ui = c.ui();
        let p = ui.global::<Products>();
        p.set_details_view(0);
        p.set_rename_open(false);
        p.set_dialog_error("".into());
        load_details(&c, &l);
        p.set_details_open(true);
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_details_view_changed(move |_| {
        c.ui().global::<Products>().set_dialog_error("".into());
        load_details(&c, &l);
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_details_brand_changed(move |i| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        if matches!(shown(&p, &l), Detail::SubItem(_)) {
            *l.sub_parent.borrow_mut() = p.get_details_brands().row_data(i.max(0) as usize).map(|b| b.to_string()).unwrap_or_default();
            p.set_dialog_error("".into());
            load_details(&c, &l);
            return;
        }
        let brand = if i <= 0 { String::new() } else { p.get_details_brands().row_data(i as usize).map(|b| b.to_string()).unwrap_or_default() };
        *l.model_brand.borrow_mut() = brand;
        p.set_dialog_error("".into());
        load_details(&c, &l);
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_add_detail(move || open_add(&c, &l, false));
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_add_kind(move || open_add(&c, &l, true));
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_remove_kind(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let Detail::Other(name) = shown(&p, &l) else { return };
        let user = c.actor();
        let r = c.store.borrow_mut().remove_detail_kind(&user, &name);
        match r {
            Ok(()) => {
                p.set_details_view(0);
                load_details(&c, &l);
                c.toast(format!("{name} is no longer one of your details"), "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_rename_detail(move |i| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let values = l.values.borrow();
        let Some(from) = values.get(i as usize) else { return };
        let detail = shown(&p, &l);
        l.adding.set(false);
        l.adding_kind.set(false);
        l.renaming.set(i as usize);
        p.set_rename_casing(casing_of(&detail).into());
        p.set_rename_title(format!("Rename the {} {}", detail.noun(), from.name).into());
        p.set_rename_to(from.name.clone().into());
        let (effect, action) = rename_effect(&detail, &values, from, &from.name);
        p.set_rename_effect(effect.into());
        p.set_rename_action(action.into());
        p.set_sug_rename(fmt::model(vec![]));
        p.set_dialog_error("".into());
        p.set_rename_open(true);
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_remove_detail(move |i| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let detail = shown(&p, &l);
        let Some(v) = l.values.borrow().get(i as usize).cloned() else { return };
        let user = c.actor();
        let r = c.store.borrow_mut().remove_detail_value(&user, detail.clone(), &v.key);
        match r {
            Ok(()) => {
                p.set_dialog_error("".into());
                load_details(&c, &l);
                c.toast(format!("{} taken off your {}", v.name, detail.plural()), "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_rename_typed(move |text| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        if l.adding_kind.get() {
            p.set_dialog_error("".into());
            return;
        }
        let detail = shown(&p, &l);
        let store = c.store.borrow();
        let (effect, action, list) = if l.adding.get() {
            let mut list = store.suggest_detail(detail.clone(), &text, 5).unwrap_or_default();
            let all = store.detail_values(detail.clone()).unwrap_or_default();
            for a in store.look_alikes(detail.clone(), &text).unwrap_or_default() {
                if !list.iter().any(|v| v.name == a)
                    && let Some(v) = all.iter().find(|v| v.name == a)
                {
                    list.push(v.clone());
                }
            }
            drop(store);
            let (effect, action) = add_effect(&c, &detail, &text);
            (effect, action, list)
        } else {
            let values = l.values.borrow();
            let Some(from) = values.get(l.renaming.get()) else { return };
            let (effect, action) = rename_effect(&detail, &values, from, &text);
            let others: Vec<DetailValue> = store.suggest_detail(detail.clone(), &text, 6).unwrap_or_default().into_iter().filter(|v| v.key != from.key).take(5).collect();
            (effect, action, others)
        };
        p.set_rename_effect(effect.into());
        p.set_rename_action(action.into());
        p.set_sug_rename(suggestion_model(&list));
        p.set_dialog_error("".into());
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_save_rename(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let detail = shown(&p, &l);
        let to = p.get_rename_to().to_string();
        let user = c.actor();
        if l.adding_kind.get() {
            let r = c.store.borrow_mut().add_detail_kind(&user, &to);
            match r {
                Ok(name) => {
                    p.set_rename_open(false);
                    load_details(&c, &l);
                    let at = l.lists.borrow().iter().position(|d| *d == Detail::Other(name.clone())).unwrap_or(0);
                    p.set_details_view(at as i32);
                    load_details(&c, &l);
                    c.toast(format!("{name} added. Now add its values with Add {}.", a_or_an(&name.to_lowercase())), "success");
                }
                Err(e) => p.set_dialog_error(e.to_string().into()),
            }
            return;
        }
        if l.adding.get() {
            let r = c.store.borrow_mut().add_detail_value(&user, detail.clone(), &to);
            match r {
                Ok(name) => {
                    p.set_rename_open(false);
                    load_details(&c, &l);
                    c.toast(format!("{name} added to your {}", detail.plural()), "success");
                }
                Err(e) => p.set_dialog_error(e.to_string().into()),
            }
            return;
        }
        let Some(from) = l.values.borrow().get(l.renaming.get()).cloned() else { return };
        let merge = p.get_rename_action() == "Merge";
        let r = c.store.borrow_mut().rename_detail(&user, detail.clone(), &from.key, &to);
        match r {
            Ok(n) => {
                p.set_rename_open(false);
                load_details(&c, &l);
                let now = l.values.borrow().iter().find(|v| v.key == detail_key(&to)).map(|v| (v.name.clone(), v.products));
                let text = match now {
                    Some((name, total)) if merge => format!("Made one {}: {} now have {} {name}", detail.noun(), count_note(total), detail.noun()),
                    Some((name, _)) => format!("Renamed to {name} on {}", count_note(n as i64)),
                    None => format!("Renamed on {}", count_note(n as i64)),
                };
                c.toast(text, "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
}

/// "With sizes and colours · HSN 6109", how an item is sold, for Lists and Add product.
fn item_line(s: &retail_store::items::ItemSetting) -> String {
    let hsn = if s.hsn.is_empty() { "no usual HSN".to_string() } else { format!("HSN {}", s.hsn) };
    if s.set { format!("{} · {hsn}", s.sold_as.label()) } else { format!("{} (not set yet)", s.sold_as.label()) }
}

/// Sets Add product to how `item` is sold (PRD §7.1a): sizes and colours, pieces, or metres,
/// and its usual HSN. With `ask`, an item the owner has not set yet opens its setting.
pub fn apply_item(ctx: &Shared, l: &Lists, item: &str, ask: bool) {
    use retail_store::items::SoldAs;
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    if tidy(item).is_empty() || ctx.store.borrow().listed_value(Detail::Item, item).ok().flatten().is_none() {
        p.set_item_sold("".into());
        return;
    }
    let s = ctx.store.borrow().item_setting(item).unwrap_or_default();
    let kind = s.sold_as.kind();
    p.set_kind(match s.sold_as {
        SoldAs::Sizes => 0,
        SoldAs::Pieces => 1,
        SoldAs::Metres => 2,
    });
    p.set_hsn_help(crate::products::hsn_help(kind).into());
    if !s.hsn.is_empty() {
        p.set_hsn(s.hsn.clone().into());
    }
    if s.sold_as == SoldAs::Pieces {
        l.sizes.borrow_mut().clear();
        show_chips(&p, l);
    }
    let how = match s.sold_as {
        SoldAs::Sizes => "sold with sizes and colours",
        SoldAs::Pieces => "sold one piece per colour",
        SoldAs::Metres => "sold by the metre",
    };
    let hsn = if s.hsn.is_empty() { "no usual HSN yet".to_string() } else { format!("usual HSN {}", s.hsn) };
    p.set_item_sold(format!("{}: {how}, {hsn}{}", tidy(item), if s.set { "" } else { " (not set yet)" }).into());
    if ask && !s.set && ctx.is_owner() {
        open_setting(ctx, l, item);
    }
}

/// Shows how `item` is sold under it, without changing the form (Edit product: the product
/// keeps how it is sold).
pub fn show_item_line(ctx: &Shared, item: &str) {
    use retail_store::items::SoldAs;
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    if tidy(item).is_empty() {
        p.set_item_sold("".into());
        return;
    }
    let s = ctx.store.borrow().item_setting(item).unwrap_or_default();
    let how = match s.sold_as {
        SoldAs::Sizes => "sold with sizes and colours",
        SoldAs::Pieces => "sold one piece per colour",
        SoldAs::Metres => "sold by the metre",
    };
    let hsn = if s.hsn.is_empty() { "no usual HSN yet".to_string() } else { format!("usual HSN {}", s.hsn) };
    p.set_item_sold(format!("{}: {how}, {hsn}{}", tidy(item), if s.set { "" } else { " (not set yet)" }).into());
}

/// Empties the size and colour chips (Edit product lists the sizes it has instead).
pub fn clear_chips(p: &Products, l: &Lists) {
    l.sizes.borrow_mut().clear();
    l.colours.borrow_mut().clear();
    p.set_size_text("".into());
    p.set_colour_text("".into());
    show_chips(p, l);
}

/// Opens How is … sold? for an item.
fn open_setting(ctx: &Shared, l: &Lists, item: &str) {
    use retail_store::items::SoldAs;
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let s = ctx.store.borrow().item_setting(item).unwrap_or_default();
    *l.setting_item.borrow_mut() = tidy(item);
    p.set_is_item(tidy(item).into());
    p.set_is_sold(SoldAs::ALL.iter().position(|w| *w == s.sold_as).unwrap_or(0) as i32);
    p.set_is_hsn(s.hsn.into());
    p.set_is_error("".into());
    p.set_is_note(if s.set { "Products already made keep how they are sold; new ones follow this.".into() } else { format!("{} is new: say how it is sold, and Add product sets itself up for it.", tidy(item)).into() });
    p.set_is_open(true);
}

pub fn wire_settings(ctx: &Shared, lists: &Rc<Lists>) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_item_settings(move |edit| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let item = if edit { p.get_ep_item() } else { p.get_item() }.to_string();
        if !tidy(&item).is_empty() {
            open_setting(&c, &l, &item);
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_details_row_open(move |i| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        if shown(&p, &l) != Detail::Item {
            return;
        }
        let name = l.values.borrow().get(i as usize).map(|v| v.name.clone());
        if let Some(name) = name {
            open_setting(&c, &l, &name);
        }
    });
    let (c, l) = (ctx.clone(), lists.clone());
    p.on_is_save(move || {
        use retail_store::items::SoldAs;
        let ui = c.ui();
        let p = ui.global::<Products>();
        let item = l.setting_item.borrow().clone();
        let sold = SoldAs::ALL[p.get_is_sold().clamp(0, 2) as usize];
        let user = c.actor();
        let r = c.store.borrow_mut().set_item_setting(&user, &item, sold, &p.get_is_hsn());
        match r {
            Ok(()) => {
                p.set_is_open(false);
                if detail_key(&p.get_item()) == detail_key(&item) {
                    apply_item(&c, &l, &item, false);
                }
                if p.get_details_open() {
                    load_details(&c, &l);
                }
                c.toast(format!("{item}: {}", sold.label().to_lowercase()), "success");
            }
            Err(e) => p.set_is_error(e.to_string().into()),
        }
    });
}

/// "Brands" from "brands", for any letters (a Kannada name too).
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// "a brand", "an item".
pub(crate) fn a_or_an(word: &str) -> String {
    let an = word.trim().chars().next().is_some_and(|c| "aeiouAEIOU".contains(c));
    format!("{} {word}", if an { "an" } else { "a" })
}
