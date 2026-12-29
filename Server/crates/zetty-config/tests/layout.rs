//! Twins of the app's LayoutTemplateTests (their TabList halves stay with
//! TabList until slice 3), and the template file Swift wrote.

mod common;

use common::fixture;
use zetty_config::json::to_swift_pretty;
use zetty_config::layout::{
    LayoutSource, LayoutTemplate, ResolvedLayout, TemplateNode, TemplateTab, capture, resolve_dirs,
    status_line,
};

fn pane(dir: &str, command: Option<&str>) -> TemplateNode {
    TemplateNode::Pane {
        working_dir: dir.into(),
        command: command.map(str::to_owned),
    }
}

fn split(direction: &str, ratio: f64, first: TemplateNode, second: TemplateNode) -> TemplateNode {
    TemplateNode::Split {
        direction: direction.into(),
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

fn sample() -> LayoutTemplate {
    LayoutTemplate {
        schema_version: 1,
        tabs: vec![
            TemplateTab {
                root: split(
                    "horizontal",
                    0.6,
                    pane(".", Some("claude")),
                    split(
                        "vertical",
                        0.5,
                        pane("api", Some("npm run dev")),
                        pane("logs", None),
                    ),
                ),
            },
            TemplateTab {
                root: pane("docs", None),
            },
        ],
    }
}

#[test]
fn layout_template_round_trips_through_json() {
    let t = sample();
    let back: LayoutTemplate = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
    assert_eq!(back, t);
}

#[test]
fn template_node_uses_readable_type_discriminator() {
    let json = serde_json::to_string(&pane(".", Some("ls"))).unwrap();
    assert!(json.contains(r#""type":"pane""#), "{json}");
}

/// What the app's `tabList(rootPath:)` gives each pane: "." is the root, a
/// folder that exists is kept, a missing one falls back to the root.
#[test]
fn resolve_dirs_makes_cwds_absolute_and_falls_back_to_the_root() {
    let resolved = resolve_dirs(&sample(), "/r", &|p| p == "/r/api").unwrap();
    let expected = LayoutTemplate {
        schema_version: 1,
        tabs: vec![
            TemplateTab {
                root: split(
                    "horizontal",
                    0.6,
                    pane("/r", Some("claude")),
                    split(
                        "vertical",
                        0.5,
                        pane("/r/api", Some("npm run dev")),
                        pane("/r", None),
                    ),
                ),
            },
            TemplateTab {
                root: pane("/r", None),
            },
        ],
    };
    assert_eq!(resolved, expected);
    // An absolute folder stays when it exists; a root with a trailing slash joins cleanly.
    let t = LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: pane("/abs", None),
        }],
    };
    assert_eq!(
        resolve_dirs(&t, "/r", &|p| p == "/abs").unwrap().tabs[0].root,
        pane("/abs", None)
    );
    // The root is used as given (the app's rule); a folder joins it with one slash.
    let slashed = resolve_dirs(&sample(), "/r/", &|p| p == "/r/api").unwrap();
    assert_eq!(slashed.tabs[1].root, pane("/r/", None));
    let TemplateNode::Split { second, .. } = &slashed.tabs[0].root else {
        panic!("a split")
    };
    let TemplateNode::Split { first, .. } = &**second else {
        panic!("a split")
    };
    assert_eq!(**first, pane("/r/api", Some("npm run dev")));
}

#[test]
fn an_empty_template_resolves_to_none() {
    let empty = LayoutTemplate {
        schema_version: 1,
        tabs: vec![],
    };
    assert_eq!(resolve_dirs(&empty, "/tmp", &|_| true), None);
}

#[test]
fn capture_makes_cwds_relative_and_round_trips() {
    let absolute = resolve_dirs(&sample(), "/r", &|_| true).unwrap();
    assert_eq!(capture(&absolute, "/r"), sample());
    // Out of the root stays absolute rather than being faked relative.
    let foreign = LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: pane("/usr/local", None),
        }],
    };
    assert_eq!(
        capture(&foreign, "/r").tabs[0].root,
        pane("/usr/local", None)
    );
    // A sibling that only shares the root's name as a prefix is not inside it.
    let sibling = LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: pane("/rx/a", None),
        }],
    };
    assert_eq!(capture(&sibling, "/r").tabs[0].root, pane("/rx/a", None));
}

#[test]
fn a_template_swift_wrote_round_trips_byte_for_byte() {
    let written = fixture("json/layout-template.json");
    for input in [fixture("json/layout-template.input.json"), written.clone()] {
        let t: LayoutTemplate = serde_json::from_str(&input).unwrap();
        assert_eq!(to_swift_pretty(&serde_json::to_value(&t).unwrap()), written);
    }
}

#[test]
fn a_node_the_app_could_not_read_is_refused() {
    for bad in [
        r#"{"type":"tab"}"#,
        r#"{"workingDir":"."}"#,
        r#"{"type":"split","direction":"diagonal","first":{"type":"pane"},"second":{"type":"pane"}}"#,
        r#"{"type":"split","direction":"vertical","first":{"type":"pane"}}"#,
    ] {
        assert!(serde_json::from_str::<TemplateNode>(bad).is_err(), "{bad}");
    }
    // What the app fills in: a pane's folder is the root, a split's ratio half.
    let node: TemplateNode = serde_json::from_str(
        r#"{"type":"split","direction":"vertical","first":{"type":"pane"},"second":{"type":"pane","command":null}}"#,
    )
    .unwrap();
    assert_eq!(
        node,
        split("vertical", 0.5, pane(".", None), pane(".", None))
    );
    let t: LayoutTemplate = serde_json::from_str("{}").unwrap();
    assert_eq!(
        t,
        LayoutTemplate {
            schema_version: 1,
            tabs: vec![]
        }
    );
}

#[test]
fn the_status_line_counts_tabs() {
    let one = LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: pane(".", None),
        }],
    };
    let repo = ResolvedLayout {
        template: sample(),
        source: LayoutSource::RepoFile,
    };
    let global = ResolvedLayout {
        template: one,
        source: LayoutSource::GlobalDefault,
    };
    assert_eq!(status_line(Some(&repo)), "Repo file — 2 tabs");
    assert_eq!(status_line(Some(&global)), "Global default — 1 tab");
    assert_eq!(status_line(None), "None");
}
