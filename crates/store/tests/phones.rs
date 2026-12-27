use retail_store::{Store, setup::CompanySetup};

#[test]
fn relay_addresses_are_https_origins_that_fit_an_invitation() {
    use retail_store::phones::relay_address;
    assert_eq!(relay_address(" Relay.Example.ORG:443/ ").unwrap(), "https://relay.example.org");
    assert_eq!(relay_address("https://relay.example.org.:8443").unwrap(), "https://relay.example.org:8443");
    for bad in [
        "", "http://relay.example.org", "ftp://relay.example.org", "https://user@relay.example.org",
        "relay.example.org:0", "relay.example.org:65536", "relay.example.org:443:443",
        "relay.example.org?x=1", "relay.example.org#fragment", "relay.example.org/path",
        "localhost", "127.0.0.1", "[::1]", "relay..example", "bad name.example.org",
        "relay.example.org%2Fpath", "relay.local", "relay.example.org//", "-relay.example.org",
    ] {
        assert!(relay_address(bad).is_err(), "accepted {bad}");
    }
    assert!(relay_address(&format!("{}.example.org", "x".repeat(64))).is_err());
    assert!(relay_address(&format!("{}org", "example.".repeat(30))).is_err());
}

#[test]
fn only_active_owners_pair_and_restoring_a_database_cannot_revive_a_removed_phone() {
    let dir = std::env::temp_dir().join(format!("retail-phone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("demo.sqlite");
    let mut s = Store::open(&db).unwrap();
    let owner = s
        .create_company(&CompanySetup {
            name: "Demo".into(),
            state_code: "29".into(),
            owner_name: "Owner".into(),
            owner_pin: "4826".into(),
            ..Default::default()
        })
        .unwrap();
    let cashier = s.add_cashier(&owner, "Staff", "5173").unwrap();
    let staff = s.sign_in(cashier, "5173").unwrap();
    assert!(s.remote_connection().unwrap(), "a phone links from anywhere until the owner turns it off");
    assert!(s.set_remote_connection(&staff, false).is_err());
    assert!(s.set_setting("phones.remote", "1").is_err());
    assert!(s.phone_relay().unwrap().is_none());
    s.set_remote_connection(&owner, false).unwrap();
    assert!(s.set_phone_relay(&owner, Some("relay.example.org")).is_err());
    assert!(s.set_setting("phones.relay", "relay.example.org").is_err());
    assert!(!s.remote_connection().unwrap());
    s.set_remote_connection(&owner, true).unwrap();
    assert!(s.set_phone_relay(&staff, Some("relay.example.org")).is_err());
    s.set_phone_relay(&owner, Some("relay.example.org")).unwrap();
    assert!(s.set_phone_relay(&staff, None).is_err());
    assert!(s.set_phone_relay(&owner, Some("https://relay.example.org/path")).is_err());
    let keys = [7; 64];
    assert!(s.pair_phone(&staff, "A", 3219, &keys, true).is_err());
    s.pair_phone(&owner, "A", 3219, &keys, true).unwrap();
    assert!(s.pair_phone(&owner, "B", 3220, &[8; 64], true).is_err());
    assert!(s.remove_phone(&staff, owner.id).is_err());
    let other = s.add_second_owner(&owner, "Partner", "6391").unwrap();
    let partner = s.sign_in(other, "6391").unwrap();
    assert!(s.pair_phone(&partner, "B", 3220, &[8; 64], true).is_err());
    s.change_own_pin(&partner, "6391", "7419").unwrap();
    s.pair_phone(&partner, "B", 3220, &[8; 64], true).unwrap();
    assert_eq!(s.paired_phones().unwrap().len(), 2);
    s.set_person_active(&owner, other, false).unwrap();
    assert!(s.pair_phone(&partner, "B", 3220, &[8; 64], true).is_err());
    s.set_person_active(&owner, other, true).unwrap();
    drop(s);
    let backup = dir.join("backup.sqlite");
    std::fs::copy(&db, &backup).unwrap();
    let mut s = Store::open(&db).unwrap();
    assert!(s.remote_connection().unwrap());
    assert_eq!(s.phone_relay().unwrap().as_deref(), Some("https://relay.example.org"));
    assert!(s.set_remote_connection(&staff, false).is_err());
    s.set_remote_connection(&owner, false).unwrap();
    drop(s);
    let mut s = Store::open(&db).unwrap();
    assert!(!s.remote_connection().unwrap());
    assert_eq!(s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action='settings.phone_remote'", [], |r| r.get::<_,i64>(0)).unwrap(),3);
    let devices = s.paired_phones().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(s.phone_keys(&devices[0]), Some(keys));
    devices[0].read_snapshot(&db, |view| {
        assert!(view.is_read_only());
        assert!(view.conn().execute("DELETE FROM held_bills", []).is_err());
        assert!(view.held_bills()?.is_empty());
        Ok(())
    }).unwrap();
    assert!(s.set_phone_alerts(&devices[0], Some("sealed")).is_err());
    s.conn().execute("DELETE FROM settings WHERE key='phones.remote'", []).unwrap();
    s.set_phone_alerts(&devices[0], Some("sealed")).expect("alerts work without the switch ever touched");
    s.set_remote_connection(&owner, true).unwrap();
    assert_eq!(s.phone_relay().unwrap().as_deref(), Some("https://relay.example.org"));
    s.set_phone_relay(&owner, None).unwrap();
    assert!(s.phone_relay().unwrap().is_none());
    assert_eq!(s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action='settings.phone_relay'", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
    s.set_phone_alerts(&devices[0], Some("sealed")).unwrap();
    assert_eq!(s.phone_alerts(&devices[0]).unwrap().as_deref(), Some("sealed"));
    s.set_phone_alerts(&devices[0], None).unwrap();
    assert!(s.phone_alerts(&devices[0]).unwrap().is_none());
    s.set_phone_alerts(&devices[0], Some("sealed")).unwrap();
    s.remove_phone(&owner, owner.id).unwrap();
    assert!(s.set_phone_alerts(&devices[0], Some("stale")).is_err());
    assert_eq!(s.conn().query_row("SELECT COUNT(*) FROM settings WHERE key LIKE 'phones.alerts.%'", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    assert!(devices[0].read_snapshot(&db, |_| Ok(())).is_err());
    assert!(s.paired_phones().unwrap().is_empty());
    assert!(s.books_balance().unwrap());
    let (stock, ledger) = s.stock_reconciles().unwrap();
    assert_eq!(stock, ledger);
    assert_eq!(s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action IN ('user.phone_paired','user.phone_removed')", [], |r| r.get::<_,i64>(0)).unwrap(),4);
    drop(s);
    std::fs::copy(backup, &db).unwrap();
    let restored = Store::open(&db).unwrap();
    assert!(
        restored
            .phone_keys(&restored.paired_phones().unwrap()[0])
            .is_none()
    );
    drop(restored);
    std::fs::remove_dir_all(dir).unwrap();
}
