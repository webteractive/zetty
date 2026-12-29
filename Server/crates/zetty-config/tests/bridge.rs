//! The config core as the app calls it: pure requests never wait on a
//! file or a lock, service requests read and write the files, and the
//! trust prompt goes through the window seam.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zetty_config::bridge::{
    ConfigCore, ConfigReply, ConfigRequest, WindowAnswer, WindowRequest, pure,
};
use zetty_config::descriptors::Context;
use zetty_config::files::{Paths, TrustStore};
use zetty_config::layout::{LayoutSource, TemplateCommand};
use zetty_config::seams::{NoEvents, Window};

/// A window that records each ask and says it was shown (or not).
struct TestWindow {
    shows: bool,
    asks: Mutex<Vec<(u64, WindowRequest)>>,
    asked: Mutex<mpsc::Sender<u64>>,
}

impl Window for TestWindow {
    fn ask(&self, ask: u64, request: &WindowRequest) -> bool {
        self.asks.lock().unwrap().push((ask, request.clone()));
        let _ = self.asked.lock().unwrap().send(ask);
        self.shows
    }
}

struct Opened {
    core: Arc<ConfigCore>,
    window: Arc<TestWindow>,
    asked: mpsc::Receiver<u64>,
    support: PathBuf,
    config: PathBuf,
    _dir: tempfile::TempDir,
}

fn open_with(shows: bool) -> Opened {
    let dir = tempfile::tempdir().unwrap();
    let (tx, asked) = mpsc::channel();
    let window = Arc::new(TestWindow {
        shows,
        asks: Mutex::new(vec![]),
        asked: Mutex::new(tx),
    });
    let paths = Paths {
        config_file: dir.path().join("config/zetty/config"),
        app_support: dir.path().join("support"),
        home: dir.path().into(),
    };
    let core = Arc::new(ConfigCore::open(
        paths.clone(),
        window.clone(),
        Arc::new(NoEvents),
    ));
    Opened {
        core,
        window,
        asked,
        support: paths.app_support,
        config: paths.config_file,
        _dir: dir,
    }
}

fn open() -> Opened {
    open_with(true)
}

fn commands() -> Vec<TemplateCommand> {
    vec![TemplateCommand {
        working_dir: ".".into(),
        command: "npm run dev".into(),
    }]
}

fn approve(source: LayoutSource) -> ConfigRequest {
    ConfigRequest::ApproveCommands {
        key: "/w".into(),
        project_name: "web".into(),
        source,
        commands: commands(),
    }
}

fn app() -> Context {
    Context {
        app: true,
        ..Context::default()
    }
}

/// Calls `request` where no ask is expected: an ask that comes anyway is
/// declined (so nothing hangs) and returned, for the test to fail on.
fn call_unasked(o: &Opened, request: ConfigRequest) -> (ConfigReply, Option<u64>) {
    std::thread::scope(|s| {
        let core = &o.core;
        let call = s.spawn(move || core.call(request));
        let asked = o.asked.recv_timeout(Duration::from_millis(300)).ok();
        if let Some(ask) = asked {
            o.core.call(ConfigRequest::WindowAnswer {
                ask,
                answer: WindowAnswer::Trust { run: false },
            });
        }
        (call.join().unwrap(), asked)
    })
}

#[test]
fn pure_requests_finish_while_every_file_service_is_locked() {
    let o = open();
    let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples");
    let pure_ones: Vec<ConfigRequest> = std::fs::read_dir(samples)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("config-request-")
        })
        .map(|p| {
            serde_json::from_str::<ConfigRequest>(&std::fs::read_to_string(p).unwrap()).unwrap()
        })
        .filter(ConfigRequest::is_pure)
        .collect();
    assert_eq!(pure_ones.len(), 9);
    let (locked, release) = (mpsc::channel(), mpsc::channel::<()>());
    std::thread::scope(|s| {
        let core = &o.core;
        s.spawn(move || {
            core.while_locked(|| {
                locked.0.send(()).unwrap();
                release.1.recv().unwrap();
            })
        });
        locked.1.recv().unwrap();
        for request in pure_ones {
            let started = Instant::now();
            let reply = o.core.call(request.clone());
            assert!(
                started.elapsed() < Duration::from_millis(100),
                "{request:?} waited"
            );
            assert!(
                !matches!(reply, ConfigReply::Error { .. }),
                "{request:?}: {reply:?}"
            );
        }
        release.0.send(()).unwrap();
    });
}

#[test]
fn a_service_request_on_the_pure_path_is_an_error() {
    let ConfigReply::Error { message } = pure(ConfigRequest::LoadConfig) else {
        panic!("answered")
    };
    assert!(message.starts_with("load_config"), "{message}");
    assert!(!ConfigRequest::LoadConfig.is_pure());
}

#[test]
fn an_approval_asks_the_window_once_and_waits_for_its_answer() {
    let o = open();
    std::thread::scope(|s| {
        let waiting = s.spawn(|| o.core.call(approve(LayoutSource::RepoFile)));
        let ask = o
            .asked
            .recv_timeout(Duration::from_secs(5))
            .expect("never asked");
        assert!(!waiting.is_finished(), "answered before the window did");
        let request = &o.window.asks.lock().unwrap()[0].1;
        assert_eq!(
            *request,
            WindowRequest::TrustCommands {
                project_name: "web".into(),
                commands: commands()
            }
        );
        let answer = ConfigRequest::WindowAnswer {
            ask,
            answer: WindowAnswer::Trust { run: true },
        };
        assert_eq!(o.core.call(answer), ConfigReply::Done);
        assert_eq!(waiting.join().unwrap(), ConfigReply::Approval { run: true });
    });
    assert!(
        TrustStore {
            dir: o.support.clone()
        }
        .load()
        .allows(&commands(), "/w")
    );
    // Remembered: the same commands run without asking.
    assert_eq!(
        call_unasked(&o, approve(LayoutSource::RepoFile)),
        (ConfigReply::Approval { run: true }, None)
    );
}

#[test]
fn a_declined_approval_is_not_remembered() {
    let o = open();
    for round in 1..=2 {
        std::thread::scope(|s| {
            let waiting = s.spawn(|| o.core.call(approve(LayoutSource::RepoFile)));
            let ask = o
                .asked
                .recv_timeout(Duration::from_secs(5))
                .expect("never asked");
            o.core.call(ConfigRequest::WindowAnswer {
                ask,
                answer: WindowAnswer::Trust { run: false },
            });
            assert_eq!(
                waiting.join().unwrap(),
                ConfigReply::Approval { run: false }
            );
        });
        assert_eq!(o.window.asks.lock().unwrap().len(), round);
    }
    assert!(
        !TrustStore {
            dir: o.support.clone()
        }
        .load()
        .allows(&commands(), "/w")
    );
}

#[test]
fn the_global_template_never_asks() {
    let o = open();
    assert_eq!(
        call_unasked(&o, approve(LayoutSource::GlobalDefault)),
        (ConfigReply::Approval { run: true }, None)
    );
}

#[test]
fn an_ask_the_window_cannot_show_is_declined() {
    let o = open_with(false);
    assert_eq!(
        o.core.call(approve(LayoutSource::RepoFile)),
        ConfigReply::Approval { run: false }
    );
}

#[test]
fn closing_the_core_declines_a_waiting_trust_ask() {
    let o = open();
    std::thread::scope(|s| {
        let waiting = s.spawn(|| o.core.call(approve(LayoutSource::RepoFile)));
        o.asked
            .recv_timeout(Duration::from_secs(5))
            .expect("never asked");
        o.core.shutdown();
        assert_eq!(
            waiting.join().unwrap(),
            ConfigReply::Approval { run: false }
        );
    });
    // Nothing new is asked once closed.
    assert_eq!(
        call_unasked(&o, approve(LayoutSource::RepoFile)),
        (ConfigReply::Approval { run: false }, None)
    );
}

fn load(core: &ConfigCore) -> (u64, zetty_config::app_config::AppConfig) {
    let ConfigReply::Config { snapshot } = core.call(ConfigRequest::LoadConfig) else {
        panic!("no snapshot")
    };
    (snapshot.seq, snapshot.config)
}

#[test]
fn load_config_writes_the_starter_file_when_there_is_none() {
    let o = open();
    assert!(!o.config.exists(), "written before it was asked for");
    load(&o.core);
    assert!(o.config.exists());
}

#[test]
fn a_stale_commit_says_stale() {
    let o = open();
    let (seq, config) = load(&o.core);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&o.config, "hibernate-after = 2h\n").unwrap();
    assert_eq!(
        o.core.call(ConfigRequest::CommitConfig { config, seq }),
        ConfigReply::Stale
    );
    assert_eq!(
        std::fs::read_to_string(&o.config).unwrap(),
        "hibernate-after = 2h\n"
    );
}

#[test]
fn set_values_refuses_a_key_that_needs_a_check() {
    let o = open();
    let set = |key: &str, value: &str| ConfigRequest::SetValues {
        values: vec![(key.into(), value.into())],
        context: app(),
    };
    let ConfigReply::Refused { message } = o.core.call(set("ghostty.font-size", "13")) else {
        panic!("set")
    };
    assert!(message.starts_with("ghostty.font-size"), "{message}");
    let ConfigReply::Config { snapshot } = o.core.call(set("hibernate-after", "15m")) else {
        panic!("refused")
    };
    assert_eq!(snapshot.config.hibernate_after, 900.0);
    let saved =
        zetty_config::app_config::AppConfig::parse(&std::fs::read_to_string(&o.config).unwrap());
    assert_eq!(saved.hibernate_after, 900.0);
}

#[test]
fn project_settings_are_saved_under_the_projects_key() {
    let o = open();
    let root = o._dir.path().join("web");
    std::fs::create_dir_all(&root).unwrap();
    let settings = zetty_config::project::ProjectSettings {
        color: Some("sky".into()),
        ..Default::default()
    };
    let save = ConfigRequest::SaveProjectSettings {
        root: format!("{}/", root.display()),
        is_home: false,
        settings: settings.clone(),
    };
    let ConfigReply::ProjectSettings { file } = o.core.call(save) else {
        panic!("not saved")
    };
    let key = zetty_config::files::canonical_key(root.to_str().unwrap(), Path::new("/"));
    assert_eq!(file.get(&key), Some(&settings));
    let home = ConfigRequest::SaveProjectSettings {
        root: "~".into(),
        is_home: true,
        settings: settings.clone(),
    };
    let ConfigReply::ProjectSettings { file } = o.core.call(home) else {
        panic!("not saved")
    };
    assert_eq!(file.get("@home"), Some(&settings));
}

#[test]
fn ghostty_lines_keep_terminal_lines_and_name_the_rest() {
    let o = open();
    let reply = o.core.call(ConfigRequest::GhosttyLines {
        text: "font-size = 15\n# a comment\nhibernate-after = 2h\nnonsense\n".into(),
    });
    let ConfigReply::GhosttyLines { directives, issues } = reply else {
        panic!("unexpected reply: {reply:?}");
    };
    assert_eq!(directives.len(), 1);
    assert_eq!(
        (directives[0].key.as_str(), directives[0].value.as_str()),
        ("font-size", "15")
    );
    assert_eq!(
        issues,
        vec![
            "hibernate-after is a Zetty setting, not a terminal one".to_string(),
            "expected key = value: \"nonsense\"".to_string(),
        ]
    );
}

#[test]
fn values_that_change_nothing_leave_the_file_alone() {
    let o = open();
    let set = || {
        o.core.call(ConfigRequest::SetValues {
            values: vec![("hibernate-after".into(), "2h".into())],
            context: app(),
        })
    };
    let ConfigReply::Config { snapshot: first } = set() else {
        panic!("not saved")
    };
    let written = std::fs::metadata(&o.config).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let ConfigReply::Config { snapshot: again } = set() else {
        panic!("not answered")
    };
    assert_eq!(again.seq, first.seq);
    let after = std::fs::metadata(&o.config).unwrap().modified().unwrap();
    assert_eq!(after, written);
}

/// A moved project's layout comes in its manifest, folders relative to the
/// project: they are made absolute here as a repo file's are, and a folder
/// the project no longer has opens at its root.
#[test]
fn a_template_is_resolved_against_its_root() {
    use zetty_config::layout::{LayoutTemplate, TemplateNode, TemplateTab};
    let o = open();
    let root = o._dir.path().join("web");
    std::fs::create_dir_all(root.join("api")).unwrap();
    let pane = |dir: &str| TemplateTab {
        root: TemplateNode::Pane {
            working_dir: dir.into(),
            command: Some("make".into()),
        },
    };
    let template = LayoutTemplate {
        schema_version: 1,
        tabs: vec![pane("."), pane("api"), pane("gone")],
    };
    let root_str = root.to_str().unwrap().to_owned();
    let reply = o.core.call(ConfigRequest::ResolveTemplate {
        template,
        root: root_str.clone(),
        source: LayoutSource::GlobalDefault,
    });
    let ConfigReply::LayoutResolved {
        resolved: Some(resolved),
        commands,
        ..
    } = reply
    else {
        panic!("unexpected reply: {reply:?}");
    };
    let dirs: Vec<String> = resolved
        .template
        .tabs
        .iter()
        .map(|tab| match &tab.root {
            TemplateNode::Pane { working_dir, .. } => working_dir.clone(),
            TemplateNode::Split { .. } => panic!("a split"),
        })
        .collect();
    assert_eq!(
        dirs,
        vec![
            root_str.clone(),
            format!("{root_str}/api"),
            root_str.clone()
        ]
    );
    assert_eq!(commands.len(), 3);
    let empty = o.core.call(ConfigRequest::ResolveTemplate {
        template: LayoutTemplate {
            schema_version: 1,
            tabs: vec![],
        },
        root: root_str,
        source: LayoutSource::GlobalDefault,
    });
    assert!(matches!(
        empty,
        ConfigReply::LayoutResolved { resolved: None, .. }
    ));
}

/// Clearing a layout in a repo that has no `.zetty/project.json` leaves the
/// repo alone, as the Swift clear did: no untracked file appears.
#[test]
fn clearing_a_layout_where_there_is_no_project_file_writes_nothing() {
    let o = open();
    let root = o._dir.path().join("plain");
    std::fs::create_dir_all(&root).unwrap();
    let reply = o.core.call(ConfigRequest::WriteRepoLayout {
        root: root.to_str().unwrap().into(),
        template: None,
    });
    assert!(
        matches!(reply, ConfigReply::Done),
        "unexpected reply: {reply:?}"
    );
    assert!(!root.join(".zetty").exists());
}
