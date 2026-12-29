//! The config file on disk: the app's ConfigStore twins, where the file is
//! (C8), that zettyd never writes it (C7), and the watch and its seq (C6).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use zetty_config::app_config::{AppConfig, AppearanceMode, DEFAULT_FILE};
use zetty_config::files::{Commit, ConfigFile, ConfigService, Paths};

fn config_in(dir: &Path) -> ConfigFile {
    ConfigFile {
        path: dir.join("zetty").join("config"),
    }
}

#[test]
fn config_store_seeds_and_reloads_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = config_in(dir.path());
    let (first, _) = file.load_or_seed();
    assert_eq!(first, AppConfig::default());
    let seeded = fs::read_to_string(&file.path).unwrap();
    assert_eq!(seeded, DEFAULT_FILE);
    assert_eq!(AppConfig::parse(&seeded), AppConfig::default());
    fs::write(&file.path, "appearance = light\ntheme-light = Paper").unwrap();
    assert_eq!(file.load_or_seed().0.appearance, AppearanceMode::Light);
}

#[test]
fn config_store_saves_and_reloads_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = config_in(dir.path());
    let config = AppConfig {
        appearance: AppearanceMode::Dark,
        theme_dark: "Frost".into(),
        theme_light: "Paper".into(),
        ..AppConfig::default()
    };
    file.save(&config).unwrap();
    assert_eq!(file.load().0, config);
    assert_eq!(file.load().1.as_deref(), Some(config.render().as_str()));
}

#[test]
fn config_store_save_checked_throws_when_it_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let file = ConfigFile {
        path: dir.path().join("config"),
    };
    let result = file.save(&AppConfig::default());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
}

#[test]
fn load_never_writes_a_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = config_in(dir.path());
    assert_eq!(file.load(), (AppConfig::default(), None));
    assert!(!file.path.exists());
    assert!(!file.path.parent().unwrap().exists());
    let service = ConfigService::open(config_in(dir.path()), false);
    assert_eq!(service.current().1, AppConfig::default());
    assert!(!file.path.exists());
}

fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    }
}

#[test]
fn paths_follow_zetty_config_file_then_xdg_then_home() {
    let home = [("HOME", "/Users/me")];
    let p = Paths::from_env(&env_of(&home));
    assert_eq!(
        p.config_file,
        PathBuf::from("/Users/me/.config/zetty/config")
    );
    assert_eq!(p.home, PathBuf::from("/Users/me"));
    let xdg = [("HOME", "/Users/me"), ("XDG_CONFIG_HOME", "/x")];
    assert_eq!(
        Paths::from_env(&env_of(&xdg)).config_file,
        PathBuf::from("/x/zetty/config")
    );
    let empty_xdg = [("HOME", "/Users/me"), ("XDG_CONFIG_HOME", "")];
    assert_eq!(
        Paths::from_env(&env_of(&empty_xdg)).config_file,
        PathBuf::from("/Users/me/.config/zetty/config")
    );
    let pinned = [
        ("HOME", "/Users/me"),
        ("XDG_CONFIG_HOME", "/x"),
        ("ZETTY_CONFIG_FILE", "/t/config"),
    ];
    assert_eq!(
        Paths::from_env(&env_of(&pinned)).config_file,
        PathBuf::from("/t/config")
    );

    let support = [
        ("HOME", "/Users/me"),
        ("ZETTY_APP_SUPPORT_DIR", "/t/support"),
    ];
    assert_eq!(
        Paths::from_env(&env_of(&support)).app_support,
        PathBuf::from("/t/support")
    );
    // A test copy's app home (ZETTY_APP_HOME) holds its app files.
    let app_home = [
        ("HOME", "/Users/me"),
        ("ZETTY_APP_HOME", "/t/home"),
        ("XDG_DATA_HOME", "/d"),
    ];
    let expected = if cfg!(target_os = "macos") {
        "/t/home/Library/Application Support/zetty"
    } else {
        "/d/zetty"
    };
    assert_eq!(
        Paths::from_env(&env_of(&app_home)).app_support,
        PathBuf::from(expected)
    );
    let plain = if cfg!(target_os = "macos") {
        "/Users/me/Library/Application Support/zetty"
    } else {
        "/Users/me/.local/share/zetty"
    };
    assert_eq!(
        Paths::from_env(&env_of(&home)).app_support,
        PathBuf::from(plain)
    );
}

/// Waits for the watch to report, at most `secs`.
fn next(rx: &mpsc::Receiver<(u64, AppConfig)>, secs: u64) -> Option<(u64, AppConfig)> {
    rx.recv_timeout(Duration::from_secs(secs)).ok()
}

fn watched(
    dir: &Path,
) -> (
    std::sync::Arc<ConfigService>,
    mpsc::Receiver<(u64, AppConfig)>,
) {
    let service = ConfigService::open(config_in(dir), true);
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    service.watch(
        Duration::from_millis(100),
        Box::new(move |seq, config| {
            let _ = tx.lock().unwrap().send((seq, config));
        }),
    );
    (service, rx)
}

#[test]
fn an_outside_edit_is_seen_within_two_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let (service, rx) = watched(dir.path());
    let (seq, _) = service.current();
    fs::write(config_in(dir.path()).path, "hibernate-after = 15m\n").unwrap();
    let (new_seq, config) = next(&rx, 2).expect("the edit was not seen");
    assert_eq!(config.hibernate_after, 900.0);
    assert!(new_seq > seq);
    assert_eq!(service.current(), (new_seq, config));
    service.stop();
}

#[test]
fn the_services_own_save_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (service, rx) = watched(dir.path());
    let (seq, mut config) = service.current();
    config.hibernate_after = 60.0;
    let saved = service.commit(&config, seq).unwrap();
    assert!(saved > seq);
    assert!(
        next(&rx, 1).is_none(),
        "its own save came back as an outside edit"
    );
    assert_eq!(service.current(), (saved, config));
    service.stop();
}

#[test]
fn a_commit_planned_before_an_outside_edit_is_stale() {
    let dir = tempfile::tempdir().unwrap();
    let (service, rx) = watched(dir.path());
    let (old_seq, mut planned) = service.current();
    let path = config_in(dir.path()).path;
    fs::write(&path, "hibernate-after = 2h\n").unwrap();
    next(&rx, 2).expect("the edit was not seen");
    planned.hibernate_after = 60.0;
    assert!(matches!(
        service.commit(&planned, old_seq),
        Err(Commit::Stale)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "hibernate-after = 2h\n");
    service.stop();
}

/// Without the watch running, a commit still sees an edit made since the
/// plan: the file's time is checked at commit too.
#[test]
fn a_commit_sees_an_edit_the_watch_has_not() {
    let dir = tempfile::tempdir().unwrap();
    let service = ConfigService::open(config_in(dir.path()), true);
    let (seq, planned) = service.current();
    let path = config_in(dir.path()).path;
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&path, "hibernate-after = 2h\n").unwrap();
    assert!(matches!(service.commit(&planned, seq), Err(Commit::Stale)));
    assert_eq!(service.current().1.hibernate_after, 7200.0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "hibernate-after = 2h\n");
}

/// The user's own file keeps the mode they gave it.
#[test]
fn the_config_file_keeps_its_mode() {
    let dir = tempfile::tempdir().unwrap();
    let file = config_in(dir.path());
    file.save(&AppConfig::default()).unwrap();
    fs::set_permissions(&file.path, fs::Permissions::from_mode(0o600)).unwrap();
    file.save(&AppConfig {
        hibernate_after: 60.0,
        ..AppConfig::default()
    })
    .unwrap();
    assert_eq!(
        fs::metadata(&file.path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// A new config file gets the umask like any other, never 0666 outright.
#[test]
fn a_new_config_file_is_not_writable_by_everyone() {
    let dir = tempfile::tempdir().unwrap();
    let file = config_in(dir.path());
    file.save(&AppConfig::default()).unwrap();
    assert_eq!(
        fs::metadata(&file.path).unwrap().permissions().mode() & 0o002,
        0
    );
    let seeded = config_in(&dir.path().join("seeded"));
    seeded.load_or_seed();
    assert_eq!(
        fs::metadata(&seeded.path).unwrap().permissions().mode() & 0o002,
        0
    );
}

/// A watched service that polls too seldom to see an edit itself.
fn slow_watched(
    dir: &Path,
) -> (
    std::sync::Arc<ConfigService>,
    mpsc::Receiver<(u64, AppConfig)>,
) {
    let service = ConfigService::open(config_in(dir), true);
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    service.watch(
        Duration::from_secs(3600),
        Box::new(move |seq, config| {
            let _ = tx.lock().unwrap().send((seq, config));
        }),
    );
    (service, rx)
}

/// An outside edit a reload finds before the watch does is still reported,
/// so the app applies it rather than only the caller seeing it.
#[test]
fn an_outside_edit_a_reload_finds_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (service, rx) = slow_watched(dir.path());
    std::thread::sleep(Duration::from_millis(20));
    fs::write(config_in(dir.path()).path, "hibernate-after = 15m\n").unwrap();
    let (seq, config) = service.reload(false);
    assert_eq!(config.hibernate_after, 900.0);
    assert_eq!(next(&rx, 1), Some((seq, config)));
    // A reload that finds nothing new reports nothing.
    service.reload(false);
    assert!(next(&rx, 1).is_none());
    service.stop();
}

/// The same for an edit a commit finds: the commit is stale, and the edit
/// is reported.
#[test]
fn an_outside_edit_a_commit_finds_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (service, rx) = slow_watched(dir.path());
    let (seq, planned) = service.current();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(config_in(dir.path()).path, "hibernate-after = 2h\n").unwrap();
    assert!(matches!(service.commit(&planned, seq), Err(Commit::Stale)));
    let (seen, config) = next(&rx, 1).expect("the edit was not reported");
    assert_eq!(config.hibernate_after, 7200.0);
    assert_eq!(service.current(), (seen, config));
    service.stop();
}
