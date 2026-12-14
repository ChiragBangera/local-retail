//! Cloud backup (PRD §20.2, B1): each backup is also copied, compressed and locked with the
//! shop's key, into a OneDrive or Google Drive folder. Only the printed key opens a copy; the
//! computer keeps only the half that locks. Copies are read back before they count, half
//! copies never appear under the real name, and the folder keeps only the newest.

mod common;
use common::SignInByPin;

use std::path::{Path, PathBuf};

use retail_store::Store;
use retail_store::backup::verify_backup;
use retail_store::cloud::{self, COPY_END};
use retail_store::setup::{CompanySetup, User};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lr-cloud-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn setup(main: &Path) -> (Store, User) {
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
fn a_cloud_copy_opens_only_with_the_printed_key() {
    let main = scratch("main");
    let cloud_dir = scratch("cloud");
    std::fs::create_dir_all(&cloud_dir).unwrap();
    let (mut s, owner) = setup(&main);
    assert!(s.cloud_backup().unwrap().is_none());

    let key = cloud::new_key();
    assert!(key.secret.starts_with("AGE-SECRET-KEY-PQ-1"));
    assert!(key.lock.starts_with("age1pq1"), "the computer keeps only the public half");

    // Only the owner; never the main or second folder; the key typed back must be the one
    // just made, and the slip's groups, line breaks, and small letters are fine.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(s.turn_on_cloud_backup(&cashier, &cloud_dir, &key.secret, &key.lock).is_err());
    assert!(s.turn_on_cloud_backup(&owner, &main, &key.secret, &key.lock).is_err());
    let other = cloud::new_key();
    let err = s.turn_on_cloud_backup(&owner, &cloud_dir, &other.secret, &key.lock).unwrap_err().to_string();
    assert!(err.contains("not the key just made"), "{err}");
    let mut typo = key.secret.clone();
    typo.replace_range(30..31, if &typo[30..31] == "Q" { "P" } else { "Q" });
    let err = s.turn_on_cloud_backup(&owner, &cloud_dir, &typo, &key.lock).unwrap_err().to_string();
    assert!(err.contains("mistyped"), "{err}");
    let slip = cloud::key_lines(&key.secret);
    assert!(slip.len() >= 4 && slip.iter().all(|l| l.len() <= 23), "{slip:?}");
    let typed = slip.join("\n").to_lowercase();
    s.turn_on_cloud_backup(&owner, &cloud_dir, &typed, &key.lock).unwrap();
    let on = s.cloud_backup().unwrap().unwrap();
    assert_eq!((on.dir.as_path(), on.lock.as_str(), on.keep), (cloud_dir.as_path(), key.lock.as_str(), cloud::DEFAULT_KEEP));
    assert_eq!(on.days_since_check(), 0, "typing the key back is its first check");

    // A backup, then its locked copy: read back before it counts, no half copy left, and
    // nothing of the shop's data readable in it.
    let rec = s.backup_now(&main, "manual").unwrap();
    assert!(rec.verified);
    let copy = cloud::make_copy(Path::new(&rec.path), &cloud_dir, &on.lock);
    assert!(copy.error.is_empty(), "{}", copy.error);
    assert!(copy.path.display().to_string().ends_with(COPY_END));
    assert!(copy.size_bytes > 0 && (copy.size_bytes as i64) < rec.size_bytes, "compressed: {} of {}", copy.size_bytes, rec.size_bytes);
    let names: Vec<String> = std::fs::read_dir(&cloud_dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let bytes = std::fs::read(&copy.path).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    assert!(!bytes.windows(15).any(|w| w == b"SQLite format 3"));
    let copied = s.record_cloud_copy(&rec, &copy).unwrap();
    assert!(copied.cloud && copied.verified && !copied.second);
    assert_eq!(s.last_cloud_backup().unwrap().unwrap().path, copy.path.display().to_string());
    assert_eq!(s.last_verified_backup().unwrap().unwrap().path, rec.path, "Home's last backup is still the main folder's");
    assert!(s.last_second_backup().unwrap().is_none());

    // The printed key opens it into the same backup; another key does not.
    let opened = scratch("opened.sqlite3");
    cloud::open_copy(&copy.path, &cloud::read_key(&typed).unwrap(), &opened).unwrap();
    verify_backup(&opened).unwrap();
    assert_eq!(std::fs::read(&opened).unwrap(), std::fs::read(&rec.path).unwrap());
    let _ = std::fs::remove_file(&opened);
    let err = cloud::open_copy(&copy.path, &cloud::read_key(&other.secret).unwrap(), &opened).unwrap_err();
    assert!(err.contains("another recovery key"), "{err}");
    assert!(!opened.exists());
    cloud::check_key(&copy.path, &cloud::read_key(&key.secret).unwrap()).unwrap();
    assert!(cloud::check_key(&copy.path, &cloud::read_key(&other.secret).unwrap()).is_err());

    // A damaged copy is found, and leaves no half-opened file.
    let mut damaged = bytes.clone();
    let mid = damaged.len() / 2;
    damaged[mid] ^= 0x40;
    let bad = cloud_dir.join("damaged.sqlite3.gz.age");
    std::fs::write(&bad, &damaged).unwrap();
    assert!(cloud::check_key(&bad, &cloud::read_key(&key.secret).unwrap()).is_err());
    assert!(cloud::open_copy(&bad, &cloud::read_key(&key.secret).unwrap(), &opened).is_err());
    assert!(!opened.exists());
    assert!(cloud::open_copy(Path::new(&rec.path), &cloud::read_key(&key.secret).unwrap(), &opened).unwrap_err().contains("not a cloud backup copy"));

    // A folder that is gone (OneDrive signed out): a failed copy that says so.
    let gone = cloud::make_copy(Path::new(&rec.path), Path::new("/no-such-cloud-lr-test/Local Retail"), &on.lock);
    assert!(gone.error.contains("not there"), "{}", gone.error);
    let failed = s.record_cloud_copy(&rec, &gone).unwrap();
    assert!(!failed.verified);
    assert_eq!(s.last_cloud_backup().unwrap().unwrap().path, copy.path.display().to_string());
    assert!(!s.backups(10).unwrap()[0].verified);
}

#[test]
fn the_cloud_folder_keeps_only_the_newest_copies() {
    let main = scratch("keep-main");
    let cloud_dir = scratch("keep-cloud");
    std::fs::create_dir_all(&cloud_dir).unwrap();
    let (mut s, owner) = setup(&main);
    let key = cloud::new_key();
    s.turn_on_cloud_backup(&owner, &cloud_dir, &key.secret, &key.lock).unwrap();
    assert!(s.set_cloud_keep(&owner, 0).is_err() && s.set_cloud_keep(&owner, 61).is_err());
    s.set_cloud_keep(&owner, 2).unwrap();
    assert_eq!(s.cloud_backup().unwrap().unwrap().keep, 2);

    // A file of the owner's own in the folder is never touched; a half copy left by a power
    // cut goes with the next copy.
    std::fs::write(cloud_dir.join("notes.txt"), "mine").unwrap();
    let half = cloud_dir.join("LocalRetail-20261201-210000.sqlite3.gz.age.part");
    std::fs::write(&half, "half").unwrap();
    let mut paths = Vec::new();
    for _ in 0..4 {
        let rec = s.backup_now(&main, "automatic").unwrap();
        let copy = cloud::make_copy(Path::new(&rec.path), &cloud_dir, &key.lock);
        assert!(copy.error.is_empty(), "{}", copy.error);
        s.record_cloud_copy(&rec, &copy).unwrap();
        paths.push(copy.path);
    }
    assert!(!half.exists());
    assert_eq!(s.prune_cloud_backups(2).unwrap(), 2);
    assert!(!paths[0].exists() && !paths[1].exists() && paths[2].exists() && paths[3].exists());
    assert!(cloud_dir.join("notes.txt").exists());
    assert_eq!(s.prune_cloud_backups(2).unwrap(), 0);

    // Moving the folder keeps the key; turning off keeps the copies, which the key still opens.
    let moved = scratch("keep-moved");
    s.set_cloud_backup_dir(&owner, &moved).unwrap();
    assert_eq!(s.cloud_backup().unwrap().unwrap().lock, key.lock);
    s.turn_off_cloud_backup(&owner).unwrap();
    assert!(s.cloud_backup().unwrap().is_none());
    assert!(paths[3].exists());
    cloud::check_key(&paths[3], &cloud::read_key(&key.secret).unwrap()).unwrap();
    assert!(s.set_cloud_backup_dir(&owner, &moved).is_err(), "off: nothing to move");
}

#[test]
fn a_new_key_and_its_checks_are_recorded() {
    let main = scratch("key-main");
    let cloud_dir = scratch("key-cloud");
    let (mut s, owner) = setup(&main);
    let first = cloud::new_key();
    s.turn_on_cloud_backup(&owner, &cloud_dir, &first.secret, &first.lock).unwrap();
    let second = cloud::new_key();
    s.turn_on_cloud_backup(&owner, &cloud_dir, &second.secret, &second.lock).unwrap();
    assert_eq!(s.cloud_backup().unwrap().unwrap().lock, second.lock);
    s.note_cloud_key_checked(&owner).unwrap();
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(s.note_cloud_key_checked(&cashier).is_err());
    assert!(cloud::read_key("").is_err());
    assert!(cloud::read_key("AGE-SECRET-KEY-1QQQ").err().unwrap().contains("starts AGE-SECRET-KEY-PQ-1"));
}
