//! Display helpers shared by screens.

use retail_domain::Paise;
use slint::{ModelRc, SharedString, VecModel};

pub fn money(p: Paise) -> SharedString {
    p.format_inr().into()
}

/// "3 at ₹949 · 6 at ₹1,049": a size's pieces at each of its prices, from
/// `Store::size_prices` (PRD §28), so the counter and the vendor bill see the split at a
/// glance. Empty for a size with one price.
pub fn price_split(rows: &[retail_store::catalog::VariantInfo]) -> String {
    if rows.len() < 2 {
        return String::new();
    }
    rows.iter().map(|v| format!("{} at {}", if v.on_hand.is_positive() { v.on_hand.to_string() } else { "none".into() }, money_short(v.price))).collect::<Vec<_>>().join(" · ")
}

/// Whole rupees when there are no paise: `₹1,438`, else `₹1,438.50`.
pub fn money_short(p: Paise) -> SharedString {
    if p.0 % 100 == 0 {
        let s = p.format_inr();
        s.trim_end_matches(".00").to_string().into()
    } else {
        p.format_inr().into()
    }
}

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// `rows` in the list the screen already has when it has as many rows, changing only the rows
/// that differ: the rows stay the same on screen, so a box typed in keeps the keyboard (Nav).
/// A new list otherwise.
pub fn keep_rows<T: Clone + PartialEq + 'static>(current: ModelRc<T>, rows: Vec<T>) -> ModelRc<T> {
    use slint::Model;
    if let Some(vm) = current.as_any().downcast_ref::<VecModel<T>>()
        && vm.row_count() == rows.len()
    {
        for (i, r) in rows.into_iter().enumerate() {
            if vm.row_data(i).as_ref() != Some(&r) {
                vm.set_row_data(i, r);
            }
        }
        return current;
    }
    model(rows)
}

pub fn strings(v: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    model(v.into_iter().map(SharedString::from).collect())
}

pub fn plural(n: i64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// `12 Dec` this year, `12 Dec 2025` before it.
pub fn short_day(d: time::Date) -> String {
    let full = retail_store::clock::display_date(d);
    if d.year() == retail_store::clock::today().year() { full.rsplit_once(' ').map(|(day, _)| day.to_string()).unwrap_or(full) } else { full }
}

/// `2026-04-05` -> `05 Apr 2026`.
pub fn date_text(iso: &str) -> String {
    retail_store::clock::parse_date(iso).map(retail_store::clock::display_date).unwrap_or_else(|_| iso.to_string())
}

/// `2026-04-05` -> `Sun 05 Apr 2026`, for a day promised to a customer; empty for no date.
pub fn day_text(iso: &str) -> String {
    match retail_store::clock::parse_date(iso) {
        Ok(d) => format!("{} {}", &d.weekday().to_string()[..3], retail_store::clock::display_date(d)),
        Err(_) => iso.to_string(),
    }
}

/// An item's name with its brand beside it, as reports list items (PRD §19.5), so two
/// products of the same name from different brands can be told apart: "Cotton kurti (Biba)".
/// A name made from the brand, item, and model already starts with the brand ("Jockey Vest
/// 8820"), so it is shown as it is.
pub fn item_name(name: &str, brand: &str) -> String {
    let brand = brand.trim();
    let has_it = name.len() >= brand.len() && name.get(..brand.len()).is_some_and(|start| start.eq_ignore_ascii_case(brand)) && name[brand.len()..].starts_with(' ');
    if brand.is_empty() || has_it { name.to_string() } else { format!("{name} ({brand})") }
}

/// A choice's name as it is matched while typed (SearchSelect): letters and digits only, in
/// small letters, so "tamilnadu", "Tamil Nadu", and "TAMIL NADU" are the same.
fn match_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The choices that match what is typed, best first (SearchSelect, PRD §4.4): those starting
/// with it, then those with a word starting with it ("pradesh"), then any with it inside.
/// Nothing typed gives every choice, in order.
pub fn pick_matches<'a>(choices: &'a [String], typed: &str) -> Vec<&'a str> {
    let q = match_key(typed);
    let mut found: Vec<(u8, usize)> = choices
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let key = match_key(c);
            let rank = if key.starts_with(&q) {
                0
            } else if word_starts(c).any(|rest| match_key(rest).starts_with(&q)) {
                1
            } else if key.contains(&q) {
                2
            } else {
                return None;
            };
            Some((rank, i))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, i)| choices[i].as_str()).collect()
}

/// Where a value is among the choices, matched as typing is (`pick_matches`).
pub fn pick_position(choices: &[String], value: &str) -> Option<usize> {
    let key = match_key(value);
    if key.is_empty() {
        return None;
    }
    choices.iter().position(|c| match_key(c) == key)
}

/// The name from each of its words on: "Tamil Nadu", then "Nadu".
fn word_starts(s: &str) -> impl Iterator<Item = &str> {
    let mut prev_word = false;
    s.char_indices().filter_map(move |(i, ch)| {
        let starts = ch.is_alphanumeric() && !prev_word;
        prev_word = ch.is_alphanumeric();
        starts.then(|| &s[i..])
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_brand_is_shown_once() {
        assert_eq!(super::item_name("Jockey Vest 8820", "Jockey"), "Jockey Vest 8820");
        assert_eq!(super::item_name("Cotton kurti", "Biba"), "Cotton kurti (Biba)");
        assert_eq!(super::item_name("Biba", "Biba"), "Biba (Biba)");
        assert_eq!(super::item_name("Bibaz kurti", "Biba"), "Bibaz kurti (Biba)");
        assert_eq!(super::item_name("Mundu Kasavu", ""), "Mundu Kasavu");
    }

    #[test]
    fn choices_match_as_typed_best_first() {
        let states: Vec<String> = retail_store::setup::STATES.iter().map(|(_, n)| n.to_string()).collect();
        let m = |t: &str| super::pick_matches(&states, t);
        assert_eq!(m("").len(), states.len());
        assert_eq!(m("chh"), ["Chhattisgarh"]);
        assert_eq!(m("CHHATTIS"), ["Chhattisgarh"]);
        assert_eq!(m("tamilnadu"), ["Tamil Nadu"]);
        assert_eq!(m("kar"), ["Karnataka"]);
        // Starting with it, then a word starting with it, then any with it inside.
        assert_eq!(&m("na")[..3], ["Nagaland", "Dadra and Nagar Haveli and Daman and Diu", "Tamil Nadu"]);
        assert_eq!(&m("ma")[..3], ["Madhya Pradesh", "Maharashtra", "Manipur"]);
        assert!(m("ma").contains(&"Himachal Pradesh"));
        assert_eq!(m("pradesh"), ["Andhra Pradesh", "Arunachal Pradesh", "Himachal Pradesh", "Madhya Pradesh", "Uttar Pradesh"]);
        assert!(m("orissa").is_empty());
        assert_eq!(super::pick_position(&states, "karnataka"), states.iter().position(|s| s == "Karnataka"));
        assert_eq!(super::pick_position(&states, " Tamil  nadu "), states.iter().position(|s| s == "Tamil Nadu"));
        assert_eq!(super::pick_position(&states, "kar"), None);
        assert_eq!(super::pick_position(&states, ""), None);
    }
}

/// A credit limit as typed: empty is none (PRD §14).
pub fn parse_limit(text: &str) -> Result<Option<Paise>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match Paise::parse(t) {
        Ok(p) if p.is_negative() => Err("A limit cannot be below zero. Leave it empty for no limit.".into()),
        Ok(p) => Ok(Some(p)),
        Err(_) => Err(format!("'{t}' is not an amount. Type it like 5000, or leave it empty.")),
    }
}

/// A credit limit for its field: `5000`, or `5000.50` when it has paise.
pub fn limit_text(p: Paise) -> String {
    if p.0 % 100 == 0 { (p.0 / 100).to_string() } else { p.to_plain() }
}

/// A scanned code as said on screen: a long QR code is cut short (it is kept whole).
pub fn short_code(code: &str) -> String {
    if code.chars().count() <= 48 {
        code.to_string()
    } else {
        format!("{}…", code.chars().take(45).collect::<String>())
    }
}
