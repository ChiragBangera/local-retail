//! The shop's lists (PRD §7.1, §19.5): a product is a brand, an item, and a model or design
//! picked from lists, and its name is made from them; sizes, colours, and every other detail
//! are lists too. Nothing about a product is free text: a value not on its list is refused by
//! the commands. Only the owner adds to a list (with look-alikes caught), capitals and extra
//! spaces make no new value, the owner renames, merges, or removes a value in one place, the
//! spreadsheet adds nothing new without the owner agreeing, and Add product fills in from the
//! last product, the last of a brand, or the last of an item.

mod common;
use common::SignInByPin;

use retail_domain::Paise;
use retail_store::catalog::{ProductEdit, ProductInput, ProductKind, VariantInput};
use retail_store::details::Detail;
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

fn input(item: &str, model: &str, brand: &str, section: &str, category: &str, sizes: &[&str]) -> ProductInput {
    ProductInput {
        sub_item: String::new(),
        item: item.into(),
        model: model.into(),
        brand: brand.into(),
        department: section.into(),
        category: category.into(),
        kind: ProductKind::Garment,
        hsn: "620444".into(),
        unit: "PCS".into(),
        reorder_level: 2,
        attributes: vec![],
        variants: sizes.iter().map(|s| VariantInput { size: (*s).into(), color: "Teal".into(), price: Paise::from_rupees(949), ..Default::default() }).collect(),
    }
}

fn product(s: &mut Store, owner: &User, item: &str, model: &str, brand: &str, section: &str, category: &str) -> i64 {
    s.create_product(owner, &input(item, model, brand, section, category, &["M"])).unwrap()
}

fn summary(s: &Store, pid: i64) -> retail_store::catalog::ProductSummary {
    s.products("").unwrap().into_iter().find(|p| p.id == pid).unwrap()
}

fn names(list: &[retail_store::details::DetailValue]) -> Vec<&str> {
    list.iter().map(|v| v.name.as_str()).collect()
}

/// Edit product with only its details changed, as the app saves it.
fn edit_details(s: &mut Store, owner: &User, product_id: i64, e: &ProductEdit) -> Result<usize, StoreError> {
    s.save_product_edit(owner, product_id, e, &[], &[], &[])
}

fn invalid(r: Result<impl std::fmt::Debug, StoreError>) -> String {
    match r {
        Err(StoreError::Invalid(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    // A shop starts with empty lists; the owner adds the shop's own values.
    for item in ["Kurti", "Kurta", "Shirt", "T-Shirt", "Vest", "Briefs", "Shorts", "Pant"] {
        s.add_detail_value(&owner, Detail::Item, item).unwrap();
    }
    for size in ["S", "M", "L", "XL", "85", "90", "95"] {
        s.add_detail_value(&owner, Detail::Size, size).unwrap();
    }
    for colour in ["Teal", "White", "Black"] {
        s.add_detail_value(&owner, Detail::Colour, colour).unwrap();
    }
    for section in ["Womenswear", "Menswear"] {
        s.add_detail_value(&owner, Detail::Section, section).unwrap();
    }
    for (d, v) in [
        (Detail::Brand, "Biba"),
        (Detail::Brand, "Fab India"),
        (Detail::Brand, "Fabindia"),
        (Detail::Category, "Kurtis"),
        (Detail::Category, "Kurtas"),
        (Detail::Category, "Shirts"),
        (Detail::Model("Biba".into()), "Cotton"),
        (Detail::Model("Biba".into()), "Anarkali"),
        (Detail::Model("Fab India".into()), "Linen"),
        (Detail::Model("Fabindia".into()), "Silk"),
    ] {
        s.add_detail_value(&owner, d, v).unwrap();
    }
    product(&mut s, &owner, "Kurti", "Cotton", "Biba", "Womenswear", "Kurtis");
    product(&mut s, &owner, "Kurti", "Anarkali", "Biba", "Womenswear", "Kurtis");
    product(&mut s, &owner, "Shirt", "Linen", "Fab India", "Menswear", "Shirts");
    product(&mut s, &owner, "Kurta", "Silk", "Fabindia", "Menswear", "Kurtas");
    product(&mut s, &owner, "T-Shirt", "", "", "Menswear", "");
    (s, owner)
}

#[test]
fn a_new_shop_starts_with_empty_lists_of_its_own() {
    // The user (2026-11-21): the values are the shop's own, so nothing is made up.
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    for d in [Detail::Brand, Detail::Item, Detail::Model(String::new()), Detail::Size, Detail::Colour] {
        assert!(s.detail_values(d.clone()).unwrap().is_empty(), "{d:?}");
    }
    assert!(s.detail_kinds().unwrap().is_empty(), "no Fabric, Weave, or Blouse piece");
    // The lists: brand, item, sub-item, model, size, colour; section and category are not
    // offered.
    assert_eq!(s.all_details().unwrap(), [Detail::Brand, Detail::Item, Detail::SubItem(String::new()), Detail::Model(String::new()), Detail::Size, Detail::Colour]);
    // The owner adds the shop's own; a detail the owner adds comes after the five.
    s.add_detail_value(&owner, Detail::Size, "40").unwrap();
    s.add_detail_kind(&owner, "Fabric").unwrap();
    let all = s.all_details().unwrap();
    assert_eq!((all.len(), all[6].clone()), (7, Detail::Other("Fabric".into())));
    assert_eq!(names(&s.detail_values(Detail::Size).unwrap()), ["40"]);
}

#[test]
fn names_are_made_from_brand_item_and_model_and_never_twice() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Brand, "Jockey").unwrap();
    s.add_detail_value(&owner, Detail::Model("Jockey".into()), "8820").unwrap();
    let mut vest = input("vest", "8820", " JOCKEY", "MENSWEAR", "", &["85", "90"]);
    vest.variants[1].color = "white".into();
    let p = s.create_product(&owner, &vest).unwrap();
    let saved = summary(&s, p);
    assert_eq!((saved.name.as_str(), saved.item.as_str(), saved.model.as_str(), saved.brand.as_str()), ("Jockey Vest 8820", "Vest", "8820", "Jockey"));
    let vs = s.product_variants(p).unwrap();
    assert_eq!((vs[1].size.as_str(), vs[1].color.as_str(), vs[1].display_name().as_str()), ("90", "WHITE", "Jockey Vest 8820 · 90 · WHITE"));
    assert_eq!(s.search_variants("jockey vest 90", 5).unwrap().len(), 1);

    // The same brand, item, and model again is refused; another model is a new product.
    let err = invalid(s.create_product(&owner, &input("Vest", "8820", "Jockey", "", "", &["95"])));
    assert!(err.starts_with("Jockey Vest 8820 is already a product"), "{err}");
    s.add_detail_value(&owner, Detail::Model("Jockey".into()), "8821").unwrap();
    let other = s.create_product(&owner, &input("Vest", "8821", "Jockey", "", "", &["95"])).unwrap();
    assert_eq!(summary(&s, other).name, "Jockey Vest 8821");

    // Nothing typed is kept: an item, model, size, or colour not on its list is refused, and
    // an item is required.
    let before = s.products("").unwrap().len();
    assert!(invalid(s.create_product(&owner, &input("Banian", "", "Jockey", "", "", &["M"]))).starts_with("Banian is not on your list of items"));
    assert!(invalid(s.create_product(&owner, &input("Vest", "9999", "Jockey", "", "", &["M"]))).starts_with("9999 is not on your list of Jockey models and designs"));
    assert!(invalid(s.create_product(&owner, &input("Vest", "", "Jockey", "", "", &["7XL"]))).starts_with("7XL is not on your list of sizes"));
    let mut odd = input("Vest", "", "Jockey", "", "", &["M"]);
    odd.variants[0].color = "Sea foam".into();
    assert!(invalid(s.create_product(&owner, &odd)).starts_with("Sea foam is not on your list of colours"));
    assert!(invalid(s.create_product(&owner, &input("  ", "", "Jockey", "", "", &["M"]))).starts_with("Pick what it is from your items"));
    assert_eq!(s.products("").unwrap().len(), before, "nothing was saved");

    // Adding a size or colour later picks from the lists too, and never twice.
    assert!(invalid(s.add_variant(&owner, p, &VariantInput { size: "7XL".into(), price: Paise::from_rupees(350), ..Default::default() })).contains("not on your list of sizes"));
    assert!(invalid(s.add_variant(&owner, p, &VariantInput { size: "85".into(), color: "teal".into(), price: Paise::from_rupees(350), ..Default::default() })).starts_with("85 TEAL is already on Jockey Vest 8820"));

    // Renaming a brand, item, or model renames every product made from it.
    s.rename_detail(&owner, Detail::Item, "vest", "Vest (Sleeveless)").unwrap();
    s.rename_detail(&owner, Detail::Brand, "jockey", "Jockey India").unwrap();
    assert_eq!(summary(&s, p).name, "Jockey India Vest (Sleeveless) 8820");
    assert!(s.books_balance().unwrap());
}

#[test]
fn other_details_are_lists_the_owner_adds() {
    let (mut s, owner) = shop();
    // The shop's own details and values (a new shop has none).
    s.add_detail_value(&owner, Detail::Item, "Saree").unwrap();
    s.add_detail_value(&owner, Detail::Item, "Blouse").unwrap();
    s.add_detail_value(&owner, Detail::Colour, "Maroon").unwrap();
    s.add_detail_value(&owner, Detail::Section, "Sarees").unwrap();
    for kind in ["Fabric", "Weave", "Blouse piece"] {
        s.add_detail_kind(&owner, kind).unwrap();
    }
    s.add_detail_value(&owner, Detail::Other("Fabric".into()), "Pure Silk").unwrap();
    s.add_detail_value(&owner, Detail::Other("Fabric".into()), "Cotton").unwrap();
    s.add_detail_value(&owner, Detail::Other("Blouse piece".into()), "Included").unwrap();
    let mut saree = input("Saree", "", "", "Sarees", "", &[]);
    saree.kind = ProductKind::Saree;
    saree.variants = vec![VariantInput { color: "Maroon".into(), price: Paise::from_rupees(7_900), ..Default::default() }];
    saree.attributes = vec![("fabric".into(), "pure SILK".into()), ("Blouse piece".into(), "included".into()), ("Weave".into(), String::new())];
    let p = s.create_product(&owner, &saree).unwrap();
    assert_eq!(s.product_attributes(p).unwrap(), [("Blouse piece".to_string(), "Included".to_string()), ("Fabric".to_string(), "Pure Silk".to_string())], "spelled as the lists spell them; empty left out");

    // A detail the shop has not added, or a value not on its list, is refused.
    let mut sleeve = saree.clone();
    sleeve.model = String::new();
    sleeve.item = "Blouse".into();
    sleeve.attributes = vec![("Sleeve".into(), "Elbow".into())];
    assert!(invalid(s.create_product(&owner, &sleeve)).starts_with("Sleeve is not one of your product details"));
    sleeve.attributes = vec![("Fabric".into(), "Velvet".into())];
    assert!(invalid(s.create_product(&owner, &sleeve)).starts_with("Velvet is not on your list of fabric values"));

    // The owner adds a detail and its values; a cashier cannot; names the app uses are taken.
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.add_detail_kind(&cashier, "Sleeve"), Err(StoreError::NeedsApproval(_))));
    assert_eq!(s.add_detail_kind(&owner, " Sleeve ").unwrap(), "Sleeve");
    assert!(invalid(s.add_detail_kind(&owner, "sleeve")).contains("already one of your details"));
    assert!(invalid(s.add_detail_kind(&owner, "Colour")).contains("already a detail every product has"));
    assert!(invalid(s.add_detail_kind(&owner, "Size/fit")).contains("letters, numbers"));
    assert!(invalid(s.add_detail_value(&owner, Detail::Other("Season".into()), "Summer")).contains("not one of your product details"));
    s.add_detail_value(&owner, Detail::Other("Sleeve".into()), "Elbow").unwrap();
    sleeve.attributes = vec![("sleeve".into(), "elbow".into())];
    let blouse = s.create_product(&owner, &sleeve).unwrap();
    assert_eq!(s.product_attributes(blouse).unwrap(), [("Sleeve".to_string(), "Elbow".to_string())]);
    let elbow = s.detail_values(Detail::Other("Sleeve".into())).unwrap();
    assert_eq!((elbow[0].name.as_str(), elbow[0].products), ("Elbow", 1));

    // Renaming a value changes it on every product; a detail in use stays.
    s.rename_detail(&owner, Detail::Other("Fabric".into()), "pure silk", "Pure Silk (Mysore)").unwrap();
    assert!(s.product_attributes(p).unwrap().contains(&("Fabric".to_string(), "Pure Silk (Mysore)".to_string())));
    assert!(invalid(s.remove_detail_kind(&owner, "Sleeve")).starts_with("Products use Sleeve"));
    s.add_detail_kind(&owner, "Season").unwrap();
    s.add_detail_value(&owner, Detail::Other("Season".into()), "Summer").unwrap();
    s.remove_detail_kind(&owner, "season").unwrap();
    assert_eq!(s.detail_kinds().unwrap(), ["Fabric", "Weave", "Blouse piece", "Sleeve"]);

    // Edit details changes the details, keeps one saved before, and takes off one left out.
    let e = ProductEdit {
        sub_item: String::new(),
        item: "Saree".into(),
        model: String::new(),
        brand: String::new(),
        section: "Sarees".into(),
        category: String::new(),
        hsn: "5007".into(),
        reorder_level: 0,
        attributes: vec![("Fabric".into(), "Cotton".into())],
    };
    edit_details(&mut s, &owner, p, &e).unwrap();
    assert_eq!(s.product_attributes(p).unwrap(), [("Fabric".to_string(), "Cotton".to_string())]);
}

#[test]
fn products_pick_from_the_lists_in_the_lists_spelling() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Model("Biba".into()), "Straight").unwrap();
    let p = product(&mut s, &owner, "kurti", "STRAIGHT", "  BIBA ", "womenswear", "kurtis");
    let saved = summary(&s, p);
    assert_eq!((saved.name.as_str(), saved.brand.as_str(), saved.section.as_str(), saved.category.as_str()), ("Biba Kurti STRAIGHT", "Biba", "Womenswear", "Kurtis"));
    // A value not on the list is refused, and nothing is saved.
    let before = s.products("").unwrap().len();
    let err = s.create_product(&owner, &input("Briefs", "", "Jockey", "Menswear", "", &["M"])).unwrap_err();
    assert!(matches!(&err, StoreError::Invalid(m) if m.starts_with("Jockey is not on your list of brands")), "{err}");
    assert_eq!(s.products("").unwrap().len(), before);
    // Empty is allowed for every detail but the item.
    product(&mut s, &owner, "Shorts", "", "", "", "");
    assert_eq!(s.products_without(Detail::Brand).unwrap(), 2);
    assert_eq!(s.products_without(Detail::Model(String::new())).unwrap(), 2);
}

#[test]
fn only_the_owner_adds_to_a_list_and_never_twice() {
    let (mut s, owner) = shop();
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.add_detail_value(&cashier, Detail::Brand, "Jockey"), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.add_detail_value(&cashier, Detail::Size, "5XL"), Err(StoreError::NeedsApproval(_))));
    assert_eq!(s.add_detail_value(&owner, Detail::Brand, "  Jockey  ").unwrap(), "Jockey");
    assert!(matches!(s.add_detail_value(&owner, Detail::Brand, "JOCKEY"), Err(StoreError::Invalid(m)) if m == "Jockey is already on your list of brands"));
    assert!(matches!(s.add_detail_value(&owner, Detail::Brand, " "), Err(StoreError::Invalid(_))));
    assert!(matches!(s.add_detail_value(&owner, Detail::Brand, &"x".repeat(61)), Err(StoreError::Invalid(_))));
    // A cashier allowed to add products can still pick it once it is there.
    s.set_allowances(&owner, cashier.id, retail_store::people::Allowances::SENIOR_STAFF).unwrap();
    s.create_product(&cashier, &input("Briefs", "", "jockey", "Menswear", "", &["M"])).unwrap();
    let jockey = s.detail_values(Detail::Brand).unwrap().into_iter().find(|v| v.name == "Jockey").unwrap();
    assert_eq!(jockey.products, 1);
}

#[test]
fn look_alikes_are_caught_before_adding() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Brand, "Jockey").unwrap();
    assert_eq!(s.look_alikes(Detail::Brand, "Jocky").unwrap(), ["Jockey"]);
    assert_eq!(s.look_alikes(Detail::Brand, "FabIndia ").unwrap(), ["Fab India"], "the same letters spaced differently");
    assert!(s.look_alikes(Detail::Brand, "Zara").unwrap().is_empty());
    assert!(s.look_alikes(Detail::Brand, "jockey").unwrap().is_empty(), "the same value is not a look-alike");
    assert_eq!(s.look_alikes(Detail::Item, "Vests").unwrap(), ["Vest"]);
    assert!(s.look_alikes(Detail::Size, "46").unwrap().is_empty(), "sizes a digit apart are different sizes");
    assert_eq!(s.listed_value(Detail::Brand, " JOCKEY").unwrap().as_deref(), Some("Jockey"));
    assert_eq!(s.listed_value(Detail::Brand, "Jocky").unwrap(), None);
}

#[test]
fn list_values_are_suggested_as_they_are_typed() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Brand, "Bombay Dyeing").unwrap();
    // Starting with it first, then a word starting with it, then the rest containing it.
    assert_eq!(names(&s.suggest_detail(Detail::Brand, "fab", 5).unwrap()), ["Fab India", "Fabindia"]);
    assert_eq!(names(&s.suggest_detail(Detail::Brand, " INDIA", 5).unwrap()), ["Fab India", "Fabindia"]);
    // One or two letters match only the start of a word; more products first; a value no
    // product uses yet is offered too.
    assert_eq!(names(&s.suggest_detail(Detail::Brand, "b", 5).unwrap()), ["Biba", "Bombay Dyeing"]);
    assert_eq!(s.suggest_detail(Detail::Brand, "b", 5).unwrap()[1].products, 0);
    assert_eq!(names(&s.suggest_detail(Detail::Section, "wear", 2).unwrap()), ["Menswear", "Womenswear"], "more products first");
    assert_eq!(names(&s.suggest_detail(Detail::Category, "kurt", 1).unwrap()), ["Kurtis"], "the limit is kept");
    s.add_detail_value(&owner, Detail::Item, "Full Sleeve Shirt").unwrap();
    assert_eq!(names(&s.suggest_detail(Detail::Item, "full", 5).unwrap()), ["Full Sleeve Shirt"]);
    // Nothing typed: the most used.
    assert_eq!(names(&s.suggest_detail(Detail::Brand, "", 2).unwrap()), ["Biba", "Fab India"]);
    assert!(s.suggest_detail(Detail::Brand, "zara", 5).unwrap().is_empty());
}

#[test]
fn edit_details_picks_from_the_lists_and_keeps_an_old_value() {
    let (mut s, owner) = shop();
    let tee = s.products("").unwrap().into_iter().find(|p| p.name == "T-Shirt").unwrap();
    let edit = |brand: &str, section: &str, category: &str| ProductEdit {
        sub_item: String::new(),
        item: "T-Shirt".into(),
        model: String::new(),
        brand: brand.into(),
        section: section.into(),
        category: category.into(),
        hsn: "6109".into(),
        reorder_level: 3,
        attributes: vec![],
    };
    edit_details(&mut s, &owner, tee.id, &edit("fab  india", "WOMENSWEAR", "")).unwrap();
    let after = summary(&s, tee.id);
    assert_eq!((after.name.as_str(), after.brand.as_str(), after.section.as_str(), after.reorder_level), ("Fab India T-Shirt", "Fab India", "Womenswear", 3));
    assert!(matches!(edit_details(&mut s, &owner, tee.id, &edit("Zara", "Womenswear", "")), Err(StoreError::Invalid(_))));
    assert_eq!(summary(&s, tee.id).brand, "Fab India", "nothing changed");
    // A value saved before the lists existed (not on them) can stay while other details change.
    s.conn().execute("UPDATE products SET category = 'Tees' WHERE id = ?1", [tee.id]).unwrap();
    edit_details(&mut s, &owner, tee.id, &edit("Fab India", "Menswear", "tees")).unwrap();
    assert_eq!(summary(&s, tee.id).category, "Tees");
    // Turning it into another product that is already there is refused.
    let linen = ProductEdit { sub_item: String::new(), item: "Shirt".into(), model: "Linen".into(), ..edit("Fab India", "Menswear", "") };
    assert!(invalid(edit_details(&mut s, &owner, tee.id, &linen)).starts_with("Fab India Shirt LINEN is already a product"));
    // A product saved before names were made from lists keeps its name until an item is picked.
    s.conn().execute("UPDATE products SET item = '', model = '', name = 'Round neck tee' WHERE id = ?1", [tee.id]).unwrap();
    let mut keep = edit("Fab India", "Menswear", "");
    keep.item = String::new();
    assert!(invalid(edit_details(&mut s, &owner, tee.id, &keep)).starts_with("Pick what it is"));
    assert_eq!(summary(&s, tee.id).name, "Round neck tee");
}

#[test]
fn the_owner_renames_a_value_on_the_list_and_every_product() {
    let (mut s, owner) = shop();
    // Saved before the lists matched spellings.
    s.conn().execute("UPDATE products SET brand = 'BIBA ' WHERE lower(model) = 'anarkali'", []).unwrap();
    let biba = s.detail_values(Detail::Brand).unwrap().into_iter().find(|v| v.key == "biba").unwrap();
    assert_eq!((biba.name.as_str(), biba.products, biba.other_spellings.clone()), ("Biba", 2, vec!["BIBA".to_string()]));

    assert_eq!(s.rename_detail(&owner, Detail::Brand, "biba", " Biba  Apparel ").unwrap(), 2);
    let brands = s.detail_values(Detail::Brand).unwrap();
    assert_eq!(names(&brands), ["Biba Apparel", "Fab India", "Fabindia"]);
    assert!(brands[0].other_spellings.is_empty() && brands[0].products == 2);
    assert!(s.listed_value(Detail::Brand, "Biba").unwrap().is_none(), "the old name is off the list");
    assert!(s.products("").unwrap().iter().any(|p| p.name == "Biba Apparel Kurti ANARKALI"), "the name follows");

    // Typed in capitals, a value is still written in proper case; a value no product uses can
    // be renamed.
    assert_eq!(s.rename_detail(&owner, Detail::Section, "menswear", "MENSWEAR").unwrap(), 3);
    assert!(s.listed_value(Detail::Section, "menswear").unwrap().as_deref() == Some("Menswear"));
    s.add_detail_value(&owner, Detail::Category, "Dupatas").unwrap();
    assert_eq!(s.rename_detail(&owner, Detail::Category, "dupatas", "Dupattas").unwrap(), 0);
    assert!(s.listed_value(Detail::Category, "dupattas").unwrap().is_some());
    // A colour renamed on every size and colour that has it.
    assert_eq!(s.rename_detail(&owner, Detail::Colour, "teal", "Teal blue").unwrap(), 5);
    assert!(s.search_variants("teal blue", 10).unwrap().len() == 5);
}

#[test]
fn renaming_to_another_value_merges_the_two_in_its_spelling() {
    let (mut s, owner) = shop();
    assert_eq!(s.rename_detail(&owner, Detail::Brand, "fab india", "FABINDIA").unwrap(), 1);
    let brands = s.detail_values(Detail::Brand).unwrap();
    assert_eq!(names(&brands), ["Biba", "Fabindia"]);
    assert_eq!(brands[1].products, 2);
    assert_eq!(s.products("").unwrap().iter().filter(|p| p.brand == "Fabindia").count(), 2);
}

#[test]
fn only_unused_values_are_removed_and_only_by_the_owner() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Brand, "Jocky").unwrap();
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.remove_detail_value(&cashier, Detail::Brand, "jocky"), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.remove_detail_value(&owner, Detail::Brand, "biba"), Err(StoreError::Invalid(m)) if m.starts_with("2 products use Biba")));
    assert!(matches!(s.remove_detail_value(&owner, Detail::Size, "m"), Err(StoreError::Invalid(m)) if m.starts_with("5 products use M")));
    s.remove_detail_value(&owner, Detail::Brand, "jocky").unwrap();
    s.remove_detail_value(&owner, Detail::Item, "pant").unwrap();
    assert!(s.listed_value(Detail::Item, "Pant").unwrap().is_none());
    assert_eq!(names(&s.detail_values(Detail::Brand).unwrap()), ["Biba", "Fab India", "Fabindia"]);
    assert!(matches!(s.rename_detail(&cashier, Detail::Brand, "biba", "Biba Apparel"), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.rename_detail(&owner, Detail::Brand, "biba", "   "), Err(StoreError::Invalid(_))));
    assert!(matches!(s.rename_detail(&owner, Detail::Brand, "zara", "Zara"), Err(StoreError::Invalid(_))));
    assert!(s.books_balance().unwrap());
}

#[test]
fn the_spreadsheet_adds_nothing_new_until_the_owner_agrees() {
    let (mut s, owner) = shop();
    s.add_detail_kind(&owner, "Fabric").unwrap();
    s.add_detail_value(&owner, Detail::Other("Fabric".into()), "Cotton").unwrap();
    // Section and category are not used any more: a file with them is told so.
    let old = "brand,item,section,category,price\nBiba,Kurti,Womenswear,Kurtis,949\n";
    let r = s.import_products_csv(&owner, old, true).unwrap();
    assert_eq!(r.errors.len(), 2);
    assert!(r.errors[0].starts_with("Column 'section' is not used any more"), "{:?}", r.errors);
    let csv = "brand,item,model,type,hsn,size,colour,fabric,price\n\
               BIBA,kurti,COTTON,garment,620444,L,Teal,Cotton,949\n\
               biba,Pant,Palazzo,garment,620462,M,Black,,799\n\
               Jockey,Briefs,Classic,garment,610711,M,Black,cotton,299\n";
    // New values stop the import and are listed; nothing is added or imported.
    let r = s.import_products_csv(&owner, csv, false).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.to_add, ["Biba model or design Palazzo", "brand Jockey", "Jockey model or design Classic"]);
    assert_eq!((r.products_created, r.variants_created), (0, 0));
    assert!(s.listed_value(Detail::Brand, "Jockey").unwrap().is_none() && s.products("palazzo").unwrap().is_empty());

    // The owner agrees: they are added, then the rows are imported.
    let r = s.import_products_csv(&owner, csv, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!((r.products_created, r.variants_created), (2, 3), "the L kurti joins the Biba Kurti Cotton");
    assert_eq!(r.new_values, ["Biba model or design Palazzo", "brand Jockey", "Jockey model or design Classic"]);
    // The new model went on Biba's list only.
    assert!(s.listed_value(Detail::Model("Biba".into()), "palazzo").unwrap().is_some() && s.listed_value(Detail::Model("Jockey".into()), "palazzo").unwrap().is_none());
    let kurti = s.products("biba kurti cotton").unwrap();
    assert_eq!((kurti.len(), kurti[0].variant_count), (1, 2));
    let palazzo = s.products("palazzo").unwrap().remove(0);
    assert_eq!((palazzo.name.as_str(), palazzo.section.as_str()), ("Biba Pant PALAZZO", ""));
    let briefs = s.products("jockey briefs").unwrap().remove(0);
    assert_eq!(s.product_attributes(briefs.id).unwrap(), [("Fabric".to_string(), "Cotton".to_string())]);

    // Look-alikes and columns the app would not read are errors, and nothing is added.
    let typo = "item,brand,model,price\nVest,Jocky,8820,199\nTrunks,Zara,T1,299\n";
    let r = s.import_products_csv(&owner, typo, true).unwrap();
    assert_eq!(r.errors, ["Row 2: brand 'Jocky' looks like Jockey. Use Jockey, or add Jocky in Products → Lists first"]);
    assert!(s.listed_value(Detail::Brand, "Zara").unwrap().is_none(), "nothing added when a row is wrong");
    let r = s.import_products_csv(&owner, "item,price,fabrik\nVest,199,Cotton\n", true).unwrap();
    assert_eq!(r.errors, ["Column 'fabrik' is not one of the template's columns or your product details"]);
    let r = s.import_products_csv(&owner, "name,price\nCotton Kurti,199\n", true).unwrap();
    assert!(r.errors[0].contains("'item' and 'price'"), "{:?}", r.errors);
    assert!(s.products("vest").unwrap().is_empty());
    // The template itself imports once its new values are agreed to.
    let r = s.import_products_csv(&owner, retail_store::import::TEMPLATE, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.products_created, 4, "Jockey Vest, Raymond Formal Shirt, the saree, and the dress material");
    assert!(r.new_values.iter().any(|v| v == "Shirt sub-item Formal"), "{:?}", r.new_values);
    // The rows' "sold as" set the new items: the saree is sold one piece per colour.
    assert_eq!(s.item_setting("Saree").unwrap().sold_as, retail_store::items::SoldAs::Pieces);
    assert_eq!(s.item_setting("Dress material").unwrap().sold_as, retail_store::items::SoldAs::Metres);
}

#[test]
fn add_product_fills_in_from_the_last_product_brand_or_item() {
    let (mut s, owner) = shop();
    assert_eq!(s.last_product(Some("jockey")).unwrap(), None);
    s.add_detail_value(&owner, Detail::Brand, "Jockey").unwrap();
    s.add_detail_value(&owner, Detail::Category, "Innerwear").unwrap();
    s.create_product(&owner, &input("Briefs", "", "Jockey", "Menswear", "Innerwear", &["S", "M", "L", "XL"])).unwrap();
    s.add_detail_value(&owner, Detail::Model("Biba".into()), "Straight").unwrap();
    product(&mut s, &owner, "Kurti", "Straight", "Biba", "Womenswear", "Kurtis");
    let last = s.last_product(None).unwrap().unwrap();
    assert_eq!((last.name.as_str(), last.item.as_str(), last.model.as_str(), last.brand.as_str()), ("Biba Kurti STRAIGHT", "Kurti", "STRAIGHT", "Biba"));
    let jockey = s.last_product(Some(" JOCKEY")).unwrap().unwrap();
    assert_eq!((jockey.item.as_str(), jockey.section.as_str(), jockey.category.as_str(), jockey.hsn.as_str(), jockey.reorder_level), ("Briefs", "Menswear", "Innerwear", "620444", 2));
    assert_eq!(jockey.sizes, ["S", "M", "L", "XL"]);
    let briefs = s.last_product_with(Detail::Item, "BRIEFS").unwrap().unwrap();
    assert_eq!(briefs.brand, "Jockey");
    assert!(s.last_product_with(Detail::Item, "Socks").unwrap().is_none());
}

/// Models belong to a brand (PRD §7.1); every other list is shared by all brands.
#[test]
fn models_belong_to_their_brand_and_the_other_lists_are_shared() {
    let (mut s, owner) = shop();
    for b in ["Jockey", "Rupa"] {
        s.add_detail_value(&owner, Detail::Brand, b).unwrap();
    }
    let jockey = || Detail::Model("Jockey".into());
    let rupa = || Detail::Model("rupa".into());
    s.add_detail_value(&owner, jockey(), "8820").unwrap();
    // Jockey's model is not Rupa's: it is not offered for Rupa, and a Rupa product cannot have it.
    assert_eq!(names(&s.suggest_detail(jockey(), "88", 5).unwrap()), ["8820"]);
    assert!(s.suggest_detail(rupa(), "88", 5).unwrap().is_empty());
    assert!(s.listed_value(rupa(), "8820").unwrap().is_none());
    let err = invalid(s.create_product(&owner, &input("Vest", "8820", "Rupa", "", "", &["M"])));
    assert!(err.starts_with("8820 is not on your list of Rupa models and designs"), "{err}");
    // Rupa can have its own 8820; the two are separate values on separate lists.
    s.add_detail_value(&owner, rupa(), "8820").unwrap();
    let jv = s.create_product(&owner, &input("Vest", "8820", "Jockey", "", "", &["M"])).unwrap();
    let rv = s.create_product(&owner, &input("Vest", "8820", "Rupa", "", "", &["M"])).unwrap();
    assert_eq!((summary(&s, jv).name, summary(&s, rv).name), ("Jockey Vest 8820".to_string(), "Rupa Vest 8820".to_string()));
    assert_eq!(s.detail_values(jockey()).unwrap()[0].products, 1);
    // A model with no brand is on the list without a brand only.
    s.add_detail_value(&owner, Detail::Model(String::new()), "Kasavu").unwrap();
    s.add_detail_value(&owner, Detail::Item, "Mundu").unwrap();
    assert!(invalid(s.create_product(&owner, &input("Mundu", "Kasavu", "Jockey", "", "", &["M"]))).contains("Jockey models and designs"));
    s.create_product(&owner, &input("Mundu", "Kasavu", "", "", "", &["M"])).unwrap();

    // Renaming Jockey's 8820 leaves Rupa's alone.
    s.rename_detail(&owner, jockey(), "8820", "8820 Classic").unwrap();
    assert_eq!((summary(&s, jv).name, summary(&s, rv).name), ("Jockey Vest 8820 CLASSIC".to_string(), "Rupa Vest 8820".to_string()));
    assert_eq!(names(&s.detail_values(rupa()).unwrap()), ["8820"]);

    // Item, size, and colour are one list for every brand.
    assert_eq!(summary(&s, jv).item, summary(&s, rv).item);
    assert!(s.listed_value(Detail::Item, "vest").unwrap().is_some() && s.listed_value(Detail::Size, "M").unwrap().is_some());

    // Moving a product to another brand: its model must be on the new brand's list.
    let edit = |brand: &str, model: &str| ProductEdit { sub_item: String::new(), item: "Vest".into(), model: model.into(), brand: brand.into(), section: String::new(), category: String::new(), hsn: "620444".into(), reorder_level: 2, attributes: vec![] };
    let err = invalid(edit_details(&mut s, &owner, jv, &edit("Rupa", "8820 Classic")));
    assert!(err.starts_with("8820 Classic is not on your list of Rupa models and designs"), "{err}");
    s.add_detail_value(&owner, rupa(), "9001").unwrap();
    edit_details(&mut s, &owner, jv, &edit("Rupa", "9001")).unwrap();
    assert_eq!(summary(&s, jv).name, "Rupa Vest 9001");

    // Renaming a brand takes its models with it; merging two brands joins their models.
    s.rename_detail(&owner, Detail::Brand, "rupa", "Rupa Frontline").unwrap();
    assert_eq!(names(&s.detail_values(Detail::Model("Rupa Frontline".into())).unwrap()), ["8820", "9001"]);
    assert!(s.detail_values(rupa()).unwrap().is_empty());
    s.add_detail_value(&owner, jockey(), "9001").unwrap();
    s.rename_detail(&owner, Detail::Brand, "rupa frontline", "Jockey").unwrap();
    assert_eq!(names(&s.detail_values(jockey()).unwrap()), ["8820", "8820 CLASSIC", "9001"]);
    assert_eq!(summary(&s, jv).name, "Jockey Vest 9001");

    // A brand no product uses goes with its models.
    s.add_detail_value(&owner, Detail::Brand, "Lux").unwrap();
    s.add_detail_value(&owner, Detail::Model("Lux".into()), "Cozi").unwrap();
    s.remove_detail_value(&owner, Detail::Brand, "lux").unwrap();
    assert!(s.detail_values(Detail::Model("Lux".into())).unwrap().is_empty());
}

/// The item decides how it is sold (PRD §7.1a): a product takes its kind and unit from its
/// item's setting, whatever was asked; only the owner sets it, and it follows a rename.
#[test]
fn the_item_decides_how_it_is_sold() {
    use retail_store::items::SoldAs;
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Item, "Saree").unwrap();
    s.add_detail_value(&owner, Detail::Item, "Fabric").unwrap();
    assert!(!s.item_setting("Saree").unwrap().set, "a new item is not set yet");
    s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    assert!(s.set_item_setting(&ravi, "Saree", SoldAs::Pieces, "5007").is_err(), "owner only");
    assert!(invalid(s.set_item_setting(&owner, "Saree", SoldAs::Pieces, "50")).contains("4 to 8 digits"));
    assert!(s.set_item_setting(&owner, "Dhoti", SoldAs::Sizes, "").is_err(), "an item on the list");
    s.set_item_setting(&owner, "saree ", SoldAs::Pieces, "5007").unwrap();
    s.set_item_setting(&owner, "Fabric", SoldAs::Metres, "5208").unwrap();
    let saree = s.item_setting("SAREE").unwrap();
    assert_eq!((saree.sold_as, saree.hsn.as_str(), saree.set), (SoldAs::Pieces, "5007", true));

    // Asked as a garment, made as the item says.
    let mut silk = input("Saree", "", "", "", "", &[""]);
    silk.variants[0].color = "Teal".into();
    let pid = s.create_product(&owner, &silk).unwrap();
    assert_eq!(summary(&s, pid).kind, ProductKind::Saree);
    let cloth = s.create_product(&owner, &input("Fabric", "", "", "", "", &[""])).unwrap();
    assert_eq!(s.product_variants(cloth).unwrap()[0].unit, "MTR", "fabric is counted in metres");

    // Renamed, the item keeps its setting; merged into another, that one's stays.
    let key = s.detail_values(Detail::Item).unwrap().into_iter().find(|v| v.name == "Saree").unwrap().key;
    s.rename_detail(&owner, Detail::Item, &key, "Sari").unwrap();
    assert_eq!(s.item_setting("Sari").unwrap().sold_as, SoldAs::Pieces);
    assert!(!s.item_setting("Saree").unwrap().set);
}

/// Sub-items belong to their item (PRD §7.1a), like a brand's models: each item has its own
/// list, the product's name puts the sub-item before the item, and renaming or removing the
/// item takes its sub-items with it.
#[test]
fn sub_items_belong_to_their_item() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::SubItem("Shirt".into()), "Formal").unwrap();
    s.add_detail_value(&owner, Detail::SubItem("Shirt".into()), "Casual").unwrap();
    s.add_detail_value(&owner, Detail::SubItem("Pant".into()), "Formal").unwrap();
    assert_eq!(names(&s.detail_values(Detail::SubItem("shirt".into())).unwrap()), ["Casual", "Formal"]);
    assert_eq!(names(&s.detail_values(Detail::SubItem("Pant".into())).unwrap()), ["Formal"]);

    let mut formal = input("Shirt", "", "", "", "", &["M"]);
    formal.sub_item = "formal".into();
    let pid = s.create_product(&owner, &formal).unwrap();
    assert_eq!(summary(&s, pid).name, "Formal Shirt", "the sub-item comes before the item, as the list spells it");
    assert_eq!(summary(&s, pid).sub_item, "Formal");
    let mut casual_pant = input("Pant", "", "", "", "", &["M"]);
    casual_pant.sub_item = "Casual".into();
    assert!(invalid(s.create_product(&owner, &casual_pant)).contains("Pant sub-items"), "Casual is Shirt's, not Pant's");
    // Another sub-item of the same item is another product.
    let mut casual = input("Shirt", "", "", "", "", &["M"]);
    casual.sub_item = "Casual".into();
    s.create_product(&owner, &casual).unwrap();
    let plain = s.create_product(&owner, &input("Shirt", "", "", "", "", &["M"])).unwrap();
    assert_eq!(summary(&s, plain).name, "Shirt");

    // Edit details: the sub-item must be the item's; changing the item drops one that is not.
    let edit = |sub: &str, item: &str| ProductEdit { item: item.into(), sub_item: sub.into(), hsn: "620444".into(), ..Default::default() };
    assert!(edit_details(&mut s, &owner, plain, &edit("Formal", "Pant")).is_ok(), "Pant has Formal too");
    assert_eq!(summary(&s, plain).name, "Formal Pant");

    // Renaming the item takes its sub-items and renames its products.
    let key = s.detail_values(Detail::Item).unwrap().into_iter().find(|v| v.name == "Shirt").unwrap().key;
    s.rename_detail(&owner, Detail::Item, &key, "Shirts").unwrap();
    assert_eq!(names(&s.detail_values(Detail::SubItem("Shirts".into())).unwrap()), ["Casual", "Formal"]);
    assert!(s.detail_values(Detail::SubItem("Shirt".into())).unwrap().is_empty());
    assert_eq!(summary(&s, pid).name, "Formal Shirts");
    // Renaming a sub-item renames only that item's products.
    let formal_key = "formal".to_string();
    s.rename_detail(&owner, Detail::SubItem("Shirts".into()), &formal_key, "Office").unwrap();
    assert_eq!(summary(&s, pid).name, "Office Shirts");
    assert_eq!(summary(&s, plain).name, "Formal Pant", "Pant's Formal is its own");
    // An item no product uses goes with its sub-items.
    s.add_detail_value(&owner, Detail::SubItem("Vest".into()), "Sleeveless").unwrap();
    let vest = s.detail_values(Detail::Item).unwrap().into_iter().find(|v| v.name == "Vest").unwrap().key;
    s.remove_detail_value(&owner, Detail::Item, &vest).unwrap();
    assert!(s.detail_values(Detail::SubItem("Vest".into())).unwrap().is_empty());
}

/// The upgrade gives each item products already use the way most of them are sold.
#[test]
fn the_upgrade_sets_each_item_from_its_products() {
    use retail_store::items::SoldAs;
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Item, "Saree").unwrap();
    let mut a = input("Saree", "", "", "", "", &[""]);
    a.kind = ProductKind::Saree;
    a.hsn = "5007".into();
    s.create_product(&owner, &a).unwrap();
    // The upgrade's own step, run again on purpose: items set already stay as they are.
    s.conn().execute("DELETE FROM item_settings", []).unwrap();
    s.conn().execute("UPDATE products SET kind = 'saree'", []).unwrap();
    retail_store::db::reseed_item_settings_for_tests(s.conn()).unwrap();
    let set = s.item_setting("Saree").unwrap();
    assert_eq!((set.sold_as, set.hsn.as_str(), set.set), (SoldAs::Pieces, "5007", true));
}

/// Edit product saves as one change (the user, 2026-11-24): details, each size's price, a
/// barcode added to a size (its old code still scans), and new sizes; anything wrong saves
/// nothing.
#[test]
fn edit_product_saves_details_prices_barcodes_and_new_sizes_together() {
    use retail_store::catalog::SizeEdit;
    let (mut s, owner) = shop();
    let pid = s.create_product(&owner, &input("Shirt", "", "", "", "", &["M", "L"])).unwrap();
    let vs = s.product_variants(pid).unwrap();
    let (m, l) = (&vs[0], &vs[1]);
    let old_code = m.barcode.clone();
    let edit = ProductEdit { item: "Shirt".into(), hsn: "620520".into(), reorder_level: 4, ..Default::default() };
    let sizes = vec![
        SizeEdit { variant_id: m.variant_id, mrp: Paise::from_rupees(1_199), price: Paise::from_rupees(999), barcode: "8901234567890".into() },
        SizeEdit { variant_id: l.variant_id, mrp: Paise::ZERO, price: l.price, barcode: String::new() },
    ];
    let xl = VariantInput { size: "XL".into(), color: "Teal".into(), price: Paise::from_rupees(1_049), ..Default::default() };
    assert_eq!(s.save_product_edit(&owner, pid, &edit, &sizes, &[xl.clone()], &[]).unwrap(), 1);
    let after = s.product_variants(pid).unwrap();
    assert_eq!(after.len(), 3);
    assert_eq!((after[0].price, after[0].mrp), (Paise::from_rupees(999), Paise::from_rupees(1_199)));
    assert_eq!(s.find_by_code("8901234567890").unwrap().map(|v| v.variant_id), Some(m.variant_id), "the barcode added scans");
    assert_eq!(s.find_by_code(&old_code).unwrap().map(|v| v.variant_id), Some(m.variant_id), "and so does the old one");
    assert_eq!(summary(&s, pid).hsn, "620520");

    // A price above the MRP, or another product's barcode, saves nothing at all.
    let other = s.create_product(&owner, &input("Vest", "", "", "", "", &["85"])).unwrap();
    let taken = s.product_variants(other).unwrap()[0].barcode.clone();
    let bad = vec![SizeEdit { variant_id: m.variant_id, mrp: Paise::from_rupees(1_199), price: Paise::from_rupees(899), barcode: taken }];
    let edit2 = ProductEdit { item: "Shirt".into(), hsn: "620599".into(), ..Default::default() };
    assert!(invalid(s.save_product_edit(&owner, pid, &edit2, &bad, &[], &[])).contains("already belongs to another item"));
    assert_eq!(summary(&s, pid).hsn, "620520", "the HSN was not changed either");
    assert_eq!(s.product_variants(pid).unwrap()[0].price, Paise::from_rupees(999));
    let dear = vec![SizeEdit { variant_id: m.variant_id, mrp: Paise::from_rupees(500), price: Paise::from_rupees(999), barcode: String::new() }];
    assert!(invalid(s.save_product_edit(&owner, pid, &edit, &dear, &[], &[])).contains("more than the MRP"));
    // Another product's size is not this product's to change.
    let theirs = vec![SizeEdit { variant_id: s.product_variants(other).unwrap()[0].variant_id, mrp: Paise::ZERO, price: Paise::from_rupees(1), barcode: String::new() }];
    assert!(s.save_product_edit(&owner, pid, &edit, &theirs, &[], &[]).is_err());
}

/// The shop's own words for the boxes (PRD §7.1a): renamed once, every sentence and Group by
/// name follows; owner only; empty goes back to the usual name.
#[test]
fn the_shop_names_the_boxes_in_its_own_words() {
    use retail_store::cuts::ItemCut;
    use retail_store::names::BoxNames;
    let (mut s, owner) = shop();
    assert_eq!(s.box_names(), BoxNames::default());
    s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    let words = BoxNames { brand: "Company".into(), item: "Category".into(), sub_item: "Type".into(), model: "Design".into() };
    assert!(s.set_box_names(&ravi, &words).is_err(), "owner only");
    assert!(invalid(s.set_box_names(&owner, &BoxNames { item: "Company".into(), ..words.clone() })).contains("two boxes"));
    assert!(invalid(s.set_box_names(&owner, &BoxNames { model: "D".into(), ..words.clone() })).contains("2 to 25"));
    s.set_box_names(&owner, &words).unwrap();
    assert_eq!((Detail::Brand.label(), Detail::Item.plural(), Detail::SubItem(String::new()).noun(), Detail::Model("Biba".into()).plural()), ("Company".into(), "categories".into(), "type".into(), "Biba designs".into()));
    assert_eq!((ItemCut::Brand.label(), ItemCut::Name.label(), ItemCut::Model.plural()), ("Company".into(), "Category".into(), "designs".into()));
    // Messages say it too.
    assert!(invalid(s.create_product(&owner, &input("Dhoti", "", "", "", "", &["M"]))).contains("your list of categories"));
    // Kept with the data: opened again, the words are there.
    let path = std::env::temp_dir().join(format!("lr-names-{}.sqlite3", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let mut f = Store::open(&path).unwrap();
        let o = f.create_company(&CompanySetup { name: "F".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        f.set_box_names(&o, &BoxNames { brand: "Company".into(), ..BoxNames::default() }).unwrap();
    }
    s.set_box_names(&owner, &BoxNames::default()).unwrap();
    assert_eq!(Detail::Brand.label(), "Brand", "empty or usual goes back to Brand");
    let again = Store::open(&path).unwrap();
    assert_eq!(again.box_names().brand, "Company");
    drop(again);
    let _ = std::fs::remove_file(&path);
}

/// What was added by mistake can go (the user, 2026-11-24): a size nothing used comes off on
/// Edit, and a product nothing used is deleted; anything with stock or bills stays.
#[test]
fn unused_sizes_and_products_can_go_and_used_ones_stay() {
    use retail_store::catalog::SizeEdit;
    let (mut s, owner) = shop();
    // A shirt saved first without a size, then given L and XL: the empty one comes off.
    let pid = s.create_product(&owner, &input("Shirt", "", "", "", "", &[""])).unwrap();
    let blank = s.product_variants(pid).unwrap()[0].clone();
    assert!(s.size_can_go(blank.variant_id).unwrap());
    let edit = ProductEdit { item: "Shirt".into(), hsn: "620520".into(), ..Default::default() };
    let l = VariantInput { size: "l".into(), color: "Teal".into(), price: Paise::from_rupees(799), ..Default::default() };
    let xl = VariantInput { size: "XL".into(), color: "Teal".into(), price: Paise::from_rupees(799), ..Default::default() };
    s.save_product_edit(&owner, pid, &edit, &[], &[l, xl], &[blank.variant_id]).unwrap();
    let sizes: Vec<String> = s.product_variants(pid).unwrap().into_iter().map(|v| v.size).collect();
    assert_eq!(sizes, ["L", "XL"], "the size with none is gone, and l is written L");

    // A size with opening stock stays: its history is in the books.
    let l = s.product_variants(pid).unwrap()[0].clone();
    s.post_opening_stock(&owner, l.variant_id, retail_domain::Qty(10_000), Paise::from_rupees(400)).unwrap();
    assert!(!s.size_can_go(l.variant_id).unwrap());
    assert!(invalid(s.save_product_edit(&owner, pid, &edit, &[], &[], &[l.variant_id])).contains("stays"));
    assert!(!s.product_can_go(pid).unwrap());
    assert!(invalid(s.delete_product(&owner, pid)).contains("Stop selling it instead"));
    let _ = SizeEdit::default();

    // A product nothing used is deleted, by the owner only.
    let vest = s.create_product(&owner, &input("Vest", "", "", "", "", &["85", "90"])).unwrap();
    s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    assert!(s.delete_product(&ravi, vest).is_err());
    assert_eq!(s.delete_product(&owner, vest).unwrap(), "Vest");
    assert!(s.products("vest").unwrap().is_empty());
    assert!(s.activity(5).unwrap().iter().any(|a| a.2 == "product.delete"));
}

/// The item and sub-item tree stays right through merges and edits (the user, 2026-11-26,
/// asked to check it): merging two items joins their sub-item lists (one where both had it);
/// a product moved to another item keeps a sub-item only if that item has it too; a sub-item
/// used by a product cannot come off its list; each product's sub-item is always on its
/// item's own list.
#[test]
fn the_item_tree_holds_through_merges_and_edits() {
    let (mut s, owner) = shop();
    // The shop has T-Shirt and Shirt already.
    s.add_detail_value(&owner, Detail::Item, "Tee").unwrap();
    for (item, sub) in [("T-Shirt", "Polo"), ("T-Shirt", "Round Neck"), ("Tee", "Polo"), ("Tee", "V Neck"), ("Shirt", "Formal")] {
        s.add_detail_value(&owner, Detail::SubItem(item.into()), sub).unwrap();
    }
    let with = |item: &str, sub: &str, size: &str| {
        let mut p = input(item, "", "", "", "", &[size]);
        p.sub_item = sub.into();
        p
    };
    let polo = s.create_product(&owner, &with("T-Shirt", "Polo", "M")).unwrap();
    let vneck = s.create_product(&owner, &with("Tee", "V Neck", "M")).unwrap();
    let tee_polo = s.create_product(&owner, &with("Tee", "polo", "L")).unwrap();
    assert_eq!(summary(&s, tee_polo).name, "Polo Tee");

    // A sub-item a product uses stays on its list.
    let key = |s: &Store, d: Detail, name: &str| {
        let all = s.detail_values(d).unwrap();
        let names: Vec<String> = all.iter().map(|v| v.name.clone()).collect();
        all.into_iter().find(|v| v.name == name).unwrap_or_else(|| panic!("{name} not in {names:?}")).key
    };
    let k = key(&s, Detail::SubItem("T-Shirt".into()), "Polo");
    assert!(invalid(s.remove_detail_value(&owner, Detail::SubItem("T-Shirt".into()), &k)).contains("uses Polo"));
    // One no product uses comes off, from that item's list only.
    let k = key(&s, Detail::SubItem("T-Shirt".into()), "Round Neck");
    s.remove_detail_value(&owner, Detail::SubItem("T-Shirt".into()), &k).unwrap();
    assert_eq!(names(&s.detail_values(Detail::SubItem("T-Shirt".into())).unwrap()), ["Polo"]);

    // Merging Tee into T-Shirt: one Polo, V neck joins; every product moves, named again.
    let tee = key(&s, Detail::Item, "Tee");
    s.rename_detail(&owner, Detail::Item, &tee, "t-shirt").unwrap();
    assert_eq!(names(&s.detail_values(Detail::SubItem("T-Shirt".into())).unwrap()), ["Polo", "V Neck"]);
    assert!(s.detail_values(Detail::SubItem("Tee".into())).unwrap().is_empty(), "Tee's list is gone, not left behind");
    assert!(!names(&s.detail_values(Detail::Item).unwrap()).contains(&"Tee"));
    assert_eq!(summary(&s, vneck).name, "V Neck T-Shirt", "spelled as the list has it");
    assert_eq!((summary(&s, vneck).item, summary(&s, vneck).sub_item), ("T-Shirt".to_string(), "V Neck".to_string()));
    assert_eq!(summary(&s, tee_polo).name, "Polo T-Shirt");

    // Editing a product to another item: a sub-item that item does not have is refused.
    let edit = |item: &str, sub: &str| ProductEdit { item: item.into(), sub_item: sub.into(), hsn: "610910".into(), ..Default::default() };
    assert!(invalid(edit_details(&mut s, &owner, vneck, &edit("Shirt", "V Neck"))).contains("Shirt sub-items"));
    assert_eq!(summary(&s, vneck).item, "T-Shirt", "nothing changed");
    edit_details(&mut s, &owner, vneck, &edit("Shirt", "Formal")).unwrap();
    assert_eq!(summary(&s, vneck).name, "Formal Shirt");

    // Every product's sub-item is on its item's own list.
    for p in s.products("").unwrap() {
        if !p.sub_item.is_empty() {
            assert!(names(&s.detail_values(Detail::SubItem(p.item.clone())).unwrap()).contains(&p.sub_item.as_str()), "{} has {} not on {}'s list", p.name, p.sub_item, p.item);
        }
    }
    let _ = polo;
    // A sub-item needs its item on the list first.
    assert!(invalid(s.add_detail_value(&owner, Detail::SubItem("Lungi".into()), "Checked")).contains("Pick the item first"));
}

#[test]
fn search_finds_any_words_in_any_order_and_every_size() {
    let (mut s, owner) = shop();
    s.add_detail_value(&owner, Detail::Item, "Jeans").unwrap();
    s.add_detail_value(&owner, Detail::Brand, "Denimo").unwrap();
    s.add_detail_value(&owner, Detail::Model("Denimo".into()), "35000").unwrap();
    let sizes = ["28", "30", "32", "34", "36", "38", "40", "42", "44"];
    for z in sizes {
        s.add_detail_value(&owner, Detail::Size, z).unwrap();
    }
    s.add_detail_kind(&owner, "Fit").unwrap();
    s.add_detail_value(&owner, Detail::Other("Fit".into()), "Slim").unwrap();
    let mut jeans = input("Jeans", "35000", "Denimo", "Menswear", "", &[]);
    jeans.attributes = vec![("Fit".into(), "Slim".into())];
    jeans.variants = sizes
        .iter()
        .flat_map(|z| ["Teal", "White", "Black"].map(|c| VariantInput { size: (*z).into(), color: c.into(), price: Paise::from_rupees(1_999), ..Default::default() }))
        .collect();
    s.create_product(&owner, &jeans).unwrap();

    // Every size and colour, more than the twenty the vendor bill showed before, in size order.
    let all = s.search_variants("denimo", 300).unwrap();
    assert_eq!(all.len(), 27);
    assert_eq!((all[0].size.as_str(), all[26].size.as_str()), ("28", "44"));

    // Any words in any order: brand, item, model or part of it, section, size, colour, and
    // the owner's own details.
    for q in ["denimo 40", "40 jeans", "jeans 35000 40", "MENSWEAR 40 jeans", "slim 40", "500 40"] {
        let found = s.search_variants(q, 300).unwrap();
        assert_eq!(found.len(), 3, "{q}");
        assert!(found.iter().all(|v| v.size == "40"), "{q}");
    }
    assert_eq!(s.search_variants("white 40 denimo", 300).unwrap().len(), 1);

    // A word of one or two letters or digits is the start of a word: "a" finds Anarkali,
    // not every Biba (whose name ends in a); "4" finds 40 and 42 and 44, not 34.
    let a = s.search_variants("biba a", 300).unwrap();
    assert_eq!(a.iter().map(|v| v.product_name.to_lowercase()).collect::<Vec<_>>(), ["biba kurti anarkali"]);
    assert_eq!(s.search_variants("denimo teal 4", 300).unwrap().len(), 3);
    // Words are kept whole: a T-shirt is not every shirt with a word starting with t.
    assert_eq!(s.search_variants("t-shirt", 300).unwrap().len(), 1);
    assert!(s.search_variants("100%", 300).unwrap().is_empty(), "% is a letter typed, not 'anything'");
}
