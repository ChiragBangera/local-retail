//! A stitching order corrected after it was booked: everything until it is handed over, then
//! what was measured and the notes, as the rest is on its bill.

use retail_domain::Paise;
use retail_domain::accounting::PaymentMode;
use retail_store::clock::{fmt_date, today};
use retail_store::sales::{CartCustomer, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobInput, OrderChange, TailoringOrderInput};
use retail_store::{Store, StoreError};

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "Demo Silks".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    (s, owner)
}

fn blouse(bust: &str, charge: i64) -> JobInput {
    JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(charge), measurements: vec![("Bust".into(), bust.into()), ("Waist".into(), "30".into())], ..Default::default() }
}

fn book(s: &mut Store, user: &User, jobs: Vec<JobInput>, advance: i64) -> i64 {
    let input = TailoringOrderInput {
        customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
        due_on: Some(today() + time::Duration::days(5)),
        notes: "Match the saree".into(),
        jobs,
        advance: if advance > 0 { vec![(PaymentMode::Cash, rs(advance))] } else { vec![] },
        ..Default::default()
    };
    s.create_tailoring_order(user, &input).unwrap().0
}

/// The order as it stands, ready to be changed.
fn as_it_is(s: &Store, id: i64) -> OrderChange {
    let o = s.tailoring_order(id).unwrap();
    let day = |d: &str| retail_store::tailoring::parse_optional_date(d).unwrap();
    OrderChange {
        due_on: day(&o.summary.due_on),
        trial_on: day(&o.summary.trial_on),
        notes: o.notes,
        jobs: o
            .jobs
            .into_iter()
            .map(|j| (Some(j.id), JobInput { job_type: j.job_type, description: j.description, fabric_source: j.fabric_source, measurements: j.measurements, instructions: j.instructions, charge: j.charge, pieces: j.pieces }))
            .collect(),
    }
}

fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>, words: &str) {
    match r {
        Err(StoreError::Invalid(m)) => assert!(m.contains(words), "said: {m}"),
        other => panic!("expected to be refused with {words:?}: {other:?}"),
    }
}

/// What fills in on the customer's next blouse, and how many measurings are kept.
fn next_bust(s: &Store) -> (String, i64) {
    let id = s.customer_by_phone("9845012345").unwrap().unwrap().id;
    let kept = s.conn().query_row("SELECT COUNT(*) FROM customer_measurements WHERE customer_id = ?1", [id], |r| r.get(0)).unwrap();
    let bust = s.last_measurements(id, "Blouse").unwrap().and_then(|(_, m)| m.into_iter().find(|(n, _)| n == "Bust")).map(|(_, v)| v).unwrap_or_default();
    let shown = s.customer_measurements(id).unwrap().into_iter().find(|(j, ..)| j == "Blouse").and_then(|(_, _, m)| m.into_iter().find(|(n, _)| n == "Bust")).map(|(_, v)| v).unwrap_or_default();
    assert_eq!(bust, shown, "the customer's page and the next order agree");
    (bust, kept)
}

#[test]
fn everything_on_an_open_order_can_be_changed() {
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 600), JobInput { job_type: "Saree Fall".into(), fabric_source: "shop".into(), charge: rs(150), ..Default::default() }], 200);
    let first = s.tailoring_order(o).unwrap().jobs[0].id;
    let mut c = as_it_is(&s, o);
    c.due_on = Some(today() + time::Duration::days(9));
    c.trial_on = Some(today() + time::Duration::days(7));
    c.notes = "Match the green saree".into();
    c.jobs[0].1.measurements[0].1 = "36".into();
    c.jobs[0].1.instructions = "Deep neck".into();
    c.jobs[0].1.pieces = 2;
    c.jobs.remove(1);
    c.jobs.push((None, JobInput { job_type: "Lehenga".into(), fabric_source: "customer".into(), charge: rs(1_500), ..Default::default() }));
    s.update_tailoring_order(&owner, o, &c).unwrap();

    let d = s.tailoring_order(o).unwrap();
    assert_eq!((d.summary.total, d.summary.advance, d.summary.left), (rs(2_700), rs(200), rs(2_500)));
    assert_eq!((d.summary.due_on.as_str(), d.summary.trial_on.as_str(), d.notes.as_str()), (fmt_date(today() + time::Duration::days(9)).as_str(), fmt_date(today() + time::Duration::days(7)).as_str(), "Match the green saree"));
    assert_eq!(d.jobs.iter().map(|j| (j.job_type.as_str(), j.pieces, j.instructions.as_str())).collect::<Vec<_>>(), [("Blouse", 2, "Deep neck"), ("Lehenga", 1, "")]);
    assert_eq!(d.jobs[0].id, first, "the same job, changed");
    assert_eq!(d.summary.status, "booked");
    let told = &d.events.last().unwrap();
    assert_eq!(told.0, "changed");
    for w in ["Blouse Bust 34 → 36", "Saree Fall taken off", "Lehenga added", "₹750.00 → ₹2,700.00"] {
        assert!(told.1.contains(w), "{w:?} is in {:?}", told.1);
    }
    assert_eq!(next_bust(&s), ("36".into(), 1), "the measuring is corrected, not taken twice");
    // Handed over, its bill is for what it is now.
    let bill = s.deliver_tailoring_order(&owner, o, &[(PaymentMode::Cash, rs(2_500))], &new_client_key()).unwrap().unwrap();
    assert_eq!(s.invoice(bill.invoice_id).unwrap().total, rs(2_700));
    healthy(&s);
}

#[test]
fn a_ready_order_stays_ready_and_nothing_changed_says_nothing() {
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 600)], 0);
    s.set_tailoring_status(&owner, o, "ready", "").unwrap();
    let events = s.tailoring_order(o).unwrap().events.len();
    s.update_tailoring_order(&owner, o, &as_it_is(&s, o)).unwrap();
    assert_eq!(s.tailoring_order(o).unwrap().events.len(), events);
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.charge = rs(650);
    s.update_tailoring_order(&owner, o, &c).unwrap();
    let d = s.tailoring_order(o).unwrap();
    assert_eq!((d.summary.status.as_str(), d.summary.left), ("ready", rs(650)));
    healthy(&s);
}

#[test]
fn what_cannot_be_right_is_refused() {
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 600)], 500);
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.charge = rs(400);
    refused(s.update_tailoring_order(&owner, o, &c), "₹500.00 is already paid");
    c.jobs.clear();
    refused(s.update_tailoring_order(&owner, o, &c), "at least one");
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.job_type = " ".into();
    refused(s.update_tailoring_order(&owner, o, &c), "choose what to stitch");
    let mut c = as_it_is(&s, o);
    c.jobs[0].0 = Some(9_999);
    assert!(s.update_tailoring_order(&owner, o, &c).is_err(), "a job of no order of this one");
    let mut c = as_it_is(&s, o);
    c.due_on = Some(today() - time::Duration::days(1));
    refused(s.update_tailoring_order(&owner, o, &c), "in the past");
    let mut c = as_it_is(&s, o);
    c.trial_on = Some(today() + time::Duration::days(8));
    refused(s.update_tailoring_order(&owner, o, &c), "trial");
    // An order already late keeps its day while something else is corrected.
    s.conn().execute("UPDATE tailoring_orders SET due_on = date('now', '-3 day'), trial_on = date('now', '-4 day') WHERE id = ?1", [o]).unwrap();
    let mut c = as_it_is(&s, o);
    c.notes = "Call before coming".into();
    s.update_tailoring_order(&owner, o, &c).unwrap();
    assert_eq!(s.tailoring_order(o).unwrap().summary.total, rs(600));

    // Staff need the stitching permission.
    let id = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let ravi = User { id, name: "Ravi".into(), role: "cashier".into() };
    assert!(matches!(s.update_tailoring_order(&ravi, o, &c), Err(StoreError::NeedsApproval(_))));
    let mut a = s.allowances(&ravi).unwrap();
    a.stitching = true;
    s.set_allowances(&owner, id, a).unwrap();
    c.notes = "Call first".into();
    s.update_tailoring_order(&ravi, o, &c).unwrap();
    s.cancel_tailoring_order(&owner, o, "Changed her mind", PaymentMode::Cash).unwrap();
    refused(s.update_tailoring_order(&owner, o, &c), "cancelled");
    healthy(&s);
}

#[test]
fn work_already_owed_to_a_tailor_stays_as_agreed() {
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 600), blouse("35", 600)], 0);
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let job = s.tailoring_order(o).unwrap().jobs[0].id;
    s.assign_workers(&owner, job, None, Some((karigar, rs(250)))).unwrap();
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.pieces = 3;
    refused(s.update_tailoring_order(&owner, o, &c), "Salim");
    let mut c = as_it_is(&s, o);
    c.jobs.remove(0);
    refused(s.update_tailoring_order(&owner, o, &c), "Salim");
    // Its measurements and charge can change, and the other job can go.
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.measurements[0].1 = "36".into();
    c.jobs[0].1.charge = rs(700);
    c.jobs.remove(1);
    s.update_tailoring_order(&owner, o, &c).unwrap();
    assert_eq!(s.tailoring_order(o).unwrap().summary.total, rs(700));
    healthy(&s);
}

#[test]
fn handed_over_only_what_was_measured_and_the_notes_change() {
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 600)], 0);
    let bill = s.deliver_tailoring_order(&owner, o, &[(PaymentMode::Cash, rs(600))], &new_client_key()).unwrap().unwrap().invoice_id;
    let locked: [fn(&mut OrderChange); 6] = [
        |c| c.jobs[0].1.charge = rs(700),
        |c| c.jobs[0].1.pieces = 2,
        |c| c.jobs[0].1.job_type = "Lehenga".into(),
        |c| c.jobs[0].1.description = "Silk".into(),
        |c| c.due_on = Some(today() + time::Duration::days(20)),
        |c| c.jobs.push((None, blouse("40", 0))),
    ];
    for change in locked {
        let mut c = as_it_is(&s, o);
        change(&mut c);
        refused(s.update_tailoring_order(&owner, o, &c), "handed over");
    }
    let mut c = as_it_is(&s, o);
    c.jobs[0].1.measurements[0].1 = "36".into();
    c.jobs[0].1.instructions = "Two hooks more next time".into();
    c.notes = "She likes it loose".into();
    s.update_tailoring_order(&owner, o, &c).unwrap();
    let d = s.tailoring_order(o).unwrap();
    assert_eq!((d.jobs[0].measurements[0].1.as_str(), d.notes.as_str(), d.summary.status.as_str(), d.invoice_id), ("36", "She likes it loose", "delivered", Some(bill)));
    assert_eq!((next_bust(&s), s.invoice(bill).unwrap().total), (("36".into(), 1), rs(600)));
    healthy(&s);
}

#[test]
fn an_older_order_never_overrides_a_newer_measuring() {
    let (mut s, owner) = shop();
    let old = book(&mut s, &owner, vec![blouse("32", 500)], 0);
    s.conn().execute("UPDATE customer_measurements SET taken_on = date(taken_on, '-60 day')", []).unwrap();
    s.conn().execute("UPDATE tailoring_orders SET booked_on = date(booked_on, '-60 day')", []).unwrap();
    let new = book(&mut s, &owner, vec![blouse("36", 600)], 0);
    let set = |s: &mut Store, id: i64, bust: &str| {
        let mut c = as_it_is(s, id);
        c.jobs[0].1.measurements[0].1 = bust.into();
        s.update_tailoring_order(&owner, id, &c).unwrap();
    };
    set(&mut s, old, "33");
    assert_eq!(next_bust(&s), ("36".into(), 2));
    // Nothing kept for the old one any more: it is not written back over the newer one.
    s.conn().execute("DELETE FROM customer_measurements WHERE taken_on < date('now', '-30 day')", []).unwrap();
    set(&mut s, old, "31");
    assert_eq!(next_bust(&s), ("36".into(), 1));
    // The newest one's own measuring, missing, is written again on the day it was booked.
    s.conn().execute("DELETE FROM customer_measurements", []).unwrap();
    set(&mut s, new, "37");
    assert_eq!(next_bust(&s), ("37".into(), 1));
    // Cleared on the order, it is not kept for the customer either.
    let mut c = as_it_is(&s, new);
    c.jobs[0].1.measurements.clear();
    s.update_tailoring_order(&owner, new, &c).unwrap();
    assert_eq!(next_bust(&s).1, 0);
    healthy(&s);
}

#[test]
fn of_two_orders_measured_alike_on_one_day_the_right_one_is_corrected() {
    let (mut s, owner) = shop();
    let set = |s: &mut Store, id: i64, job: usize, bust: &str| {
        let mut c = as_it_is(s, id);
        c.jobs[job].1.measurements[0].1 = bust.into();
        s.update_tailoring_order(&owner, id, &c).unwrap();
    };
    let first = book(&mut s, &owner, vec![blouse("34", 500)], 0);
    let second = book(&mut s, &owner, vec![blouse("34", 600)], 0);
    set(&mut s, first, 0, "33");
    assert_eq!(next_bust(&s), ("34".into(), 2), "the newer order's measuring still fills in");
    set(&mut s, second, 0, "36");
    assert_eq!(next_bust(&s), ("36".into(), 2));

    // Two alike on one order: the last one is what fills in.
    let both = book(&mut s, &owner, vec![blouse("38", 500), blouse("38", 500)], 0);
    set(&mut s, both, 0, "37");
    assert_eq!(next_bust(&s), ("38".into(), 4));
    set(&mut s, both, 1, "39");
    assert_eq!(next_bust(&s), ("39".into(), 4));
    healthy(&s);
}

#[test]
fn a_measuring_is_corrected_under_the_name_it_has_now() {
    use retail_store::tailoring::JobField;
    let (mut s, owner) = shop();
    let o = book(&mut s, &owner, vec![blouse("34", 500)], 0);
    let cid = s.customer_by_phone("9845012345").unwrap().unwrap().id;
    let kept = |s: &Store, job: &str| s.last_measurements(cid, job).unwrap().map(|(_, m)| m).unwrap_or_default();
    let set = |s: &mut Store, bust: &str| {
        let mut c = as_it_is(s, o);
        c.jobs[0].1.measurements[0].1 = bust.into();
        s.update_tailoring_order(&owner, o, &c).unwrap();
    };
    let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string()), ("Waist".to_string(), "30".to_string())];
    // The owner calls the bust the chest from now on; the order keeps the words it was booked with.
    let job = s.job_types().unwrap().into_iter().find(|j| j.name == "Blouse").unwrap();
    s.save_job_type(&owner, Some(job.id), "Blouse", rs(500), &[JobField { was: "Bust".into(), name: "Chest".into() }, JobField { was: "Waist".into(), name: "Waist".into() }]).unwrap();
    set(&mut s, "36");
    assert_eq!(kept(&s, "Blouse"), pair("Chest", "36"));
    assert_eq!(s.tailoring_order(o).unwrap().jobs[0].measurements, pair("Bust", "36"));
    // And the job itself has a new name.
    s.save_job_type(&owner, Some(job.id), "Choli", rs(500), &[JobField { was: "Chest".into(), name: "Chest".into() }, JobField { was: "Waist".into(), name: "Waist".into() }]).unwrap();
    set(&mut s, "37");
    assert_eq!((kept(&s, "Choli"), kept(&s, "Blouse")), (pair("Chest", "37"), vec![]));
    healthy(&s);
}
