//! Report cuts by product details (PRD §19.5): item reports by each item, each size and
//! colour, or items grouped by brand, item (Vest), model or design, section, category, type,
//! size, colour, price range, or any detail the owner added for products (Fabric, Weave).
//!
//! Reports read their rows one size and colour at a time with that item's details, then
//! [`roll_up`] adds them into the cut's rows. Every cut adds the same size-and-colour rows,
//! so a cut always adds up to the report without the cut: products with no value for the
//! chosen detail make a "No brand"-style group, and stitching and other services are a group
//! of their own. Details are matched ignoring capital letters and extra spaces, so "Biba",
//! "BIBA", and "Biba " are one brand.

use std::collections::HashMap;

use retail_domain::Paise;

/// How an item report's rows are cut, in the Group by menu's order: each item, each size and
/// colour, then the groups, with the details the owner added for products (Fabric, Weave…)
/// after the fixed ones ([`ItemCut::menu`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ItemCut {
    #[default]
    Item,
    Variant,
    Brand,
    /// What the product is, from the Item list: every Vest together, whatever its brand.
    Name,
    /// A kind of an item (Formal shirts), from the item's own list (PRD §7.1a).
    SubItem,
    /// The model or design list: 8820, Kasavu.
    Model,
    Section,
    Category,
    Type,
    Size,
    Colour,
    PriceRange,
    /// A detail the owner added for products, by its name as the shop spells it.
    Other(String),
}

impl ItemCut {
    /// The cuts every shop has, in the Group by menu's order; the owner's details come after.
    /// Section and category are not offered (dropped 2026-11-21: brand, item, and model are
    /// the shop's main details); their cuts stay for the code that reads older settings.
    pub const ALL: [ItemCut; 10] = [
        ItemCut::Item,
        ItemCut::Variant,
        ItemCut::Brand,
        ItemCut::Name,
        ItemCut::SubItem,
        ItemCut::Model,
        ItemCut::Type,
        ItemCut::Size,
        ItemCut::Colour,
        ItemCut::PriceRange,
    ];

    /// Every cut of a shop whose owner added the details `kinds` (Fabric, Weave…), in the
    /// Group by menu's order.
    pub fn menu(kinds: &[String]) -> Vec<ItemCut> {
        Self::ALL.iter().cloned().chain(kinds.iter().map(|k| ItemCut::Other(k.clone()))).collect()
    }

    /// The Group by menu's labels for a shop with the details `kinds`.
    pub fn labels(kinds: &[String]) -> Vec<String> {
        Self::menu(kinds).iter().map(ItemCut::label).collect()
    }

    /// The cut at position `i` of the Group by menu of a shop with the details `kinds`; each
    /// item when out of range (a detail the owner has since removed).
    pub fn at(i: i32, kinds: &[String]) -> ItemCut {
        usize::try_from(i).ok().and_then(|i| Self::menu(kinds).get(i).cloned()).unwrap_or_default()
    }

    /// The fixed cut at position `i` of the Group by menu; each item when out of range.
    pub fn from_index(i: i32) -> ItemCut {
        Self::at(i, &[])
    }

    /// Where the cut is on the Group by menu of a shop with the details `kinds`.
    pub fn index(&self, kinds: &[String]) -> i32 {
        Self::menu(kinds).iter().position(|c| c == self).unwrap_or(0) as i32
    }

    /// Whether the rows are groups of items rather than items or sizes and colours.
    pub fn is_group(&self) -> bool {
        !matches!(self, ItemCut::Item | ItemCut::Variant)
    }

    /// Whether the cut takes a whole product at a time (each item, brand, item, model,
    /// section, category, type, the owner's details) rather than each size and colour on its
    /// own (size, colour, price range).
    pub fn by_product(&self) -> bool {
        !matches!(self, ItemCut::Variant | ItemCut::Size | ItemCut::Colour | ItemCut::PriceRange)
    }

    /// The cut on the Group by menu: "Each item", "Brand", "Fabric".
    pub fn label(&self) -> String {
        let n = crate::names::current();
        match self {
            ItemCut::Item => "Each item".into(),
            ItemCut::Variant => "Each size & colour".into(),
            ItemCut::Brand => n.brand,
            ItemCut::Name => if n.item == "Item" { "Item name".into() } else { n.item },
            ItemCut::SubItem => n.sub_item,
            ItemCut::Type => "How it is sold".into(),
            ItemCut::Model => n.model,
            ItemCut::PriceRange => "Price range".into(),
            ItemCut::Other(name) => name.clone(),
            c => {
                let n = c.name();
                let mut ch = n.chars();
                ch.next().map(|f| f.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default()
            }
        }
    }

    /// The cut in a report's name: "Sales by brand".
    pub fn name(&self) -> String {
        let n = crate::names::current();
        match self {
            ItemCut::Item => "item".into(),
            ItemCut::Variant => "size and colour".into(),
            ItemCut::Brand => crate::names::lower(&n.brand),
            ItemCut::Name => if n.item == "Item" { "item name".into() } else { crate::names::lower(&n.item) },
            ItemCut::SubItem => crate::names::lower(&n.sub_item),
            ItemCut::Model => crate::names::lower(&n.model),
            ItemCut::Section => "section".into(),
            ItemCut::Category => "category".into(),
            ItemCut::Type => "how it is sold".into(),
            ItemCut::Size => "size".into(),
            ItemCut::Colour => "colour".into(),
            ItemCut::PriceRange => "price range".into(),
            ItemCut::Other(name) => name.to_lowercase(),
        }
    }

    /// Several of the cut's groups: "brands".
    pub fn plural(&self) -> String {
        let n = crate::names::current();
        match self {
            ItemCut::Item => "items".into(),
            ItemCut::Variant => "sizes and colours".into(),
            ItemCut::Brand => crate::names::plural(&n.brand),
            ItemCut::Name => if n.item == "Item" { "item names".into() } else { crate::names::plural(&n.item) },
            ItemCut::SubItem => crate::names::plural(&n.sub_item),
            ItemCut::Model => crate::names::plural(&n.model),
            ItemCut::Section => "sections".into(),
            ItemCut::Category => "categories".into(),
            ItemCut::Type => "ways of selling".into(),
            ItemCut::Size => "sizes".into(),
            ItemCut::Colour => "colours".into(),
            ItemCut::PriceRange => "price ranges".into(),
            ItemCut::Other(name) => format!("{} values", name.to_lowercase()),
        }
    }

    /// The group of products with no value for the detail.
    fn none(&self) -> String {
        let n = crate::names::current();
        match self {
            ItemCut::Brand => format!("No {}", crate::names::lower(&n.brand)),
            ItemCut::Name => if n.item == "Item" { "No item name".into() } else { format!("No {}", crate::names::lower(&n.item)) },
            ItemCut::SubItem => format!("No {}", crate::names::lower(&n.sub_item)),
            ItemCut::Model => format!("No {}", crate::names::lower(&n.model)),
            ItemCut::Section => "No section".into(),
            ItemCut::Category => "No category".into(),
            ItemCut::Size => "No size".into(),
            ItemCut::Colour => "No colour".into(),
            ItemCut::Other(name) => format!("No {}", name.to_lowercase()),
            _ => String::new(),
        }
    }
}

/// The selling-price bands of the Price range cut, in rupees: under 500, 500–999,
/// 1,000–2,499, 2,500–4,999, and 5,000 and above.
pub const PRICE_BANDS: [(i64, &str); 5] = [(0, "Under ₹500"), (500, "₹500–999"), (1_000, "₹1,000–2,499"), (2_500, "₹2,500–4,999"), (5_000, "₹5,000 and above")];

/// The price band a selling price falls in, as an index into [`PRICE_BANDS`].
pub fn price_band(price: Paise) -> usize {
    PRICE_BANDS.iter().rposition(|&(from, _)| price >= Paise::from_rupees(from)).unwrap_or(0)
}

/// A product detail as reports match it: lower case with single spaces, so "Biba", "BIBA",
/// and " Biba " are the same value.
pub fn detail_key(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A product detail as shown: its words with single spaces.
fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The group key of stitching and other services, which are not products.
pub const SERVICES: &str = "s";
/// What a group of stitching and other services is called.
pub const SERVICES_NAME: &str = "Stitching and services";

/// One size and colour as reports read it, with its product's details. Stitching and other
/// services have `vid` 0 and no details.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    pub vid: i64,
    pub pid: i64,
    pub name: String,
    pub brand: String,
    pub section: String,
    pub category: String,
    pub kind: String,
    /// The product's item (Vest), its sub-item (Formal), and model or design (8820), from
    /// their lists.
    pub item: String,
    pub sub_item: String,
    pub model: String,
    /// The details the owner added, as the product keeps them: each detail's key
    /// ([`detail_key`] of its name) and its value.
    pub others: Vec<(String, String)>,
    pub size: String,
    pub colour: String,
    pub price: Paise,
    pub metres: bool,
    pub sku: String,
    /// The size has pieces at another price too (PRD §28): its row says its price.
    pub other_prices: bool,
}

impl Facts {
    /// The group this size and colour falls in under `cut`: a key that ignores capitals and
    /// extra spaces (and keeps metres apart from pieces, which cannot be added), and how the
    /// group is named.
    pub fn group(&self, cut: &ItemCut) -> (String, String) {
        if self.vid == 0 {
            return (SERVICES.into(), SERVICES_NAME.into());
        }
        let detail = |value: &str| if value.trim().is_empty() { (String::new(), cut.none()) } else { (detail_key(value), tidy(value)) };
        let (key, name) = match cut {
            ItemCut::Item => (self.pid.to_string(), self.name.clone()),
            ItemCut::Variant => (self.vid.to_string(), self.name.clone()),
            ItemCut::Brand => detail(&self.brand),
            ItemCut::Name => detail(&self.item),
            // A model belongs to its brand: Jockey's 8820 and Rupa's 8820 are two groups, each
            // named with its brand.
            ItemCut::Model if self.model.trim().is_empty() => (String::new(), cut.none()),
            ItemCut::Model => (format!("{}/{}", detail_key(&self.brand), detail_key(&self.model)), crate::details::product_name(&self.brand, "", "", &self.model)),
            // A sub-item belongs to its item: Formal shirts and Formal trousers are two groups,
            // each named with its item.
            ItemCut::SubItem if self.sub_item.trim().is_empty() => (String::new(), cut.none()),
            ItemCut::SubItem => (format!("{}/{}", detail_key(&self.item), detail_key(&self.sub_item)), crate::details::product_name("", &self.sub_item, &self.item, "")),
            ItemCut::Other(name) => {
                let key = detail_key(name);
                detail(self.others.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str()).unwrap_or(""))
            }
            ItemCut::Section => detail(&self.section),
            ItemCut::Category => detail(&self.category),
            ItemCut::Type => (self.kind.clone(), kind_name(&self.kind).to_string()),
            ItemCut::Size => detail(&self.size),
            ItemCut::Colour => detail(&self.colour),
            ItemCut::PriceRange => {
                let band = price_band(self.price);
                (band.to_string(), PRICE_BANDS[band].1.to_string())
            }
        };
        (format!("{}:{key}", if self.metres { 'm' } else { 'p' }), name)
    }
}

/// How the "How it is sold" cut names a way of selling (the item decides it, PRD §7.1a).
pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "saree" => "One piece per colour",
        "fabric" => "By the metre",
        _ => "With sizes and colours",
    }
}

/// Numbers a report adds up, row by row.
pub(crate) trait Tally: Default + Clone {
    fn add(&mut self, other: &Self);
}

/// One row of a cut: an item, a size and colour, or a group, with its numbers added up.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rolled<T> {
    /// The group key, as [`Facts::group`] makes it, to list a group's items.
    pub key: String,
    /// Product id for each item, variant id for each size and colour, 0 for groups and
    /// stitching and services.
    pub id: i64,
    pub name: String,
    /// Size and colour, for each size and colour.
    pub detail: String,
    /// The item's brand; empty on groups.
    pub brand: String,
    /// How many products the row covers.
    pub items: i64,
    pub metres: bool,
    /// The details of the first size and colour in the row: for each size and colour, its
    /// own size, colour, item code, and price.
    pub facts: Facts,
    pub tally: T,
}

/// The groups a report keeps (PRD §19.5): any mix of details, each a cut and a group key
/// from [`Facts::group`], such as brand Biba, item Kurti, and size M. A size and colour is
/// kept when it is in every one; with none, everything is kept. One group of an earlier
/// report (`Some((cut, key))`) and no group (`None`) convert into it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Only(pub Vec<(ItemCut, String)>);

impl Only {
    /// Whether a size and colour is in every group.
    pub(crate) fn keeps(&self, f: &Facts) -> bool {
        self.0.iter().all(|(cut, key)| f.group(cut).0 == *key)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The cut of the last group added, which a statement's headings follow.
    pub fn last_cut(&self) -> Option<&ItemCut> {
        self.0.last().map(|(cut, _)| cut)
    }

    /// Whether every group takes whole products (brand, item…) rather than some of their
    /// sizes and colours (size, colour, price range).
    pub fn by_product(&self) -> bool {
        self.0.iter().all(|(cut, _)| cut.by_product())
    }
}

impl From<Option<(ItemCut, &str)>> for Only {
    fn from(one: Option<(ItemCut, &str)>) -> Self {
        Only(one.map(|(cut, key)| (cut, key.to_string())).into_iter().collect())
    }
}

impl From<Vec<(ItemCut, String)>> for Only {
    fn from(groups: Vec<(ItemCut, String)>) -> Self {
        Only(groups)
    }
}

impl From<&Only> for Only {
    fn from(only: &Only) -> Self {
        only.clone()
    }
}

/// Adds size-and-colour rows into the rows of `cut`, keeping only those in every group of
/// `within`. A group is named with the spelling most of its sizes and colours use; a group by
/// the metre whose name is also a group of pieces says so ("White, by the metre"). Rows come
/// in no particular order.
pub(crate) fn roll_up<T: Tally>(rows: &[(Facts, T)], cut: &ItemCut, within: &Only) -> Vec<Rolled<T>> {
    let mut out: Vec<Rolled<T>> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut spellings: Vec<HashMap<String, usize>> = Vec::new();
    let mut products: Vec<Vec<i64>> = Vec::new();
    for (f, t) in rows {
        if !within.keeps(f) {
            continue;
        }
        let (key, name) = f.group(cut);
        let i = *at.entry(key.clone()).or_insert_with(|| {
            out.push(Rolled {
                key,
                id: match cut {
                    ItemCut::Item => f.pid,
                    ItemCut::Variant => f.vid,
                    _ => 0,
                },
                name: name.clone(),
                detail: match cut {
                    ItemCut::Variant if f.other_prices => tidy(&format!("{} {} · {}", f.size, f.colour, f.price.format_inr_short())),
                    ItemCut::Variant => tidy(&format!("{} {}", f.size, f.colour)),
                    _ => String::new(),
                },
                brand: if cut.is_group() { String::new() } else { tidy(&f.brand) },
                items: 0,
                metres: f.metres,
                facts: f.clone(),
                tally: T::default(),
            });
            spellings.push(HashMap::new());
            products.push(Vec::new());
            out.len() - 1
        });
        out[i].tally.add(t);
        *spellings[i].entry(name).or_default() += 1;
        if f.vid != 0 && !products[i].contains(&f.pid) {
            products[i].push(f.pid);
        }
    }
    for (i, r) in out.iter_mut().enumerate() {
        r.items = products[i].len() as i64;
        if cut.is_group() {
            // The most used spelling; the first in alphabetical order on a tie.
            r.name = spellings[i].iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(n, _)| n.clone()).unwrap_or_default();
        }
    }
    if cut.is_group() {
        let value = |key: &str| key.split_once(':').map(|(_, v)| v.to_string());
        let pieces: Vec<String> = out.iter().filter(|r| !r.metres).filter_map(|r| value(&r.key)).collect();
        for r in out.iter_mut().filter(|r| r.metres && value(&r.key).is_some_and(|v| pieces.contains(&v))) {
            r.name = format!("{}, by the metre", r.name);
        }
    }
    out
}

impl Tally for crate::reports::ItemSales {
    fn add(&mut self, o: &Self) {
        self.sold = self.sold + o.sold;
        self.returned = self.returned + o.returned;
        self.gross = self.gross + o.gross;
        self.discount = self.discount + o.discount;
        self.sales = self.sales + o.sales;
        self.cost = self.cost + o.cost;
    }
}

impl Tally for crate::reports::BoughtSold {
    fn add(&mut self, o: &Self) {
        self.bought = self.bought + o.bought;
        self.sent_back = self.sent_back + o.sent_back;
        self.sold = self.sold + o.sold;
        self.returned = self.returned + o.returned;
        self.on_hand = self.on_hand + o.on_hand;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_match_whatever_the_capitals_and_spaces() {
        assert_eq!(detail_key(" Biba "), detail_key("BIBA"));
        assert_eq!(detail_key("Fab  India"), "fab india");
        assert_eq!(tidy("  Fab   India "), "Fab India");
    }

    #[test]
    fn price_bands_start_at_their_first_rupee() {
        let band = |r: i64| PRICE_BANDS[price_band(Paise::from_rupees(r))].1;
        assert_eq!(band(0), "Under ₹500");
        assert_eq!(price_band(Paise(49_999)), 0);
        assert_eq!(band(500), "₹500–999");
        assert_eq!(band(999), "₹500–999");
        assert_eq!(band(1_000), "₹1,000–2,499");
        assert_eq!(band(4_999), "₹2,500–4,999");
        assert_eq!(band(5_000), "₹5,000 and above");
        assert_eq!(band(85_000), "₹5,000 and above");
    }

    #[test]
    fn the_menu_order_round_trips() {
        for (i, c) in ItemCut::ALL.iter().enumerate() {
            assert_eq!(ItemCut::from_index(i as i32), *c);
        }
        let kinds = vec!["Fabric".to_string(), "Weave".to_string()];
        let n = ItemCut::ALL.len() as i32;
        assert_eq!(ItemCut::at(n, &kinds), ItemCut::Other("Fabric".into()));
        assert_eq!(ItemCut::at(n + 1, &kinds), ItemCut::Other("Weave".into()));
        assert_eq!(ItemCut::at(n + 2, &kinds), ItemCut::Item);
        assert_eq!(ItemCut::Other("Weave".into()).index(&kinds), n + 1);
        assert_eq!(ItemCut::labels(&kinds)[4], "Sub-item");
        assert_eq!(ItemCut::labels(&kinds)[3], "Item name");
        assert_eq!(ItemCut::labels(&kinds)[ItemCut::ALL.len()], "Fabric");
        assert!(!ItemCut::ALL.contains(&ItemCut::Section) && !ItemCut::ALL.contains(&ItemCut::Category), "section and category are not offered");
        assert_eq!(ItemCut::from_index(-1), ItemCut::Item);
        assert_eq!(ItemCut::from_index(99), ItemCut::Item);
        assert!(ItemCut::ALL.iter().all(|c| c.is_group() == !matches!(c, ItemCut::Item | ItemCut::Variant)));
    }
}
