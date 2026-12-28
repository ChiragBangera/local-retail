//! Measuring from the owner's phone, and what is measured for each garment changed there: the
//! same records as the computer's, saved once however often the phone says it.

use retail_domain::Paise;
use retail_store::clock::today;
use retail_store::phones::PairedPhone;
use retail_store::sales::CartCustomer;
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobField, JobInput, JobType, OrderChange, TailoringOrderInput};
use retail_store::tailoring_phone::{CHANGED_ON_PC, Garment};
use retail_store::{Store, StoreError};

const ASHA: &str = "9845000001";
const RAVI: &str = "9845000002";

type Pairs = Vec<(String, String)>;

fn pairs(p: &[(&str, &str)]) -> Pairs {
    p.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()
}

struct Shop {
    s: Store,
    owner: User,
    phone: PairedPhone,
    dir: std::path::PathBuf,
}

impl Drop for Shop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn shop(name: &str) -> Shop {
    let dir = std::env::temp_dir().join(format!("retail-measure-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Store::open(&dir.join("demo.sqlite")).unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "Demo Silks".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.pair_phone(&owner, "A", 3219, &[7; 64], true).unwrap();
    let phone = s.paired_phones().unwrap().remove(0);
    Shop { s, owner, phone, dir }
}

fn new_customer(name: &str, phone: &str) -> CartCustomer {
    CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() }
}

fn saved(id: i64) -> CartCustomer {
    CartCustomer { id: Some(id), ..Default::default() }
}

/// A garment with these points.
fn garment(h: &mut Shop, name: &str, points: &[&str]) -> JobType {
    let fields: Vec<JobField> = points.iter().map(|p| JobField { was: String::new(), name: p.to_string() }).collect();
    let id = h.s.save_job_type(&h.owner, None, name, Paise::from_rupees(500), &fields).unwrap();
    listed(&h.s, id)
}

fn listed(s: &Store, id: i64) -> JobType {
    s.job_types().unwrap().into_iter().find(|j| j.id == id).unwrap()
}

fn seen(j: &JobType) -> Garment {
    Garment { id: Some(j.id), name: j.name.clone(), points: j.fields.clone() }
}

fn points(p: &[(&str, &str)]) -> Vec<JobField> {
    p.iter().map(|(was, name)| JobField { was: was.to_string(), name: name.to_string() }).collect()
}

fn count(s: &Store, sql: &str) -> i64 {
    s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

fn why<T: std::fmt::Debug>(r: Result<T, StoreError>) -> String {
    r.unwrap_err().to_string()
}

fn book(h: &mut Shop, who: CartCustomer, job: &str, taken: Pairs) -> i64 {
    h.s.create_tailoring_order(
        &h.owner,
        &TailoringOrderInput {
            customer: who,
            due_on: Some(today()),
            jobs: vec![JobInput { job_type: job.into(), fabric_source: "customer".into(), measurements: taken, charge: Paise::from_rupees(500), pieces: 1, ..Default::default() }],
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

#[test]
fn a_new_customer_is_measured_and_the_next_order_has_it() {
    let mut h = shop("new");
    let kurta = garment(&mut h, "Kurta", &["Length", "Chest"]);
    let id = h.s.phone_measure(&h.phone, &new_customer("asha rao", ASHA), kurta.id, &[], &pairs(&[("Length", " 42 "), ("Chest", "")])).unwrap();
    let who = h.s.customer_by_phone(ASHA).unwrap().unwrap();
    assert_eq!((who.id, who.name.as_str()), (id, "Asha Rao"));
    let (_, last) = h.s.last_measurements(id, "Kurta").unwrap().unwrap();
    assert_eq!(last, pairs(&[("Length", "42")]), "without the spaces and the empty boxes");
    assert_eq!(count(&h.s, "SELECT COUNT(*) FROM audit_events WHERE action = 'tailoring.measure'"), 1);
    assert!(h.s.books_balance().unwrap());
}

#[test]
fn saying_it_again_changes_nothing() {
    let mut h = shop("again");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let who = new_customer("Asha", ASHA);
    let first = h.s.phone_measure(&h.phone, &who, kurta.id, &[], &pairs(&[("Length", "42")])).unwrap();
    let again = h.s.phone_measure(&h.phone, &who, kurta.id, &[], &pairs(&[("Length", "42")])).unwrap();
    assert_eq!(first, again);
    assert_eq!(count(&h.s, "SELECT COUNT(*) FROM customer_measurements"), 1);
    assert_eq!(count(&h.s, "SELECT COUNT(*) FROM customers"), 1);
}

#[test]
fn a_mobile_the_shop_has_is_that_customer() {
    let mut h = shop("same");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let order = book(&mut h, new_customer("Asha Rao", ASHA), "Kurta", vec![]);
    let asha = h.s.tailoring_order(order).unwrap().customer_id.unwrap();
    let id = h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Length", "42")])).unwrap();
    assert_eq!(id, asha);
    assert_eq!(h.s.customer(asha).unwrap().name, "Asha Rao", "their name stays");
}

#[test]
fn what_was_measured_on_the_pc_meanwhile_is_never_put_over() {
    let mut h = shop("meanwhile");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let id = h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Length", "42")])).unwrap();
    book(&mut h, saved(id), "Kurta", pairs(&[("Length", "43")]));
    let r = h.s.phone_measure(&h.phone, &saved(id), kurta.id, &pairs(&[("Length", "42")]), &pairs(&[("Length", "44")]));
    assert_eq!(why(r), CHANGED_ON_PC);
    assert_eq!(h.s.last_measurements(id, "Kurta").unwrap().unwrap().1, pairs(&[("Length", "43")]));
    // Seen again, it saves.
    h.s.phone_measure(&h.phone, &saved(id), kurta.id, &pairs(&[("Length", "43")]), &pairs(&[("Length", "44")])).unwrap();
    assert_eq!(h.s.last_measurements(id, "Kurta").unwrap().unwrap().1, pairs(&[("Length", "44")]));
}

#[test]
fn measuring_refuses_what_makes_no_sense() {
    let mut h = shop("refuses");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let length = pairs(&[("Length", "42")]);
    assert_eq!(why(h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Length", " ")]))), "Enter a measurement");
    assert!(why(h.s.phone_measure(&h.phone, &new_customer("Asha", "98450"), kurta.id, &[], &length)).contains("10-digit"));
    assert!(why(h.s.phone_measure(&h.phone, &new_customer("", ASHA), kurta.id, &[], &length)).contains("name"));
    // The point was renamed or taken off since the phone showed it.
    assert_eq!(why(h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Seam", "4")]))), CHANGED_ON_PC);
    assert_eq!(why(h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), 9_999, &[], &length)), CHANGED_ON_PC);
    assert!(why(h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Length", &"4".repeat(61))]))).contains("long"));
    assert_eq!(count(&h.s, "SELECT COUNT(*) FROM customers"), 0, "nothing is left of a refused one");
    assert_eq!(count(&h.s, "SELECT COUNT(*) FROM customer_measurements"), 0);
}

#[test]
fn an_order_is_corrected_with_its_customer() {
    let mut h = shop("order");
    let _ = garment(&mut h, "Kurta", &["Length", "Chest"]);
    let order = book(&mut h, new_customer("Asha", ASHA), "Kurta", pairs(&[("Length", "42")]));
    let o = h.s.tailoring_order(order).unwrap();
    let (job, asha) = (o.jobs[0].id, o.customer_id.unwrap());
    let was = pairs(&[("Length", "42")]);
    let now = pairs(&[("Length", "41"), ("Chest", "38")]);
    for _ in 0..2 {
        h.s.phone_measure_job(&h.phone, order, job, &was, &now).unwrap();
    }
    let after = h.s.tailoring_order(order).unwrap();
    assert_eq!(after.jobs[0].measurements, now);
    assert_eq!((after.summary.total, after.summary.due_on.as_str()), (o.summary.total, o.summary.due_on.as_str()), "only the measurements change");
    assert_eq!(after.events.len(), o.events.len() + 1, "once in its history");
    assert_eq!(h.s.last_measurements(asha, "Kurta").unwrap().unwrap().1, now);
    assert_eq!(why(h.s.phone_measure_job(&h.phone, order, job, &was, &pairs(&[("Length", "40")]))), CHANGED_ON_PC);
    assert_eq!(why(h.s.phone_measure_job(&h.phone, order, job, &now, &pairs(&[("Seam", "4")]))), CHANGED_ON_PC);
    assert_eq!(why(h.s.phone_measure_job(&h.phone, order, 9_999, &now, &was)), CHANGED_ON_PC);
    assert!(h.s.books_balance().unwrap());
}

#[test]
fn an_order_keeps_the_words_it_was_booked_with() {
    let mut h = shop("words");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let order = book(&mut h, new_customer("Asha", ASHA), "Kurta", pairs(&[("Length", "42")]));
    h.s.phone_save_garment(&h.phone, &seen(&kurta), "Kurta", &points(&[("Length", "Full Length")])).unwrap();
    let job = h.s.tailoring_order(order).unwrap().jobs[0].id;
    h.s.phone_measure_job(&h.phone, order, job, &pairs(&[("Length", "42")]), &pairs(&[("Length", "43")])).unwrap();
    let asha = h.s.customer_by_phone(ASHA).unwrap().unwrap().id;
    assert_eq!(h.s.last_measurements(asha, "Kurta").unwrap().unwrap().1, pairs(&[("Full Length", "43")]));
}

#[test]
fn his_points_change_on_the_one_list() {
    let mut h = shop("points");
    let kurta = garment(&mut h, "Kurta", &["Length", "Seam Length", "Chest"]);
    let asha = h.s.phone_measure(&h.phone, &new_customer("Asha", ASHA), kurta.id, &[], &pairs(&[("Length", "42"), ("Chest", "38")])).unwrap();
    let now = points(&[("Chest", "Chest"), ("Length", "full length"), ("", "Neck")]);
    for _ in 0..2 {
        assert_eq!(h.s.phone_save_garment(&h.phone, &seen(&kurta), "Kurta", &now).unwrap(), kurta.id);
    }
    let after = listed(&h.s, kurta.id);
    assert_eq!(after.fields, ["Chest", "Full Length", "Neck"]);
    assert_eq!(after.default_charge, Paise::from_rupees(500), "the charge stays as it is");
    assert_eq!(h.s.last_measurements(asha, "Kurta").unwrap().unwrap().1, pairs(&[("Full Length", "42"), ("Chest", "38")]));
    // What the phone showed is no longer there.
    assert_eq!(why(h.s.phone_save_garment(&h.phone, &seen(&kurta), "Kurta", &points(&[("Length", "Long")]))), CHANGED_ON_PC);
    assert!(why(h.s.phone_save_garment(&h.phone, &seen(&after), "Kurta", &points(&[("Chest", "Chest"), ("", "chest")]))).contains("twice"));
}

#[test]
fn a_garment_is_added_and_taken_off_once() {
    let mut h = shop("garment");
    let none = Garment::default();
    let before = h.s.job_types().unwrap().len();
    let id = h.s.phone_save_garment(&h.phone, &none, "waistcoat", &points(&[("", "Length")])).unwrap();
    assert_eq!(h.s.phone_save_garment(&h.phone, &none, "waistcoat", &points(&[("", "Length")])).unwrap(), id);
    assert_eq!(h.s.job_types().unwrap().len(), before + 1);
    assert_eq!((listed(&h.s, id).name.as_str(), listed(&h.s, id).default_charge), ("Waistcoat", Paise::ZERO));
    assert!(why(h.s.phone_save_garment(&h.phone, &none, "Waistcoat", &points(&[("", "Chest")]))).contains("already on the list"));

    let shown = seen(&listed(&h.s, id));
    for _ in 0..2 {
        h.s.phone_remove_garment(&h.phone, &shown).unwrap();
    }
    assert_eq!(h.s.job_types().unwrap().len(), before);
    // Its number may be given to the next garment, which an old message never removes.
    let next = garment(&mut h, "Coat", &["Length"]);
    h.s.phone_remove_garment(&h.phone, &shown).unwrap();
    assert_eq!(listed(&h.s, next.id).name, "Coat");
}

#[test]
fn people_are_found_by_name_or_mobile_without_giving_the_mobile() {
    let mut h = shop("people");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    h.s.phone_measure(&h.phone, &new_customer("Asha Rao", ASHA), kurta.id, &[], &pairs(&[("Length", "42")])).unwrap();
    book(&mut h, new_customer("Ravi Rao", RAVI), "Kurta", vec![]);
    let names = |q: &str| h.s.people_to_measure(q).unwrap().into_iter().map(|p| (p.name, p.ending)).collect::<Vec<_>>();
    assert_eq!(names("rao").len(), 2);
    assert_eq!(names("+91 98450 00002"), [("Ravi Rao".to_string(), "0002".to_string())]);
    assert_eq!(names("asha"), [("Asha Rao".to_string(), "0001".to_string())]);
    assert_eq!(names("100%"), [], "typed signs are only themselves");
    assert_eq!(names("")[0].0, "Ravi Rao", "with nothing typed, whoever was last at the tailoring counter is first");
    assert_eq!(names("").len(), 2);
}

#[test]
fn a_removed_phone_saves_nothing() {
    let mut h = shop("removed");
    let kurta = garment(&mut h, "Kurta", &["Length"]);
    let order = book(&mut h, new_customer("Asha", ASHA), "Kurta", pairs(&[("Length", "42")]));
    let job = h.s.tailoring_order(order).unwrap().jobs[0].id;
    h.s.remove_phone(&h.owner, h.owner.id).unwrap();
    let now = pairs(&[("Length", "43")]);
    let gone = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::NotFound(_))));
    gone(h.s.phone_measure(&h.phone, &new_customer("Ravi", RAVI), kurta.id, &[], &now).map(|_| ()));
    gone(h.s.phone_measure_job(&h.phone, order, job, &pairs(&[("Length", "42")]), &now));
    gone(h.s.phone_save_garment(&h.phone, &seen(&kurta), "Kurta", &points(&[("Length", "Long")])).map(|_| ()));
    gone(h.s.phone_remove_garment(&h.phone, &seen(&kurta)));
    assert_eq!(listed(&h.s, kurta.id).fields, ["Length"]);
}

#[test]
fn an_order_open_for_editing_on_the_pc_does_not_undo_the_phone() {
    let mut h = shop("editing");
    let _ = garment(&mut h, "Kurta", &["Length"]);
    let order = book(&mut h, new_customer("Asha", ASHA), "Kurta", pairs(&[("Length", "42")]));
    let shown = h.s.tailoring_order(order).unwrap();
    let j = &shown.jobs[0];
    h.s.phone_measure_job(&h.phone, order, j.id, &j.measurements, &pairs(&[("Length", "43")])).unwrap();
    let edit = OrderChange {
        due_on: Some(today()),
        notes: "Gold buttons".into(),
        jobs: vec![(Some(j.id), JobInput { job_type: "Kurta".into(), fabric_source: "customer".into(), measurements: pairs(&[("Length", "42")]), charge: j.charge, pieces: 1, ..Default::default() })],
        ..Default::default()
    };
    assert!(why(h.s.update_tailoring_order_seen(&h.owner, &shown, &edit)).contains("on the phone"));
    let fresh = h.s.tailoring_order(order).unwrap();
    h.s.update_tailoring_order_seen(&h.owner, &fresh, &edit).unwrap();
}
