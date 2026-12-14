//! Users and access 4c (Users and Access PRD §15 Q3, Q7, Q8): a second owner, each owner's
//! recovery code, and sign-ins outside shop hours marked.

mod common;
use common::SignInByPin;

use retail_store::Store;
use retail_store::oversight::ActivityKind;
use retail_store::owners::{ShopHours, time_words};
use retail_store::setup::CompanySetup;

#[test]
fn a_second_owner_and_recovery_codes() {
    let mut s = Store::open_in_memory().unwrap();
    let dad = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&dad, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    assert!(s.add_second_owner(&ravi, "Arjun", "6391").is_err(), "only an owner adds an owner");

    let son_id = s.add_second_owner(&dad, "Arjun", "6391").unwrap();
    let son = s.sign_in_pin("6391").unwrap();
    assert!(son.is_owner() && son.id == son_id);
    assert!(s.must_change_pin(son_id).unwrap(), "chooses their own PIN at the first sign-in");
    assert!(s.add_second_owner(&dad, "Third", "7052").is_err(), "two owners at most");
    assert_eq!(s.owner().unwrap().id, dad.id, "the owner who set up the shop stays the first");

    // The second owner does what the owner does, people included, but not to the first owner.
    s.reset_pin(&son, ravi_id, "8264").unwrap();
    assert!(s.set_person_active(&son, dad.id, false).is_err());
    assert!(s.reset_pin(&son, dad.id, "8264").is_err(), "an owner's PIN is not reset by anyone else");
    assert!(s.reset_pin(&dad, son_id, "8264").is_err());
    assert!(s.set_person_active(&dad, dad.id, false).is_err());

    // Recovery codes: shown once, used once.
    assert_eq!(s.recovery_code_made(dad.id).unwrap(), None);
    let code = s.make_recovery_code(&dad).unwrap();
    assert_eq!(code.len(), 14);
    assert!(code.chars().all(|c| c == '-' || c.is_ascii_uppercase() || c.is_ascii_digit()) && !code.contains(['0', 'O', '1', 'I']));
    assert!(s.recovery_code_made(dad.id).unwrap().is_some());
    assert!(s.make_recovery_code(&ravi).is_err());
    assert!(s.recover_owner_pin(dad.id, "AAAA-BBBB-CCCC", "3071").is_err());
    assert!(s.recover_owner_pin(dad.id, &code, "1234").is_err(), "a too-easy PIN is refused");
    assert!(s.recover_owner_pin(son_id, &code, "3071").is_err(), "only the picked owner's own code works");
    let wrong: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'user.wrong_pin' AND entity_id = ?1", [dad.id], |r| r.get(0)).unwrap();
    assert_eq!(wrong, 1, "a wrong code counts against the owner picked; a too-easy new PIN is no wrong try");
    // Typed in small letters, without the dashes.
    let back = s.recover_owner_pin(dad.id, &code.replace('-', " ").to_lowercase(), "3071").unwrap();
    assert_eq!(back.id, dad.id);
    assert_eq!(s.sign_in_pin("3071").unwrap().id, dad.id);
    assert!(s.sign_in_pin("4826").is_err(), "the old PIN no longer works");
    assert_eq!(s.recovery_code_made(dad.id).unwrap(), None, "the code is used up");
    assert!(s.recover_owner_pin(dad.id, &code, "5038").is_err());
    let t = retail_store::clock::today();
    let log = s.activity_between(t, t, Some(dad.id), Some(ActivityKind::People), 50).unwrap();
    assert!(log.iter().any(|a| a.action == "user.recovered_pin") && log.iter().any(|a| a.action == "user.recovery_code"));

    // The second owner can be switched off by the first, and their PIN stops working.
    s.set_person_active(&dad, son_id, false).unwrap();
    assert!(s.sign_in_pin("6391").is_err());
}

#[test]
fn sign_ins_outside_shop_hours_are_marked() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    let t = retail_store::clock::today();

    // No hours set: nothing is marked.
    s.note_sign_in(&ravi).unwrap();
    assert!(s.by_person(t, t).unwrap().iter().all(|p| p.outside_hours == 0));

    // Hours that cannot include now (a minute wide, starting two minutes from now).
    let now = retail_store::clock::now_string();
    let minute: u32 = now[11..13].parse::<u32>().unwrap() * 60 + now[14..16].parse::<u32>().unwrap();
    let shut = ShopHours { open: (minute + 2) % 1440, close: (minute + 3) % 1440 };
    assert!(s.set_shop_hours(&ravi, Some(shut)).is_err(), "owner only");
    assert!(s.set_shop_hours(&owner, Some(ShopHours { open: 600, close: 600 })).is_err());
    s.set_shop_hours(&owner, Some(shut)).unwrap();
    assert_eq!(s.shop_hours().unwrap(), Some(shut));
    s.note_sign_in(&ravi).unwrap();
    s.note_sign_in(&ravi).unwrap();
    let r = s.by_person(t, t).unwrap().into_iter().find(|p| p.user_id == ravi_id).unwrap();
    assert_eq!(r.outside_hours, 2);
    assert!(r.note.contains("Signed in 2 times outside shop hours"), "{}", r.note);
    let marked = s.activity_between(t, t, Some(ravi_id), Some(ActivityKind::SignIns), 10).unwrap();
    assert!(marked.iter().filter(|a| a.action == "user.sign_in_outside_hours").count() == 2 && marked[0].detail.contains("outside shop hours"));

    // Hours past midnight, and the words.
    let late = ShopHours { open: 18 * 60, close: 2 * 60 };
    assert!(late.contains(23 * 60) && late.contains(60) && !late.contains(12 * 60));
    assert_eq!(ShopHours { open: 570, close: 1260 }.words(), "9:30 am to 9:00 pm");
    assert_eq!(time_words(720), "12:00 noon");
    s.set_shop_hours(&owner, None).unwrap();
    assert_eq!(s.shop_hours().unwrap(), None);
}
