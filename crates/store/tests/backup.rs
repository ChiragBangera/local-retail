//! A second backup folder: every backup is copied there and checked; a missing pen drive is
//! a failed copy, not a lost backup; the main folder's last backup stays the one Home shows.

mod common;
use common::SignInByPin;

use std::path::PathBuf;

use retail_store::Store;
use retail_store::setup::{CompanySetup, User};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lr-backup-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn setup(main: &PathBuf) -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup {
            name: "T".into(),
            gst_registered: false,
            state_code: "29".into(),
            owner_name: "O".into(),
            owner_pin: "4826".into(),
            backup_dir: main.display().to_string(),
            ..Default::default()
        })
        .unwrap();
    (s, owner)
}

#[test]
fn backups_are_copied_to_the_second_folder_and_checked() {
    let main = scratch("main");
    let second = scratch("second");
    let (mut s, owner) = setup(&main);
    assert_eq!(s.second_backup_dir().unwrap(), None);

    // Only the owner, and never the main folder itself.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(s.set_second_backup_dir(&cashier, Some(&second)).is_err());
    assert!(s.set_second_backup_dir(&owner, Some(&main)).is_err());
    s.set_second_backup_dir(&owner, Some(&second)).unwrap();
    assert_eq!(s.second_backup_dir().unwrap().as_deref(), Some(second.as_path()));

    let rec = s.backup_now(&main, "manual").unwrap();
    assert!(rec.verified && !rec.second);
    let copy = s.copy_backup(&rec, &second).unwrap();
    assert!(copy.verified, "{}", copy.error);
    assert!(copy.second && copy.path.starts_with(&second.display().to_string()));
    assert!(PathBuf::from(&copy.path).exists());
    assert_eq!(copy.size_bytes, rec.size_bytes);
    assert_eq!(s.last_verified_backup().unwrap().unwrap().path, rec.path, "Home's last backup is the main folder's");
    assert_eq!(s.last_second_backup().unwrap().unwrap().path, copy.path);

    // A pen drive that is not plugged in: the copy is recorded as failed and says why.
    let gone = PathBuf::from("/no-such-drive-lr-test/LocalRetail");
    let failed = s.copy_backup(&rec, &gone).unwrap();
    assert!(!failed.verified && failed.error.contains("plugged in"), "{}", failed.error);
    assert_eq!(s.last_second_backup().unwrap().unwrap().path, copy.path);
    let list = s.backups(10).unwrap();
    assert_eq!(list.iter().filter(|b| b.second).count(), 2);

    // Two backups in the same second never overwrite each other. Automatic backups are
    // pruned in each folder separately.
    for _ in 0..3 {
        let r = s.backup_now(&main, "automatic").unwrap();
        assert!(r.verified, "{}", r.error);
        s.copy_backup(&r, &second).unwrap();
    }
    let removed = s.prune_automatic_backups(1).unwrap();
    assert_eq!(removed, 4, "two older automatic backups in each folder");
    let files = |d: &PathBuf| std::fs::read_dir(d).unwrap().count();
    assert_eq!(files(&main), 2, "the manual backup and the newest automatic one");
    assert_eq!(files(&second), 2);

    // Removing the second folder; the accountant's session changes nothing.
    s.set_read_only(true);
    assert!(s.set_second_backup_dir(&owner, None).is_err());
    s.set_read_only(false);
    s.set_second_backup_dir(&owner, None).unwrap();
    assert_eq!(s.second_backup_dir().unwrap(), None);
    let _ = std::fs::remove_dir_all(&main);
    let _ = std::fs::remove_dir_all(&second);
}
