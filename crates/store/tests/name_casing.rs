//! Names written one way, however they are typed (the user, 2026-11-26): vendors in capitals,
//! brands, items and people in proper case; models, sizes, and colours in capitals (the user's
//! dad, 2026-11-29); a vendor's name and details can be edited later.

use retail_store::Store;
use retail_store::details::Detail;
use retail_store::parties::VendorInput;
use retail_store::setup::CompanySetup;

#[test]
fn names_are_written_one_way_and_vendors_can_be_edited() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "arjun rao".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    assert_eq!(owner.name, "Arjun Rao");

    let v = s.save_vendor(&owner, None, &VendorInput { name: "alpha  enterprises".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    assert_eq!(s.vendor(v).unwrap().name, "ALPHA ENTERPRISES");
    // Edited later: name, phone, notes; the vendor stays the same one.
    let mut edit = VendorInput { name: "alpha traders".into(), phone: "9900011122".into(), state_code: "29".into(), notes: "Jockey".into(), ..Default::default() };
    edit.payment_terms_days = 30;
    assert_eq!(s.save_vendor(&owner, Some(v), &edit).unwrap(), v);
    let after = s.vendor(v).unwrap();
    assert_eq!((after.name.as_str(), after.phone.as_str(), after.payment_terms_days), ("ALPHA TRADERS", "9900011122", 30));
    assert_eq!(s.vendors("").unwrap().len(), 1);

    assert_eq!(s.add_detail_value(&owner, Detail::Brand, "allen solly").unwrap(), "Allen Solly");
    assert_eq!(s.add_detail_value(&owner, Detail::Brand, "VIP").unwrap(), "VIP");
    assert_eq!(s.add_detail_value(&owner, Detail::Item, "TRUNK UNDERWEAR").unwrap(), "Trunk Underwear");
    assert_eq!(s.add_detail_value(&owner, Detail::Model("Jockey".into()), "ic28").unwrap(), "IC28");
    assert_eq!(s.add_detail_value(&owner, Detail::Model("Jockey".into()), "rn underwear 8820").unwrap(), "RN UNDERWEAR 8820");
    assert_eq!(s.add_detail_value(&owner, Detail::SubItem("Trunk Underwear".into()), "low RISE").unwrap(), "Low Rise");
    assert_eq!(s.add_detail_value(&owner, Detail::Colour, "light blue").unwrap(), "LIGHT BLUE");
    assert_eq!(s.add_detail_value(&owner, Detail::Size, "xl").unwrap(), "XL");
    assert_eq!(s.add_detail_value(&owner, Detail::Size, "free size").unwrap(), "FREE SIZE");
    let w = s.save_worker(&owner, None, "SALIM khan", "", "tailor").unwrap();
    assert!(s.workers().unwrap().iter().any(|x| x.id == w && x.name == "Salim Khan"));
}
