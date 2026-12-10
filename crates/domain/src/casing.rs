//! How names are written, whatever way they are typed (the user, 2026-11-26: "my dad adds
//! whatever he likes, otherwise it won't look nice").
//!
//! - [`capitals`]: vendor names, models, sizes, and colours, all in capitals ("KV TEXTILE
//!   TRADERS", "RN 8820", "FREE SIZE", "LIGHT BLUE"; the user's dad, 2026-11-29).
//! - [`proper`]: everything else a person reads as a name (brands, items, sub-items,
//!   customers, tailors): each word with a capital first letter ("Allen Solly", "Formal
//!   Shirt", "Lakshmi Rao"). A word with a digit is in capitals ("2XL", "US20"); two letters
//!   typed in capitals stay so ("US"), and three ("VIP") unless the whole name was typed in
//!   capitals; small joining words stay small ("Shirt with Pocket"). Words in scripts without
//!   capitals (Kannada) are as typed.
//!
//! The boxes write names this way while they are typed ([`proper_as_typed`] and capitals),
//! and the store again when they are saved.

/// Words with single spaces between them.
fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

/// All in capitals, with single spaces.
pub fn capitals(s: &str) -> String {
    words(s).join(" ").to_uppercase()
}

const SMALL: [&str; 9] = ["and", "of", "with", "for", "the", "in", "on", "to", "by"];

/// Each word with a capital first letter (see the module).
pub fn proper(s: &str) -> String {
    let ws = words(s);
    let has_lower = s.chars().any(|c| c.is_lowercase());
    let single = ws.len() == 1;
    ws.iter().enumerate().map(|(i, w)| proper_word(w, i, has_lower, single)).collect::<Vec<_>>().join(" ")
}

/// [`proper`] while the name is being typed: only the capitals change, so every space typed
/// stays where it is and the cursor does not move ("allen " is "Allen ", ready for "solly").
pub fn proper_as_typed(s: &str) -> String {
    let has_lower = s.chars().any(|c| c.is_lowercase());
    let single = words(s).len() <= 1;
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let mut i = 0;
    let flush = |word: &mut String, out: &mut String, i: &mut usize| {
        if !word.is_empty() {
            out.push_str(&proper_word(word, *i, has_lower, single));
            *i += 1;
            word.clear();
        }
    };
    for c in s.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out, &mut i);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out, &mut i);
    out
}

/// One word of a name in proper case; `i` is where it is in the name.
fn proper_word(w: &str, i: usize, has_lower: bool, single: bool) -> String {
    let letters = w.chars().filter(|c| c.is_alphabetic()).count();
    if ordinal(w) {
        return w.to_lowercase();
    }
    if w.chars().any(|c| c.is_ascii_digit()) {
        return w.to_uppercase();
    }
    let all_caps = w.chars().any(|c| c.is_uppercase()) && !w.chars().any(|c| c.is_lowercase());
    // Two capitals are kept always (US, XL); three when the name was not all typed in
    // capitals (VIP), as "MEN" in "PRIME MEN" is a word, not letters.
    if all_caps && (letters == 2 || (letters == 3 && (has_lower || single))) {
        return w.to_string();
    }
    let lower = w.to_lowercase();
    if i > 0 && SMALL.contains(&lower.as_str()) {
        return lower;
    }
    capital_parts(&lower)
}

/// "1st", "2nd", "3rd", "4th" in an address stay small (the user's dad, 2026-12-10: every box
/// writes names this way), also while the ending is typed ("3r"); a comma may follow.
fn ordinal(w: &str) -> bool {
    let core = w.trim_end_matches(|c: char| !c.is_alphanumeric());
    let end = core.trim_start_matches(|c: char| c.is_ascii_digit());
    if end.len() == core.len() || end.is_empty() {
        return false;
    }
    matches!(end.to_lowercase().as_str(), "st" | "nd" | "rd" | "th" | "s" | "n" | "r" | "t")
}

/// A capital after the start, a hyphen, or a full stop: "t-shirt" → "T-Shirt", "s.v." →
/// "S.V."; not after an apostrophe: "men's" → "Men's".
fn capital_parts(w: &str) -> String {
    let mut out = String::with_capacity(w.len());
    let mut up = true;
    for c in w.chars() {
        if up && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
        if c == '-' || c == '.' || c == '(' || c == '/' {
            up = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_written_one_way() {
        assert_eq!(capitals("  kv textile   traders "), "KV TEXTILE TRADERS");
        assert_eq!(capitals("alpha enterprises"), "ALPHA ENTERPRISES");
        assert_eq!(proper("allen solly"), "Allen Solly");
        assert_eq!(proper("LAKSHMI RAO"), "Lakshmi Rao");
        assert_eq!(proper("light   blue"), "Light Blue");
        assert_eq!(proper("VIP"), "VIP");
        assert_eq!(proper("jockey US 20"), "Jockey US 20");
        assert_eq!(proper("JOCKEY US 20"), "Jockey US 20");
        assert_eq!(proper("PRIME MEN SHIRT"), "Prime Men Shirt");
        assert_eq!(proper("us20"), "US20");
        assert_eq!(proper("t-shirt"), "T-Shirt");
        assert_eq!(proper("men's formal shirt with pocket"), "Men's Formal Shirt with Pocket");
        assert_eq!(proper("and more"), "And More");
        assert_eq!(proper("s.v. textiles"), "S.V. Textiles");
        assert_eq!(proper("ಮೈಸೂರು silk"), "ಮೈಸೂರು Silk");
        assert_eq!(proper("2nd cross, 3RD main, 11th block"), "2nd Cross, 3rd Main, 11th Block");
        assert_eq!(proper("2xl 40s"), "2XL 40s");
        assert_eq!(proper(""), "");
    }

    #[test]
    fn names_take_their_capitals_as_they_are_typed() {
        // Each step of typing keeps its spaces, so the next word can follow.
        let steps: Vec<String> = ["a", "al", "allen", "allen ", "allen s", "allen solly"].iter().map(|s| proper_as_typed(s)).collect();
        assert_eq!(steps, ["A", "Al", "Allen", "Allen ", "Allen S", "Allen Solly"]);
        assert_eq!(proper_as_typed("  peter   england "), "  Peter   England ");
        assert_eq!(proper_as_typed("us polo"), "Us Polo");
        assert_eq!(proper_as_typed("US polo"), "US Polo");
        assert_eq!(proper_as_typed("shirt with pocket"), "Shirt with Pocket");
        assert_eq!(proper_as_typed("t-shirt"), "T-Shirt");
        assert_eq!(proper_as_typed(""), "");
        // An address's "3rd" stays small while its ending is typed.
        let steps: Vec<String> = ["3", "3r", "3rd", "3rd m"].iter().map(|s| proper_as_typed(s)).collect();
        assert_eq!(steps, ["3", "3r", "3rd", "3rd M"]);
        // What is typed ends as the store writes it.
        for typed in ["allen solly", "JOCKEY", "men's formal shirt with pocket", "us20 vest", "VIP"] {
            assert_eq!(proper_as_typed(typed), proper(typed), "{typed}");
        }
    }
}
