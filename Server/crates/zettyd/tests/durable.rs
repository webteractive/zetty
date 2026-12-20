use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use zettyd::durable::{self, Source};
use zettyd::state::{StateDirs, boot_id, boot_id_with};

fn parse(b: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(b).ok()?;
    s.starts_with("ok:").then(|| s.to_owned())
}

#[test]
fn write_replaces_whole_or_not_at_all() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("f.json");
    let a = vec![b'a'; 1 << 20];
    let b = vec![b'b'; 1 << 20];
    durable::write(&path, &a).unwrap();
    let reader_path = path.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop2 = stop.clone();
    let reader = std::thread::spawn(move || {
        let mut reads = 0;
        while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
            let got = std::fs::read(&reader_path).unwrap();
            assert_eq!(got.len(), 1 << 20, "partial file");
            assert!(got.iter().all(|&c| c == got[0]), "mixed file");
            reads += 1;
        }
        reads
    });
    for i in 0..30 {
        durable::write(&path, if i % 2 == 0 { &b } else { &a }).unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
}

#[test]
fn previous_generation_is_kept_as_bak() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("w.json");
    durable::write(&path, b"ok:one").unwrap();
    durable::write(&path, b"ok:two").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"ok:two");
    assert_eq!(
        std::fs::read(tmp.path().join("w.json.bak")).unwrap(),
        b"ok:one"
    );
}

#[test]
fn a_corrupt_main_file_falls_back_to_bak() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("w.json");
    assert!(
        durable::read_with_fallback(&path, parse).unwrap().is_none(),
        "nothing yet"
    );
    durable::write(&path, b"ok:one").unwrap();
    durable::write(&path, b"ok:two").unwrap();
    assert_eq!(
        durable::read_with_fallback(&path, parse).unwrap(),
        Some(("ok:two".into(), Source::Main))
    );
    std::fs::write(&path, b"garbage").unwrap();
    assert_eq!(
        durable::read_with_fallback(&path, parse).unwrap(),
        Some(("ok:one".into(), Source::Backup))
    );
    std::fs::write(tmp.path().join("w.json.bak"), b"also garbage").unwrap();
    let err = durable::read_with_fallback(&path, parse).unwrap_err();
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::InvalidData,
        "both bad is an error, never 'nothing'"
    );
}

#[test]
fn temps_older_than_a_minute_are_swept_newer_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join(".w.json.0011223344556677.tmp");
    let new = tmp.path().join(".w.json.8899aabbccddeeff.tmp");
    let other = tmp.path().join("keep.txt");
    for p in [&old, &new, &other] {
        std::fs::write(p, b"x").unwrap();
    }
    let c = std::ffi::CString::new(old.to_str().unwrap()).unwrap();
    let past = libc::timeval {
        tv_sec: 1_000_000_000,
        tv_usec: 0,
    };
    assert_eq!(
        unsafe { libc::utimes(c.as_ptr(), [past, past].as_ptr()) },
        0
    );
    durable::sweep_temps(tmp.path(), Duration::from_secs(60)).unwrap();
    assert!(!old.exists() && new.exists() && other.exists());
}

#[test]
fn files_are_0600_and_dirs_0700() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("state");
    let dirs = StateDirs::at(root.clone()).unwrap();
    for d in [&dirs.root, &dirs.snapshots] {
        assert_eq!(
            std::fs::metadata(d).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    durable::write(&dirs.workspace, b"ok:x").unwrap();
    assert_eq!(
        std::fs::metadata(&dirs.workspace)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn boot_id_is_stable_within_a_boot() {
    let a = boot_id().unwrap();
    assert!(!a.is_empty());
    assert_eq!(a, boot_id().unwrap());
}

#[test]
fn a_stand_in_boot_id_still_changes_with_a_real_reboot() {
    // ZETTY_BOOT_ID left set where a real server runs must not hide a real
    // reboot: the stand-in is added to the system's id, never in its place.
    let system = boot_id_with(None).unwrap();
    let a = boot_id_with(Some("boot-a".into())).unwrap();
    assert!(a.contains(&system), "{a:?} leaves out {system:?}");
    assert_ne!(a, boot_id_with(Some("boot-b".into())).unwrap());
}
