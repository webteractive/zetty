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

/// After a reboot the marks of panes that lived in zmx or the app go, as
/// recovery runs those panes here; a save that fails keeps them on disk
/// only, never in what readers see.
#[test]
fn brought_home_marks_are_gone_for_readers_when_the_save_fails() {
    use std::sync::Arc;
    use zetty_model::{Edit, Elsewhere, Owner, Workspace};
    use zettyd::accounts::AccountStore;
    use zettyd::workspace::Workspaces;

    let tmp = tempfile::tempdir().unwrap();
    let dirs = StateDirs::at(tmp.path().join("state")).unwrap();
    let mut ws = Workspace::default();
    let project = ws
        .apply(Edit::NewProject {
            name: "a".into(),
            root: "/tmp".into(),
            preserve: true,
            clone_source: None,
        })
        .unwrap()
        .project
        .unwrap();
    ws.apply(Edit::NewTab {
        project,
        cwd: "/tmp".into(),
        owner: Owner::Server,
        account: None,
    })
    .unwrap();
    for pane in ws.projects[0].tabs[0].root.panes_mut() {
        pane.elsewhere = Some(Elsewhere::App);
    }
    durable::write(&dirs.workspace, &serde_json::to_vec(&ws).unwrap()).unwrap();
    let accounts = Arc::new(AccountStore::load(dirs.accounts.clone()).unwrap());
    let mut loaded = Workspaces::load(&dirs, accounts).unwrap();
    let mode = |m| std::fs::set_permissions(&dirs.root, std::fs::Permissions::from_mode(m));
    // The state folder takes no new file: the save fails.
    mode(0o500).unwrap();
    let brought = loaded.bring_home();
    mode(0o700).unwrap();
    assert!(brought.is_err(), "{brought:?}");
    assert!(
        loaded
            .workspace()
            .panes()
            .all(|(_, _, p)| p.elsewhere.is_none()),
        "readers still see a pane in the app"
    );
}

/// Each file set aside is kept: two in one second must not take one name.
#[test]
fn two_files_set_aside_in_one_second_are_both_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    std::fs::write(&path, b"{ torn").unwrap();
    durable::set_aside(&path).unwrap();
    std::fs::write(&path, b"{ torn again").unwrap();
    durable::set_aside(&path).unwrap();
    let mut kept: Vec<Vec<u8>> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| std::fs::read(e.path()).unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, vec![b"{ torn".to_vec(), b"{ torn again".to_vec()]);
}

// Two writers of one file (the app's `zettyd serving` while zettyd writes
// it too) each clear the old backup and link a new one: the slower link
// finds the faster one's and failed the whole write, so what the Mac
// serves went unwritten (2026-12-29). The backup is a courtesy; the file is
// the write.
#[test]
fn a_backup_that_cannot_be_made_does_not_fail_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("serving.json");
    durable::write(&path, b"one").unwrap();
    // A backup in the way that cannot be removed as a file.
    std::fs::create_dir(dir.path().join("serving.json.bak")).unwrap();
    durable::write(&path, b"two").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
}
