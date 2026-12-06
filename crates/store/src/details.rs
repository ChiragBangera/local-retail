//! The shop's lists: every detail of a product is a value picked from a list (PRD §7.1,
//! §19.5). Nothing about a product is free text.
//!
//! The lists are the brand, the item (Vest, Pant, Saree), the model or design (8820), the
//! section, the category, each size and colour, and any detail the owner adds for products,
//! such as fabric, weave, blouse piece, or sleeve ([`Detail::Other`]). Models belong to a
//! brand: each brand has its own list of models ([`Detail::Model`]), so Jockey's 8820 is not
//! offered for Rupa, and a product's model must be on its brand's list. Every other list is
//! one list for the whole shop, whatever the brand. Whoever adds or edits a
//! product picks a value from a list, and only the owner adds a new one, with a warning when
//! it looks like one already there ("Jocky" and "Jockey"). Values are matched ignoring capital
//! letters and extra spaces ([`detail_key`]), so "Biba", "BIBA", and "Biba " are one brand,
//! and a product is saved with the list's spelling. The owner renames a value in one place,
//! which changes every product using it (and the product's name when the value is part of
//! it); renaming it to another value's name merges the two. A value no product uses can be
//! removed. The app's commands refuse a value that is not on its list, so a screen that forgot
//! to check cannot save one.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::now_string;
use crate::cuts::detail_key;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// A product detail the shop keeps a list of.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum Detail {
    #[default]
    Brand,
    /// What the product is, in plain words: Vest, Pant, Full sleeve shirt, Mundu, Saree.
    Item,
    /// The brand's model number or the design: 8820, Kasavu, Mysore silk. Each brand has its
    /// own list of models; this is the list of the brand named (as spelled anywhere, matched
    /// ignoring capitals and spaces), or of products without a brand when it is empty.
    Model(String),
    /// A kind of an item: Formal and Casual for Shirt, Silk and Cotton for Saree (PRD §7.1a).
    /// Each item has its own list of sub-items, like a brand's models; this is the list of
    /// the item named.
    SubItem(String),
    Section,
    Category,
    /// On each size and colour of a product rather than on the product.
    Size,
    Colour,
    /// A detail the shop added for products (Fabric, Weave, Blouse piece, Sleeve), by its
    /// name as the shop spells it.
    Other(String),
}

/// Where products keep a detail's value.
enum Usage {
    /// A column of `products`.
    Product(&'static str),
    /// A column of `variants`: each size and colour has its own.
    Variant(&'static str),
    /// A column of `products` whose list belongs to the value of another column: the model to
    /// the brand, the sub-item to the item. `key` is the parent's key (empty for none).
    Child { parent: &'static str, col: &'static str, key: String },
    /// A key in the product's `attributes`.
    Attribute(String),
}

impl Detail {
    /// The lists every shop has, in the order the Lists window shows them; the details the
    /// owner added come after ([`Store::all_details`]).
    /// Brand, item, and model are the main three; size and colour are on each size and
    /// colour. Section and category were dropped on 2026-11-21 (the item takes their place):
    /// their variants stay for products and sales saved before, but no list offers them.
    pub const FIXED: [Detail; 6] = [Detail::Brand, Detail::Item, Detail::SubItem(String::new()), Detail::Model(String::new()), Detail::Size, Detail::Colour];

    /// "brand", "colour", "fabric": the detail in a sentence.
    pub fn noun(&self) -> String {
        let n = crate::names::current();
        match self {
            Detail::Brand => crate::names::lower(&n.brand),
            Detail::Item => crate::names::lower(&n.item),
            Detail::Model(_) => crate::names::lower(&n.model),
            Detail::SubItem(_) => crate::names::lower(&n.sub_item),
            Detail::Section => "section".into(),
            Detail::Category => "category".into(),
            Detail::Size => "size".into(),
            Detail::Colour => "colour".into(),
            Detail::Other(name) => name.to_lowercase(),
        }
    }

    /// "Brand", "Fabric": the detail as a heading or a label.
    pub fn label(&self) -> String {
        let n = crate::names::current();
        match self {
            Detail::Brand => n.brand,
            Detail::Item => n.item,
            Detail::Model(_) => n.model,
            Detail::SubItem(_) => n.sub_item,
            Detail::Other(name) => name.clone(),
            d => {
                let n = d.noun();
                let mut c = n.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        }
    }

    /// "brands", "fabrics"
    pub fn plural(&self) -> String {
        let n = crate::names::current();
        match self {
            Detail::Brand => crate::names::plural(&n.brand),
            Detail::Item => crate::names::plural(&n.item),
            Detail::Model(brand) if tidy(brand).is_empty() => format!("{} without {}", crate::names::plural(&n.model), crate::lists_a(&crate::names::lower(&n.brand))),
            Detail::Model(brand) => format!("{} {}", tidy(brand), crate::names::plural(&n.model)),
            Detail::SubItem(item) if tidy(item).is_empty() => crate::names::plural(&n.sub_item),
            Detail::SubItem(item) => format!("{} {}", tidy(item), crate::names::plural(&n.sub_item)),
            Detail::Section => "sections".into(),
            Detail::Category => "categories".into(),
            Detail::Size => "sizes".into(),
            Detail::Colour => "colours".into(),
            Detail::Other(name) => format!("{} values", name.to_lowercase()),
        }
    }

    /// How the list table names the list.
    fn list_id(&self) -> String {
        match self {
            Detail::Brand => "brand".into(),
            Detail::Item => "item".into(),
            Detail::Model(brand) => format!("model:{}", detail_key(brand)),
            Detail::SubItem(item) => format!("subitem:{}", detail_key(item)),
            Detail::Section => "section".into(),
            Detail::Category => "category".into(),
            Detail::Size => "size".into(),
            Detail::Colour => "colour".into(),
            Detail::Other(name) => format!("other:{}", detail_key(name)),
        }
    }

    fn usage(&self) -> Usage {
        match self {
            Detail::Brand => Usage::Product("brand"),
            Detail::Item => Usage::Product("item"),
            Detail::Model(brand) => Usage::Child { parent: "brand", col: "model", key: detail_key(brand) },
            Detail::SubItem(item) => Usage::Child { parent: "item", col: "sub_item", key: detail_key(item) },
            Detail::Section => Usage::Product("department"),
            Detail::Category => Usage::Product("category"),
            Detail::Size => Usage::Variant("size"),
            Detail::Colour => Usage::Variant("color"),
            Detail::Other(name) => Usage::Attribute(name.clone()),
        }
    }

    /// Whether the value is part of the product's name ("Jockey Vest 8820").
    pub fn in_name(&self) -> bool {
        matches!(self, Detail::Brand | Detail::Item | Detail::SubItem(_) | Detail::Model(_))
    }

    /// Whether each size and colour has its own value rather than the product.
    pub fn on_variant(&self) -> bool {
        matches!(self, Detail::Size | Detail::Colour)
    }
}

/// The JSON path of a product detail in `products.attributes`.
pub(crate) fn attribute_path(name: &str) -> String {
    format!("$.\"{}\"", name.replace('"', ""))
}

/// A product's name made from its brand, sub-item, item, and model: "Jockey Vest 8820",
/// "Raymond Formal Shirt 8820", or "Mundu Kasavu" without a brand.
/// The setting with the details printed on tags, keys separated by `|`.
const TAG_DETAILS: &str = "tags.details";

pub fn product_name(brand: &str, sub_item: &str, item: &str, model: &str) -> String {
    [brand, sub_item, item, model].iter().map(|s| tidy(s)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// One value on a list, with how products use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailValue {
    /// As the list spells it.
    pub name: String,
    /// The value as matched: lower case with single spaces.
    pub key: String,
    /// How many products use it, stopped ones included; 0 for a value added but not used.
    pub products: i64,
    /// Other spellings of the same value on some products ("BIBA"), most used first. Only
    /// products saved before the lists existed can have them.
    pub other_spellings: Vec<String>,
}

/// A detail's words with single spaces.
fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How many products use each value of `detail`, by key, with each spelling and its count.
fn product_spellings(conn: &Connection, detail: &Detail) -> StoreResult<HashMap<String, HashMap<String, i64>>> {
    let mut by_key: HashMap<String, HashMap<String, i64>> = HashMap::new();
    let mut add = |raw: String, n: i64| {
        *by_key.entry(detail_key(&raw)).or_default().entry(tidy(&raw)).or_default() += n;
    };
    match detail.usage() {
        Usage::Product(col) => {
            let mut st = conn.prepare(&format!("SELECT {col}, COUNT(*) FROM products WHERE trim({col}) <> '' GROUP BY {col}"))?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (raw, n) = row?;
                add(raw, n);
            }
        }
        Usage::Child { parent, col, key } => {
            for (raw, n) in child_values(conn, parent, col, &key)? {
                add(raw, n);
            }
        }
        Usage::Variant(col) => {
            let mut st = conn.prepare(&format!("SELECT {col}, COUNT(DISTINCT product_id) FROM variants WHERE trim({col}) <> '' GROUP BY {col}"))?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (raw, n) = row?;
                add(raw, n);
            }
        }
        Usage::Attribute(name) => {
            let mut st = conn.prepare(
                "SELECT v, COUNT(*) FROM (SELECT CAST(json_extract(attributes, ?1) AS TEXT) AS v FROM products WHERE json_valid(attributes))
                 WHERE v IS NOT NULL AND trim(v) <> '' GROUP BY v",
            )?;
            let rows = st.query_map([attribute_path(&name)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (raw, n) = row?;
                add(raw, n);
            }
        }
    }
    Ok(by_key)
}

/// The values of `col` the products with one `parent` (by its key) have, each spelling with
/// how many use it: one brand's models, one item's sub-items.
fn child_values(conn: &Connection, parent: &str, col: &str, key: &str) -> StoreResult<Vec<(String, i64)>> {
    let mut st = conn.prepare(&format!("SELECT {parent}, {col}, COUNT(*) FROM products WHERE trim({col}) <> '' GROUP BY {parent}, {col}"))?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (p, value, n) = row?;
        if detail_key(&p) == key {
            out.push((value, n));
        }
    }
    Ok(out)
}

/// The spelling most products use; the first in alphabetical order on a tie.
fn most_used(spellings: &HashMap<String, i64>) -> String {
    spellings.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(n, _)| n.clone()).unwrap_or_default()
}

/// Every value on the list of `detail`, alphabetically, with how products use it. A value
/// on a product but missing from the list (which the commands do not allow) is listed too,
/// so nothing a product uses is hidden.
fn values(conn: &Connection, detail: &Detail) -> StoreResult<Vec<DetailValue>> {
    let mut used = product_spellings(conn, detail)?;
    let mut st = conn.prepare("SELECT name, key FROM detail_values WHERE detail = ?1")?;
    let listed = st.query_map([detail.list_id()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in listed {
        let (name, key) = row?;
        let spellings = used.remove(&key).unwrap_or_default();
        out.push(value(name, key, spellings));
    }
    for (key, spellings) in used {
        out.push(value(most_used(&spellings), key, spellings));
    }
    if *detail == Detail::Size {
        // Sizes in the order they are worn, not alphabetical: XS S M L XL…, then numbers.
        out.sort_by(|a, b| size_order(&a.key).cmp(&size_order(&b.key)).then(a.name.cmp(&b.name)));
    } else {
        out.sort_by(|a, b| a.key.cmp(&b.key).then(a.name.cmp(&b.name)));
    }
    Ok(out)
}

/// Where a size goes in a list: letter sizes smallest first, then numbers smallest first,
/// then any other (Free size, Kids 2-3) alphabetically.
pub(crate) fn size_order(key: &str) -> (u8, i64, String) {
    const LETTERS: [&str; 12] = ["xxs", "xs", "s", "m", "l", "xl", "xxl", "2xl", "3xl", "xxxl", "4xl", "5xl"];
    if let Some(i) = LETTERS.iter().position(|l| *l == key) {
        // 2XL and XXL are the same size; so are 3XL and XXXL.
        let rank = match i {
            7 => 6,
            9 => 8,
            i => i,
        };
        return (0, rank as i64, key.to_string());
    }
    if let Ok(n) = key.parse::<f64>() {
        return (1, (n * 100.0) as i64, key.to_string());
    }
    (2, 0, key.to_string())
}

fn value(name: String, key: String, spellings: HashMap<String, i64>) -> DetailValue {
    let products = spellings.values().sum();
    let mut others: Vec<(String, i64)> = spellings.into_iter().filter(|(s, _)| *s != name).collect();
    others.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    DetailValue { name, key, products, other_spellings: others.into_iter().map(|s| s.0).collect() }
}

/// The list's spelling of `typed` for `detail`: empty when nothing is typed. A value not on
/// the list is refused, except `keep`, the value the product already has.
pub(crate) fn list_value(conn: &Connection, detail: &Detail, typed: &str, keep: Option<&str>) -> StoreResult<String> {
    let typed = tidy(typed);
    if typed.is_empty() {
        return Ok(typed);
    }
    let key = detail_key(&typed);
    let listed: Option<String> = conn.query_row("SELECT name FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key], |r| r.get(0)).optional()?;
    match listed {
        Some(name) => Ok(name),
        None if keep.is_some_and(|k| detail_key(k) == key) => Ok(tidy(keep.unwrap_or_default())),
        None => invalid(format!("{typed} is not on your list of {}. Pick one from the list; the owner can add a new one", detail.plural())),
    }
}

/// The detail the shop added called `typed` (whatever the capitals and spaces), spelled as
/// the shop spells it.
pub(crate) fn find_kind(conn: &Connection, typed: &str) -> StoreResult<Option<String>> {
    Ok(conn.query_row("SELECT name FROM detail_kinds WHERE key = ?1", [detail_key(typed)], |r| r.get(0)).optional()?)
}

/// A product's other details, each checked against its list and spelled as the lists spell
/// them; empty values are left out. A detail the shop has not added is refused.
pub(crate) fn checked_details(conn: &Connection, details: &[(String, String)], keep: &[(String, String)]) -> StoreResult<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (kind, value) in details {
        if tidy(value).is_empty() {
            continue;
        }
        let Some(name) = find_kind(conn, kind)? else {
            return invalid(format!("{} is not one of your product details. The owner adds it in Products → Lists", tidy(kind)));
        };
        if out.iter().any(|(k, _)| *k == name) {
            return invalid(format!("{name} is given twice"));
        }
        let was = keep.iter().find(|(k, _)| detail_key(k) == detail_key(&name)).map(|(_, v)| v.as_str());
        let value = list_value(conn, &Detail::Other(name.clone()), value, was)?;
        out.push((name, value));
    }
    Ok(out)
}

/// The starter lists a new shop got until 2026-11-21. Since then a shop starts with empty
/// lists and the owner adds every value (the user: values are the shop's own); these are
/// kept to take the unused ones off an existing shop's lists ([`drop_unused_starters`]).
const OLD_STARTER: &[(&str, &[&str])] = &[
    ("item", &[
        "Shirt", "Full sleeve shirt", "Half sleeve shirt", "T-shirt", "Pant", "Jeans", "Shorts", "Track pant", "Vest", "Briefs", "Trunks",
        "Socks", "Handkerchief", "Mundu", "Dhoti", "Lungi", "Peta", "Towel", "Saree", "Blouse", "Petticoat", "Kurti", "Kurta", "Churidar",
        "Leggings", "Dupatta", "Nighty", "Frock", "Top", "Skirt", "Shawl", "Dress material",
    ]),
    ("size", &[
        "XS", "S", "M", "L", "XL", "XXL", "3XL", "4XL", "Free size", "26", "28", "30", "32", "34", "36", "38", "40", "42", "44", "75", "80",
        "85", "90", "95", "100", "105", "110",
    ]),
    ("colour", &[
        "White", "Off white", "Cream", "Ivory", "Beige", "Black", "Grey", "Navy", "Blue", "Sky blue", "Teal", "Green", "Olive",
        "Bottle green", "Peacock green", "Yellow", "Mustard", "Gold", "Orange", "Peach", "Pink", "Rani pink", "Red", "Maroon", "Wine",
        "Purple", "Lavender", "Brown", "Khaki", "Silver", "Multicolour",
    ]),
    ("section", &["Menswear", "Womenswear", "Kidswear", "Sarees"]),
];

/// The saree and fabric details a shop got until 2026-11-21, and their values.
const OLD_STARTER_KINDS: &[(&str, &[&str])] = &[
    ("Fabric", &["Cotton", "Silk", "Pure silk", "Art silk", "Linen", "Polyester", "Rayon", "Georgette", "Chiffon", "Crepe", "Denim", "Khadi", "Wool"]),
    ("Weave", &["Kanjeevaram", "Banarasi", "Mysore silk", "Kasavu", "Chanderi", "Printed"]),
    ("Blouse piece", &["Included", "Not included"]),
];

/// Puts every value products already use on the lists (run once, by the upgrade that made
/// every detail a list). No ready-made values are added: the owner adds the shop's own.
pub(crate) fn seed_starter_lists(conn: &Connection) -> StoreResult<()> {
    let now = now_string();
    // Details products already have (saved before every detail was a list) become details
    // of the shop, and their values go on the lists.
    let keys: Vec<String> = {
        let mut st = conn.prepare("SELECT DISTINCT j.key FROM products p, json_each(p.attributes) j WHERE json_valid(p.attributes)")?;
        st.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<_, _>>()?
    };
    for key in keys {
        if find_kind(conn, &key)?.is_none() && !tidy(&key).is_empty() {
            conn.execute("INSERT OR IGNORE INTO detail_kinds(name, key, created_at) VALUES (?1, ?2, ?3)", params![tidy(&key), detail_key(&key), now])?;
        }
    }
    // Sub-items came later (PRD §7.1a), with their own column: there are none to list here.
    let mut all: Vec<Detail> = Detail::FIXED.iter().filter(|d| !matches!(d, Detail::SubItem(_))).cloned().collect();
    all.extend(kinds(conn)?.into_iter().map(Detail::Other));
    for detail in all {
        for (key, spellings) in product_spellings(conn, &detail)? {
            conn.execute(
                "INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![detail.list_id(), most_used(&spellings), key, now],
            )?;
        }
    }
    Ok(())
}

/// Takes the ready-made values a shop got until 2026-11-21 off its lists where no product
/// uses them, and the ready-made details (Fabric, Weave, Blouse piece) where no product has
/// one (run once, by the upgrade that made the lists the shop's own).
pub(crate) fn drop_unused_starters(conn: &Connection) -> StoreResult<()> {
    for (list, names) in OLD_STARTER {
        let detail = match *list {
            "item" => Detail::Item,
            "size" => Detail::Size,
            "colour" => Detail::Colour,
            _ => Detail::Section,
        };
        let used = product_spellings(conn, &detail)?;
        for name in *names {
            let key = detail_key(name);
            if !used.contains_key(&key) {
                conn.execute("DELETE FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key])?;
            }
        }
    }
    for (kind, names) in OLD_STARTER_KINDS {
        let Some(kind) = find_kind(conn, kind)? else { continue };
        let detail = Detail::Other(kind.clone());
        let used = product_spellings(conn, &detail)?;
        if used.is_empty() {
            conn.execute("DELETE FROM detail_values WHERE detail = ?1", [detail.list_id()])?;
            conn.execute("DELETE FROM detail_kinds WHERE key = ?1", [detail_key(&kind)])?;
            continue;
        }
        for name in *names {
            let key = detail_key(name);
            if !used.contains_key(&key) {
                conn.execute("DELETE FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key])?;
            }
        }
    }
    Ok(())
}

/// Puts every brand, section, and category products already use on the lists, spelled as
/// most of them spell it. Run once, when the lists were made.
pub(crate) fn seed_lists(conn: &Connection) -> StoreResult<()> {
    for detail in [Detail::Brand, Detail::Section, Detail::Category] {
        for (key, spellings) in product_spellings(conn, &detail)? {
            conn.execute(
                "INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![detail.list_id(), most_used(&spellings), key, now_string()],
            )?;
        }
    }
    Ok(())
}

/// The details the shop added, in the order they were added.
fn kinds(conn: &Connection) -> StoreResult<Vec<String>> {
    let mut st = conn.prepare("SELECT name FROM detail_kinds ORDER BY id")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Names of details the app keeps itself or reads from spreadsheet columns, which a detail
/// the owner adds cannot take.
const RESERVED: &[&str] = &[
    "brand", "item", "model", "design", "model or design", "section", "department", "category", "size", "colour", "color", "name", "type",
    "kind", "hsn", "price", "mrp", "barcode", "code", "stock", "qty", "quantity", "cost", "unit",
];

/// A value with spaces and marks taken out, to compare look-alikes: "Fab India" and
/// "FabIndia" are the same letters.
pub(crate) fn letters(key: &str) -> Vec<char> {
    key.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How many letters must change to turn `a` into `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diag + usize::from(ca != cb)).min(row[j] + 1).min(row[j + 1] + 1);
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// Whether two different values are probably the same one misspelled: the same letters, or
/// one or two letters apart (one for short values).
pub(crate) fn looks_alike(a: &str, b: &str) -> bool {
    let (a, b) = (letters(a), letters(b));
    if a == b {
        return true;
    }
    let shorter = a.len().min(b.len());
    let allowed = if shorter >= 6 { 2 } else if shorter >= 3 { 1 } else { 0 };
    // Sizes and other short codes that differ by a digit are different values ("30", "36").
    if a.iter().chain(b.iter()).all(|c| c.is_ascii_digit()) {
        return false;
    }
    allowed > 0 && distance(&a, &b) <= allowed
}

/// Whether two values, as typed, are probably one misspelled (not the same value).
pub(crate) fn look_alike(a: &str, b: &str) -> bool {
    let (a, b) = (detail_key(a), detail_key(b));
    a != b && looks_alike(&a, &b)
}

/// The list values that `name` looks like, to warn before adding it.
fn alikes(conn: &Connection, detail: &Detail, name: &str) -> StoreResult<Vec<String>> {
    let key = detail_key(name);
    Ok(values(conn, detail)?.into_iter().filter(|v| v.key != key && looks_alike(&v.key, &key)).map(|v| v.name).collect())
}

/// Adds `name` to the list of `detail` unless it is there already; returns the list's
/// spelling and whether it was added.
/// A size in capitals, as sizes are written on tags: s, xl, 2xl, free size → S, XL, 2XL,
/// FREE SIZE (letter sizes the user, 2026-11-24; every size the user's dad, 2026-11-29).
pub fn size_spelling(name: &str) -> String {
    retail_domain::casing::capitals(name)
}

/// How a value of `detail` is written, however it was typed: models, sizes, and colours in
/// capitals (RN 8820, XL, LIGHT BLUE; the user's dad, 2026-11-29), every other value in
/// proper case (Allen Solly, Formal, Kasavu), where a word with a digit is in capitals.
pub fn spelling(detail: &Detail, name: &str) -> String {
    match detail {
        Detail::Size | Detail::Colour | Detail::Model(_) => retail_domain::casing::capitals(name),
        _ => retail_domain::casing::proper(name),
    }
}

pub(crate) fn add_value(conn: &Connection, detail: &Detail, name: &str) -> StoreResult<(String, bool)> {
    let name = spelling(detail, name);
    let key = detail_key(&name);
    let listed: Option<String> = conn.query_row("SELECT name FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key], |r| r.get(0)).optional()?;
    if let Some(listed) = listed {
        return Ok((listed, false));
    }
    conn.execute("INSERT INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)", params![detail.list_id(), name, key, now_string()])?;
    Ok((name, true))
}

/// Writes the letter sizes already saved in capitals, on the list and on every size and colour
/// (run once by the upgrade): "xl" becomes "XL" everywhere. Bills already made keep theirs.
pub(crate) fn capital_sizes(conn: &Connection) -> StoreResult<()> {
    let names: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, name FROM detail_values WHERE detail = 'size'")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, name) in names {
        let spelled = size_spelling(&name);
        if spelled != name {
            conn.execute("UPDATE detail_values SET name = ?1 WHERE id = ?2", params![spelled, id])?;
        }
    }
    let sizes: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, size FROM variants WHERE trim(size) <> ''")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, size) in sizes {
        let spelled = size_spelling(&size);
        if spelled != size {
            conn.execute("UPDATE variants SET size = ?1 WHERE id = ?2", params![spelled, id])?;
        }
    }
    Ok(())
}

/// Moves the list of models of the brand `from` (a key) to the brand `to`, keeping `to`'s
/// spelling of a model both have.
fn move_children(conn: &Connection, child: fn(String) -> Detail, from: &str, to: &str) -> StoreResult<()> {
    if from == to {
        return Ok(());
    }
    let (from, to) = (child(from.to_string()).list_id(), child(to.to_string()).list_id());
    conn.execute("INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) SELECT ?2, name, key, created_at FROM detail_values WHERE detail = ?1", params![from, to])?;
    conn.execute("DELETE FROM detail_values WHERE detail = ?1", [from])?;
    Ok(())
}

/// Puts each model on the list of the brand of the products that have it (run once, by the
/// upgrade that made models belong to a brand). A model on two brands' products goes on both
/// lists; a model no product has goes on the list without a brand.
pub(crate) fn models_by_brand(conn: &Connection) -> StoreResult<()> {
    let now = now_string();
    let old: HashMap<String, String> = {
        let mut st = conn.prepare("SELECT key, name FROM detail_values WHERE detail = 'model'")?;
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<_, _>>()?
    };
    let used: Vec<(String, String)> = {
        let mut st = conn.prepare("SELECT DISTINCT brand, model FROM products WHERE trim(model) <> ''")?;
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<_, _>>()?
    };
    let mut placed = std::collections::HashSet::new();
    for (brand, model) in used {
        let key = detail_key(&model);
        let name = old.get(&key).cloned().unwrap_or_else(|| tidy(&model));
        conn.execute("INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)", params![Detail::Model(brand).list_id(), name, key, now])?;
        placed.insert(key);
    }
    for (key, name) in &old {
        if !placed.contains(key) {
            conn.execute("INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)", params![Detail::Model(String::new()).list_id(), name, key, now])?;
        }
    }
    conn.execute("DELETE FROM detail_values WHERE detail = 'model'", [])?;
    Ok(())
}

/// Makes each product's name again from its brand, sub-item, item, and model (products
/// saved before names were made from lists, with no item, keep theirs).
pub(crate) fn refresh_names(conn: &Connection, product_ids: &[i64]) -> StoreResult<()> {
    for id in product_ids {
        let (brand, sub_item, item, model): (String, String, String, String) =
            conn.query_row("SELECT brand, sub_item, item, model FROM products WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        if !item.trim().is_empty() {
            conn.execute("UPDATE products SET name = ?1 WHERE id = ?2", params![product_name(&brand, &sub_item, &item, &model), id])?;
        }
    }
    Ok(())
}

impl Store {
    /// Every list in the order the Lists window shows them: the fixed ones, then the details
    /// the owner added.
    pub fn all_details(&self) -> StoreResult<Vec<Detail>> {
        let mut all = Detail::FIXED.to_vec();
        all.extend(kinds(self.conn())?.into_iter().map(Detail::Other));
        Ok(all)
    }

    /// The details the owner added for products (Fabric, Weave, Blouse piece…).
    pub fn detail_kinds(&self) -> StoreResult<Vec<String>> {
        kinds(self.conn())
    }

    /// The details that can print on a price tag besides its name (the name already has the
    /// item, sub-item, and model): the section, the category, and each detail the shop added,
    /// as (key, label). Keys: "section", "category", "other:<detail>".
    pub fn tag_detail_choices(&self) -> StoreResult<Vec<(String, String)>> {
        let mut out = vec![("section".to_string(), Detail::Section.label()), ("category".to_string(), Detail::Category.label())];
        for k in kinds(self.conn())? {
            out.push((format!("other:{}", detail_key(&k)), k));
        }
        Ok(out)
    }

    /// The details chosen to print on tags, in the order they are offered; a detail removed
    /// since is left out.
    pub fn tag_details(&self) -> StoreResult<Vec<String>> {
        let saved = self.setting(TAG_DETAILS)?.unwrap_or_default();
        let chosen: Vec<&str> = saved.split('|').map(str::trim).filter(|k| !k.is_empty()).collect();
        Ok(self.tag_detail_choices()?.into_iter().map(|(k, _)| k).filter(|k| chosen.contains(&k.as_str())).collect())
    }

    /// One tag line with a product's chosen details, "Cotton · Slim fit"; details it does not
    /// have are left out.
    pub fn tag_detail_line(&self, product_id: i64, keys: &[String]) -> StoreResult<String> {
        if keys.is_empty() {
            return Ok(String::new());
        }
        let (section, category): (String, String) = self.conn().query_row("SELECT department, category FROM products WHERE id = ?1", [product_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let attrs = self.product_attributes(product_id)?;
        let parts: Vec<String> = keys
            .iter()
            .map(|k| match k.as_str() {
                "section" => tidy(&section),
                "category" => tidy(&category),
                other => other.strip_prefix("other:").and_then(|key| attrs.iter().find(|(n, _)| detail_key(n) == key)).map(|(_, v)| tidy(v)).unwrap_or_default(),
            })
            .filter(|v| !v.is_empty())
            .collect();
        Ok(parts.join(" · "))
    }

    /// The preview's line for the chosen details: a value from each one's list, or its name
    /// while the list is empty.
    pub fn tag_detail_sample(&self, keys: &[String]) -> StoreResult<String> {
        let choices = self.tag_detail_choices()?;
        let mut parts = Vec::new();
        for k in keys {
            let Some((_, label)) = choices.iter().find(|(c, _)| c == k) else { continue };
            let detail = match k.as_str() {
                "section" => Detail::Section,
                "category" => Detail::Category,
                _ => Detail::Other(label.clone()),
            };
            parts.push(values(self.conn(), &detail)?.into_iter().next().map(|v| v.name).unwrap_or_else(|| label.clone()));
        }
        Ok(parts.join(" · "))
    }

    /// Saves which details print on tags. Owner only.
    pub fn save_tag_details(&mut self, owner: &User, keys: &[String]) -> StoreResult<()> {
        require_owner(owner)?;
        let offered: Vec<String> = self.tag_detail_choices()?.into_iter().map(|(k, _)| k).collect();
        if let Some(k) = keys.iter().find(|k| !offered.contains(k)) {
            return invalid(format!("{k} is not one of your product details"));
        }
        let value = keys.join("|");
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (TAG_DETAILS, &value))?;
            audit(tx, Some(owner.id), "tag_details.save", "settings", None, &value)
        })
    }

    /// Adds a detail for products, such as Sleeve or Season, with an empty list. Owner only.
    pub fn add_detail_kind(&mut self, owner: &User, name: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let name = tidy(name);
        if name.chars().count() < 2 || name.chars().count() > 30 {
            return invalid("Name the detail in 2 to 30 letters, for example Sleeve or Season");
        }
        if !name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') {
            return invalid("Use only letters, numbers, spaces, and hyphens in the detail's name");
        }
        if RESERVED.contains(&detail_key(&name).as_str()) {
            return invalid(format!("{name} is already a detail every product has"));
        }
        if let Some(have) = find_kind(self.conn(), &name)? {
            return invalid(format!("{have} is already one of your details"));
        }
        self.tx(|tx| {
            tx.execute("INSERT INTO detail_kinds(name, key, created_at) VALUES (?1, ?2, ?3)", params![name, detail_key(&name), now_string()])?;
            audit(tx, Some(owner.id), "detail.add_kind", "detail_kind", None, &name)?;
            Ok(name)
        })
    }

    /// Removes a detail the owner added, with its list, when no product uses it. Owner only.
    pub fn remove_detail_kind(&mut self, owner: &User, name: &str) -> StoreResult<()> {
        require_owner(owner)?;
        let Some(name) = find_kind(self.conn(), name)? else {
            return invalid("That detail is not on the lists any more");
        };
        let detail = Detail::Other(name.clone());
        let used: i64 = values(self.conn(), &detail)?.iter().map(|v| v.products).sum();
        if used > 0 {
            return invalid(format!("Products use {name}, so it stays. Take it off those products first"));
        }
        self.tx(|tx| {
            tx.execute("DELETE FROM detail_values WHERE detail = ?1", [detail.list_id()])?;
            tx.execute("DELETE FROM detail_kinds WHERE key = ?1", [detail_key(&name)])?;
            audit(tx, Some(owner.id), "detail.remove_kind", "detail_kind", None, &name)
        })
    }

    /// Every value on the list of `detail`, alphabetically, with how many products use it.
    pub fn detail_values(&self, detail: Detail) -> StoreResult<Vec<DetailValue>> {
        values(self.conn(), &detail)
    }

    /// How many products have no value for `detail` (for a size or colour: none of its sizes
    /// or colours has one).
    /// How many products have any value of the detail. Sizes and colours are on each size of
    /// a product, so one product can use several of them: counted once here.
    pub fn products_with(&self, detail: Detail) -> StoreResult<i64> {
        let total: i64 = self.conn().query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))?;
        match detail.usage() {
            Usage::Variant(_) => Ok(total - self.products_without(detail)?),
            _ => Ok(self.detail_values(detail)?.iter().map(|v| v.products).sum()),
        }
    }

    pub fn products_without(&self, detail: Detail) -> StoreResult<i64> {
        let sql = match detail.usage() {
            Usage::Product(col) => format!("SELECT COUNT(*) FROM products WHERE trim({col}) = ''"),
            Usage::Child { parent, col, key } => {
                let mut st = self.conn().prepare(&format!("SELECT {parent} FROM products WHERE trim({col}) = ''"))?;
                let parents = st.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
                return Ok(parents.iter().filter(|p| detail_key(p) == key).count() as i64);
            }
            Usage::Variant(col) => format!("SELECT COUNT(*) FROM products p WHERE NOT EXISTS (SELECT 1 FROM variants v WHERE v.product_id = p.id AND trim(v.{col}) <> '')"),
            Usage::Attribute(name) => {
                return Ok(self.conn().query_row(
                    "SELECT COUNT(*) FROM products WHERE trim(COALESCE(CAST(json_extract(attributes, ?1) AS TEXT), '')) = ''",
                    [attribute_path(&name)],
                    |r| r.get(0),
                )?);
            }
        };
        Ok(self.conn().query_row(&sql, [], |r| r.get(0))?)
    }

    /// The list's value with the same letters as `typed`, whatever the capitals and spaces.
    pub fn listed_value(&self, detail: Detail, typed: &str) -> StoreResult<Option<String>> {
        let key = detail_key(typed);
        Ok(self.conn().query_row("SELECT name FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key], |r| r.get(0)).optional()?)
    }

    /// List values that match what has been typed, whatever the capitals and spaces: those
    /// starting with it first, then those with a word starting with it, then (from three
    /// letters on) the rest that contain it, each by how many products use them. With nothing
    /// typed, the most used values.
    pub fn suggest_detail(&self, detail: Detail, typed: &str, limit: usize) -> StoreResult<Vec<DetailValue>> {
        let want = detail_key(typed);
        let mut found: Vec<(u8, DetailValue)> = values(self.conn(), &detail)?
            .into_iter()
            .filter_map(|v| {
                let rank = if v.key.starts_with(&want) {
                    0
                } else if v.key.split(' ').any(|w| w.starts_with(&want)) {
                    1
                } else if want.chars().count() >= 3 && v.key.contains(&want) {
                    2
                } else {
                    return None;
                };
                Some((rank, v))
            })
            .collect();
        if want.is_empty() && detail == Detail::Size {
            // The whole list of sizes, in size order (it is already).
        } else {
            found.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.products.cmp(&a.1.products)).then(a.1.key.cmp(&b.1.key)));
        }
        Ok(found.into_iter().take(limit).map(|(_, v)| v).collect())
    }

    /// The list values `name` looks like (a letter or two apart, or the same letters spaced
    /// differently), to ask before adding it as a new one.
    pub fn look_alikes(&self, detail: Detail, name: &str) -> StoreResult<Vec<String>> {
        alikes(self.conn(), &detail, name)
    }

    /// Adds a value to the list of `detail`. Owner only. Refused when it is already there,
    /// whatever the capitals and spaces; look-alikes are the screen's to ask about first.
    pub fn add_detail_value(&mut self, owner: &User, detail: Detail, name: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let name = tidy(name);
        if name.is_empty() {
            return invalid(format!("Type the name of the {}", detail.noun()));
        }
        if name.chars().count() > 60 {
            return invalid(format!("Keep the {} to 60 letters or fewer", detail.noun()));
        }
        if let Detail::Other(kind) = &detail {
            if find_kind(self.conn(), kind)?.is_none() {
                return invalid(format!("{kind} is not one of your product details"));
            }
        }
        // A sub-item belongs to an item on the list, so no list is left belonging to nothing.
        if let Detail::SubItem(item) = &detail
            && self.listed_value(Detail::Item, item)?.is_none()
        {
            return invalid(format!("Pick the item first: {} is not on your list of items", tidy(item)));
        }
        if let Some(listed) = self.listed_value(detail.clone(), &name)? {
            return invalid(format!("{listed} is already on your list of {}", detail.plural()));
        }
        self.tx(|tx| {
            let (name, _) = add_value(tx, &detail, &name)?;
            audit(tx, Some(owner.id), &format!("{}.add", detail.list_id()), "detail_value", None, &name)?;
            Ok(name)
        })
    }

    /// Takes a value no product uses off the list of `detail`. Owner only.
    pub fn remove_detail_value(&mut self, owner: &User, detail: Detail, key: &str) -> StoreResult<()> {
        require_owner(owner)?;
        let Some(v) = values(self.conn(), &detail)?.into_iter().find(|v| v.key == key) else {
            return invalid(format!("That {} is not on the list any more", detail.noun()));
        };
        if v.products > 0 {
            return invalid(format!(
                "{} {} {}, so it stays on the list. Rename it, or rename it to another {}'s name to make the two one",
                if v.products == 1 { "1 product".to_string() } else { format!("{} products", v.products) },
                if v.products == 1 { "uses" } else { "use" },
                v.name,
                detail.noun()
            ));
        }
        self.tx(|tx| {
            tx.execute("DELETE FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key])?;
            if detail == Detail::Brand {
                // No product has the brand, so none has its models either.
                tx.execute("DELETE FROM detail_values WHERE detail = ?1", [Detail::Model(key.to_string()).list_id()])?;
            }
            if detail == Detail::Item {
                // Nor an unused item's sub-items, or how it is sold.
                tx.execute("DELETE FROM detail_values WHERE detail = ?1", [Detail::SubItem(key.to_string()).list_id()])?;
                tx.execute("DELETE FROM item_settings WHERE key = ?1", [key])?;
            }
            audit(tx, Some(owner.id), &format!("{}.remove", detail.list_id()), "detail_value", None, &v.name)
        })
    }

    /// Renames a value of `detail` (matched by its [`DetailValue::key`]) to `to`, on the list
    /// and on every product using it, in any spelling, and makes those products' names again
    /// when the value is part of them. When `to` is another value's name, the two become one,
    /// spelled as that value is. Owner only. Bills already made are not changed; reports show
    /// past sales under the new name. Returns how many products changed.
    pub fn rename_detail(&mut self, owner: &User, detail: Detail, key: &str, to: &str) -> StoreResult<usize> {
        require_owner(owner)?;
        let to = tidy(to);
        if to.is_empty() {
            return invalid(format!("Type the new name of the {}", detail.noun()));
        }
        if to.chars().count() > 60 {
            return invalid(format!("Keep the {} to 60 letters or fewer", detail.noun()));
        }
        let all = values(self.conn(), &detail)?;
        if !all.iter().any(|v| v.key == key) {
            return invalid(format!("That {} is not on the list any more", detail.noun()));
        }
        // Merging into another value keeps that value's spelling.
        let to_key = detail_key(&to);
        let merge_into = all.iter().find(|v| v.key == to_key && v.key != key).map(|v| v.name.clone());
        let to = merge_into.unwrap_or_else(|| spelling(&detail, &to));
        self.tx(|tx| {
            let n = rename_in(tx, &detail, key, &to)?;
            audit(tx, Some(owner.id), &format!("{}.rename", detail.list_id()), "detail_value", None, &format!("{key} -> {to} on {n} products"))?;
            Ok(n)
        })
    }
}

/// Renames the value `key` of `detail` to `to` on the list and on every product using it, in
/// any spelling, and makes those products' names again; returns how many products changed.
fn rename_in(conn: &Connection, detail: &Detail, key: &str, to: &str) -> StoreResult<usize> {
    let detail = detail.clone();
    // The rows holding the value, whatever its spelling, and the products they belong to.
    let matching = |sql: &str, param: Option<String>| -> StoreResult<Vec<(i64, i64)>> {
        let mut st = conn.prepare(sql)?;
        let rows: Vec<(i64, i64, Option<String>)> = match &param {
            Some(p) => st.query_map([p], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?,
            None => st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?,
        };
        Ok(rows.into_iter().filter(|(_, _, v)| v.as_deref().is_some_and(|v| detail_key(v) == key)).map(|(id, pid, _)| (id, pid)).collect())
    };
    let usage = detail.usage();
    let rows = match &usage {
        Usage::Product(col) => matching(&format!("SELECT id, id, {col} FROM products"), None)?,
        Usage::Child { parent, col, key: parent_key } => {
            let mut st = conn.prepare(&format!("SELECT id, {parent}, {col} FROM products"))?;
            let rows: Vec<(i64, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            rows.into_iter().filter(|(_, p, v)| detail_key(p) == *parent_key && detail_key(v) == key).map(|(id, _, _)| (id, id)).collect()
        }
        Usage::Variant(col) => matching(&format!("SELECT id, product_id, {col} FROM variants"), None)?,
        Usage::Attribute(name) => matching("SELECT id, id, CAST(json_extract(attributes, ?1) AS TEXT) FROM products WHERE json_valid(attributes)", Some(attribute_path(name)))?,
    };
    let mut products: Vec<i64> = rows.iter().map(|(_, p)| *p).collect();
    products.sort_unstable();
    products.dedup();
    for (id, _) in &rows {
        match &usage {
            Usage::Product(col) => conn.execute(&format!("UPDATE products SET {col} = ?1 WHERE id = ?2"), params![to, id])?,
            Usage::Child { col, .. } => conn.execute(&format!("UPDATE products SET {col} = ?1 WHERE id = ?2"), params![to, id])?,
            Usage::Variant(col) => conn.execute(&format!("UPDATE variants SET {col} = ?1 WHERE id = ?2"), params![to, id])?,
            Usage::Attribute(name) => conn.execute("UPDATE products SET attributes = json_set(attributes, ?1, ?2) WHERE id = ?3", params![attribute_path(name), to, id])?,
        };
    }
    if detail.in_name() {
        refresh_names(conn, &products)?;
    }
    conn.execute("DELETE FROM detail_values WHERE detail = ?1 AND key = ?2", params![detail.list_id(), key])?;
    add_value(conn, &detail, &to)?;
    if detail == Detail::Brand {
        // The brand's models go with it; merged into another brand, they join its list
        // (one model where both had it, spelled as that brand has it).
        move_children(conn, Detail::Model, key, &detail_key(&to))?;
    }
    if detail == Detail::Item {
        // The item's sub-items and how it is sold go with it; merged into another item,
        // the sub-items join its list and that item's way of being sold stays.
        move_children(conn, Detail::SubItem, key, &detail_key(&to))?;
        crate::items::move_setting(conn, key, &detail_key(&to))?;
    }
    Ok(products.len())
}

/// Writes every value already on the lists the one way (run by the upgrades 058 and 063):
/// [`spelling`], on the lists and on every product and size, whose names are made again. Bills
/// already made keep theirs.
pub(crate) fn tidy_casing(conn: &Connection) -> StoreResult<()> {
    let kinds = kinds(conn)?;
    let lists: Vec<(String, String)> = {
        let mut st = conn.prepare("SELECT detail, name FROM detail_values ORDER BY id")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (list, name) in lists {
        let detail = match list.split_once(':') {
            None => match list.as_str() {
                "brand" => Detail::Brand,
                "item" => Detail::Item,
                "section" => Detail::Section,
                "category" => Detail::Category,
                "colour" => Detail::Colour,
                "size" => Detail::Size,
                _ => continue,
            },
            Some(("model", k)) => Detail::Model(k.to_string()),
            Some(("subitem", k)) => Detail::SubItem(k.to_string()),
            Some(("other", k)) => match kinds.iter().find(|n| detail_key(n) == k) {
                Some(n) => Detail::Other(n.clone()),
                None => continue,
            },
            _ => continue,
        };
        let spelled = spelling(&detail, &name);
        if spelled != name {
            rename_in(conn, &detail, &detail_key(&name), &spelled)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_from_brand_item_and_model() {
        assert_eq!(product_name("Jockey", "", "Vest", "8820"), "Jockey Vest 8820");
        assert_eq!(product_name("", "", "Mundu", "Kasavu"), "Mundu Kasavu");
        assert_eq!(product_name(" Ramraj ", "", "Shirt", ""), "Ramraj Shirt");
        assert_eq!(product_name("Raymond", "Formal", "Shirt", "8820"), "Raymond Formal Shirt 8820");
        assert_eq!(Detail::Other("Blouse piece".into()).list_id(), "other:blouse piece");
        assert_eq!((Detail::Model(String::new()).label(), Detail::Colour.label(), Detail::Other("Sleeve".into()).plural()), ("Model or design".into(), "Colour".into(), "sleeve values".into()));
    }

    #[test]
    fn sizes_are_written_in_capitals() {
        let got: Vec<String> = ["xl", "s", "M", "xxxl", "2xl", " l ", "free size", "38", "kids 2-3", "xs", "3xs"].iter().map(|s| size_spelling(s)).collect();
        assert_eq!(got, ["XL", "S", "M", "XXXL", "2XL", "L", "FREE SIZE", "38", "KIDS 2-3", "XS", "3XS"]);
    }

    #[test]
    fn models_sizes_and_colours_are_in_capitals_and_the_rest_in_proper_case() {
        let cases = [
            (Detail::Model("jockey".into()), "rn underwear 8820", "RN UNDERWEAR 8820"),
            (Detail::Model(String::new()), "mysore silk", "MYSORE SILK"),
            (Detail::Colour, "light  blue", "LIGHT BLUE"),
            (Detail::Size, "free size", "FREE SIZE"),
            (Detail::Brand, "PETER ENGLAND", "Peter England"),
            (Detail::Item, "full sleeve shirt", "Full Sleeve Shirt"),
            (Detail::SubItem("shirt".into()), "formal", "Formal"),
            (Detail::Other("Fabric".into()), "pure cotton", "Pure Cotton"),
        ];
        for (detail, typed, written) in cases {
            assert_eq!(spelling(&detail, typed), written, "{typed}");
        }
    }

    #[test]
    fn sizes_are_listed_in_the_order_they_are_worn() {
        let mut keys = vec!["xl", "40", "free size", "s", "38", "xxl", "m", "4xl", "l", "100", "xs", "2xl"];
        keys.sort_by_key(|k| size_order(k));
        assert_eq!(keys, ["xs", "s", "m", "l", "xl", "2xl", "xxl", "4xl", "38", "40", "100", "free size"]);
    }

    #[test]
    fn the_upgrade_takes_off_ready_made_values_no_product_uses() {
        let mut s = Store::open_in_memory().unwrap();
        s.create_company(&crate::setup::CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        // A shop made before 2026-11-21: the ready-made lists, one size and one fabric in use.
        let now = now_string();
        for (list, names) in OLD_STARTER {
            for name in *names {
                s.conn().execute("INSERT OR IGNORE INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)", params![list, name, detail_key(name), now]).unwrap();
            }
        }
        for (kind, names) in OLD_STARTER_KINDS {
            s.conn().execute("INSERT INTO detail_kinds(name, key, created_at) VALUES (?1, ?2, ?3)", params![kind, detail_key(kind), now]).unwrap();
            for name in *names {
                s.conn().execute("INSERT INTO detail_values(detail, name, key, created_at) VALUES (?1, ?2, ?3, ?4)", params![Detail::Other(kind.to_string()).list_id(), name, detail_key(name), now]).unwrap();
            }
        }
        s.conn()
            .execute_batch(
                r#"INSERT INTO products(name, item, hsn, attributes, created_at) VALUES ('Vest', 'Vest', '6109', '{"Fabric":"Cotton"}', 'x');
                   INSERT INTO variants(product_id, sku, size, color, price, mrp, created_at) VALUES (last_insert_rowid(), 'V1', '85', '', 100, 100, 'x');
                   INSERT INTO detail_values(detail, name, key, created_at) VALUES ('size', 'Kids 2', 'kids 2', 'x');"#,
            )
            .unwrap();
        drop_unused_starters(s.conn()).unwrap();
        let names = |d: Detail| s.detail_values(d).unwrap().into_iter().map(|v| v.name).collect::<Vec<_>>();
        assert_eq!(names(Detail::Item), ["Vest"]);
        assert_eq!(names(Detail::Size), ["85", "Kids 2"], "the size in use and the owner's own stay");
        assert!(names(Detail::Colour).is_empty());
        assert_eq!(s.detail_kinds().unwrap(), ["Fabric"], "a detail a product has stays; the others go");
        assert_eq!(names(Detail::Other("Fabric".into())), ["Cotton"]);
    }

    #[test]
    fn the_upgrade_writes_models_sizes_and_colours_in_capitals() {
        let mut s = Store::open_in_memory().unwrap();
        s.create_company(&crate::setup::CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        // A shop from 1.0.14: models, colours, and word sizes in proper case.
        s.conn()
            .execute_batch(
                r#"INSERT INTO detail_values(detail, name, key, created_at) VALUES
                       ('brand', 'Jockey', 'jockey', 'x'), ('item', 'Vest', 'vest', 'x'),
                       ('model:jockey', 'RN Underwear 8820', 'rn underwear 8820', 'x'),
                       ('colour', 'Light Blue', 'light blue', 'x'), ('size', 'Free size', 'free size', 'x');
                   INSERT INTO products(name, brand, item, model, hsn, created_at) VALUES ('Jockey Vest RN Underwear 8820', 'Jockey', 'Vest', 'RN Underwear 8820', '6109', 'x');
                   INSERT INTO variants(product_id, sku, size, color, price, mrp, created_at) VALUES (last_insert_rowid(), 'J1', 'Free size', 'Light Blue', 100, 100, 'x');"#,
            )
            .unwrap();
        tidy_casing(s.conn()).unwrap();
        let names = |d: Detail| s.detail_values(d).unwrap().into_iter().map(|v| v.name).collect::<Vec<_>>();
        assert_eq!(names(Detail::Model("Jockey".into())), ["RN UNDERWEAR 8820"]);
        assert_eq!(names(Detail::Colour), ["LIGHT BLUE"]);
        assert_eq!(names(Detail::Size), ["FREE SIZE"]);
        assert_eq!(names(Detail::Brand), ["Jockey"], "a brand stays in proper case");
        let (name, model): (String, String) = s.conn().query_row("SELECT name, model FROM products", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((name.as_str(), model.as_str()), ("Jockey Vest RN UNDERWEAR 8820", "RN UNDERWEAR 8820"), "the product's name is made again");
        let (size, color): (String, String) = s.conn().query_row("SELECT size, color FROM variants", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((size.as_str(), color.as_str()), ("FREE SIZE", "LIGHT BLUE"));
    }

    #[test]
    fn the_upgrade_puts_each_model_under_the_brands_that_have_it() {
        let mut s = Store::open_in_memory().unwrap();
        s.create_company(&crate::setup::CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        // The shop as it was: one list of models for every brand.
        s.conn()
            .execute_batch(
                "INSERT INTO products(name, brand, model, hsn, created_at) VALUES
                    ('A', 'Jockey', '8820', '6109', 'x'), ('B', 'Rupa', '8820', '6109', 'x'), ('C', '', 'Kasavu', '6109', 'x');
                 INSERT INTO detail_values(detail, name, key, created_at) VALUES
                    ('model', '8820', '8820', 'x'), ('model', 'Kasavu', 'kasavu', 'x'), ('model', 'Unused', 'unused', 'x');",
            )
            .unwrap();
        models_by_brand(s.conn()).unwrap();
        let list = |b: &str| s.detail_values(Detail::Model(b.into())).unwrap().into_iter().map(|v| (v.name, v.products)).collect::<Vec<_>>();
        assert_eq!(list("jockey"), [("8820".to_string(), 1)]);
        assert_eq!(list("RUPA"), [("8820".to_string(), 1)]);
        assert_eq!(list(""), [("Kasavu".to_string(), 1), ("Unused".to_string(), 0)]);
        let old: i64 = s.conn().query_row("SELECT COUNT(*) FROM detail_values WHERE detail = 'model'", [], |r| r.get(0)).unwrap();
        assert_eq!(old, 0);
    }

    #[test]
    fn the_lists_start_with_what_products_already_use() {
        let mut s = Store::open_in_memory().unwrap();
        s.create_company(&crate::setup::CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        // Products saved before the lists existed, in several spellings.
        s.conn()
            .execute_batch(
                "INSERT INTO products(name, brand, department, category, hsn, created_at) VALUES
                    ('A', 'Biba', 'Womenswear', '', '6109', 'x'), ('B', 'Biba', '', 'Kurtis', '6109', 'x'), ('C', 'BIBA ', ' ', 'kurtis', '6109', 'x');
                 DELETE FROM detail_values;",
            )
            .unwrap();
        seed_lists(s.conn()).unwrap();
        let brands = s.detail_values(Detail::Brand).unwrap();
        assert_eq!(brands.len(), 1);
        assert_eq!((brands[0].name.as_str(), brands[0].products, brands[0].other_spellings.clone()), ("Biba", 3, vec!["BIBA".to_string()]));
        assert_eq!(s.detail_values(Detail::Section).unwrap().iter().map(|v| v.name.clone()).collect::<Vec<_>>(), ["Womenswear"]);
        assert_eq!(s.listed_value(Detail::Category, "KURTIS").unwrap().as_deref(), Some("Kurtis"), "a tie goes to the first alphabetically");
    }

    #[test]
    fn look_alikes_are_a_letter_or_two_apart_or_spaced_differently() {
        assert!(looks_alike("jockey", "jocky"));
        assert!(looks_alike("fab india", "fabindia"));
        assert!(looks_alike("van heusen", "van huesen"), "two letters swapped");
        assert!(looks_alike("biba", "bibba"));
        assert!(!looks_alike("biba", "zara"));
        assert!(looks_alike("kurtis", "kurtas"), "a warning only: the owner can still add both");
        assert!(!looks_alike("w", "x"), "too short to tell");
        assert!(!looks_alike("silk", "milk silk"));
        assert!(!looks_alike("85", "95"), "sizes a digit apart are different sizes");
        assert!(!looks_alike("8820", "8821"), "so are model numbers");
        assert_eq!(distance(&letters("kitten"), &letters("sitting")), 3);
    }
}
