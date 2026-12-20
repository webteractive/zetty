use zetty_model::{Dir, Edit, EditError, Id, Node, Owner, Workspace};

fn ws_with_tab() -> (Workspace, Id, Id, Id) {
    let mut ws = Workspace::default();
    let a = ws
        .apply(Edit::NewProject {
            name: "p".into(),
            root: "/tmp/p".into(),
            preserve: true,
            clone_source: None,
        })
        .unwrap();
    let project = a.project.unwrap();
    let a = ws
        .apply(Edit::NewTab {
            project,
            cwd: "/tmp/p".into(),
            owner: Owner::Server,
            account: None,
        })
        .unwrap();
    let pane = a.created[0].id;
    let tab = ws.find_pane(pane).unwrap().1.id;
    (ws, project, tab, pane)
}

#[test]
fn new_tab_creates_one_pane_with_a_session_name() {
    let (ws, _, _, pane) = ws_with_tab();
    let (_, _, p) = ws.find_pane(pane).unwrap();
    assert_eq!(p.session, format!("p-{}", &pane.to_string()[..12]));
    assert!(zetty_proto::valid_name(&p.session));
    assert_eq!(p.cwd, "/tmp/p");
    assert_eq!(ws.panes().count(), 1);
}

#[test]
fn split_then_close_promotes_the_sibling() {
    let (mut ws, _, tab, pane) = ws_with_tab();
    let a = ws
        .apply(Edit::Split {
            pane,
            dir: Dir::Vertical,
            cwd: "/tmp/q".into(),
            account: None,
        })
        .unwrap();
    let new = a.created[0].id;
    assert!(matches!(ws.tab(tab).unwrap().root, Node::Split { .. }));
    let a = ws.apply(Edit::ClosePane { pane }).unwrap();
    assert_eq!(a.removed[0].id, pane);
    match &ws.tab(tab).unwrap().root {
        Node::Pane(p) => assert_eq!(p.id, new),
        other => panic!("sibling not promoted: {other:?}"),
    }
}

#[test]
fn closing_the_last_pane_closes_the_tab() {
    let (mut ws, project, tab, pane) = ws_with_tab();
    ws.apply(Edit::ClosePane { pane }).unwrap();
    assert!(ws.tab(tab).is_none());
    assert!(ws.project(project).unwrap().tabs.is_empty());
}

#[test]
fn ratio_is_clamped() {
    let (mut ws, _, tab, pane) = ws_with_tab();
    ws.apply(Edit::Split {
        pane,
        dir: Dir::Horizontal,
        cwd: "/".into(),
        account: None,
    })
    .unwrap();
    ws.apply(Edit::SetRatio { pane, ratio: 2.0 }).unwrap();
    match &ws.tab(tab).unwrap().root {
        Node::Split { ratio, .. } => assert_eq!(*ratio, 0.95),
        other => panic!("{other:?}"),
    }
    assert!(
        ws.apply(Edit::SetRatio {
            pane,
            ratio: f64::NAN
        })
        .is_err()
    );
}

#[test]
fn hibernate_reports_every_pane_as_removed_and_wake_as_created() {
    let (mut ws, project, _, pane) = ws_with_tab();
    ws.apply(Edit::Split {
        pane,
        dir: Dir::Horizontal,
        cwd: "/".into(),
        account: None,
    })
    .unwrap();
    let a = ws
        .apply(Edit::SetHibernated {
            project,
            hibernated: true,
        })
        .unwrap();
    assert_eq!(a.removed.len(), 2);
    assert!(a.created.is_empty());
    assert!(ws.project(project).unwrap().hibernated);
    let a = ws
        .apply(Edit::SetHibernated {
            project,
            hibernated: false,
        })
        .unwrap();
    assert_eq!(a.created.len(), 2);
    // Hibernating twice changes nothing and reports nothing.
    ws.apply(Edit::SetHibernated {
        project,
        hibernated: true,
    })
    .unwrap();
    let a = ws
        .apply(Edit::SetHibernated {
            project,
            hibernated: true,
        })
        .unwrap();
    assert!(a.removed.is_empty());
}

#[test]
fn unknown_ids_are_errors_not_panics() {
    let (mut ws, _, _, _) = ws_with_tab();
    let nobody = Id::random();
    assert!(matches!(
        ws.apply(Edit::ClosePane { pane: nobody }),
        Err(EditError::NotFound(_))
    ));
    assert!(matches!(
        ws.apply(Edit::CloseTab { tab: nobody }),
        Err(EditError::NotFound(_))
    ));
    assert!(matches!(
        ws.apply(Edit::NewTab {
            project: nobody,
            cwd: "/".into(),
            owner: Owner::Server,
            account: None,
        }),
        Err(EditError::NotFound(_))
    ));
    let only = ws.panes().next().unwrap().2.id;
    assert!(
        matches!(
            ws.apply(Edit::SetRatio {
                pane: only,
                ratio: 0.5
            }),
            Err(EditError::NoSplit(_))
        ),
        "a pane with no split around it has no ratio"
    );
}

#[test]
fn seq_increases_once_per_successful_edit() {
    let (mut ws, project, _, pane) = ws_with_tab();
    let before = ws.seq;
    ws.apply(Edit::RenameProject {
        project,
        name: "q".into(),
    })
    .unwrap();
    assert_eq!(ws.seq, before + 1);
    let _ = ws.apply(Edit::ClosePane { pane: Id::random() });
    assert_eq!(ws.seq, before + 1);
    ws.apply(Edit::SetCwd {
        pane,
        cwd: "/x".into(),
    })
    .unwrap();
    assert_eq!(ws.seq, before + 2);
}

#[test]
fn panes_inherit_their_tabs_owner_on_split() {
    let mut ws = Workspace::default();
    let project = ws
        .apply(Edit::NewProject {
            name: "p".into(),
            root: "/".into(),
            preserve: false,
            clone_source: None,
        })
        .unwrap()
        .project
        .unwrap();
    let a = ws
        .apply(Edit::NewTab {
            project,
            cwd: "/".into(),
            owner: Owner::Client("tok".into()),
            account: None,
        })
        .unwrap();
    let a = ws
        .apply(Edit::Split {
            pane: a.created[0].id,
            dir: Dir::Vertical,
            cwd: "/".into(),
            account: None,
        })
        .unwrap();
    assert_eq!(a.created[0].owner, Owner::Client("tok".into()));
}

#[test]
fn json_round_trips() {
    let (mut ws, _, _, pane) = ws_with_tab();
    ws.apply(Edit::Split {
        pane,
        dir: Dir::Vertical,
        cwd: "/".into(),
        account: None,
    })
    .unwrap();
    let json = serde_json::to_string(&ws).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    assert_eq!(back, ws);
    let edit = Edit::ClosePane { pane };
    let ej = serde_json::to_string(&edit).unwrap();
    assert!(ej.contains("\"type\":\"close_pane\""), "{ej}");
    assert_eq!(serde_json::from_str::<Edit>(&ej).unwrap(), edit);
}

#[test]
fn break_moves_a_pane_to_a_new_tab() {
    let (mut ws, project, tab, pane) = ws_with_tab();
    // A tab's only pane has nowhere to break from.
    assert!(matches!(
        ws.apply(Edit::BreakPane { pane }),
        Err(EditError::Invalid(_))
    ));
    ws.apply(Edit::NewTab {
        project,
        cwd: "/tmp/p".into(),
        owner: Owner::Server,
        account: None,
    })
    .unwrap();
    let a = ws
        .apply(Edit::Split {
            pane,
            dir: Dir::Horizontal,
            cwd: "/tmp/q".into(),
            account: None,
        })
        .unwrap();
    let new = a.created[0].id;
    let seq = ws.seq;
    let a = ws.apply(Edit::BreakPane { pane: new }).unwrap();
    // The session goes on: nothing is started or ended.
    assert!(a.created.is_empty() && a.removed.is_empty());
    assert_eq!(ws.seq, seq + 1);
    let tabs = &ws.projects[0].tabs;
    assert_eq!(tabs.len(), 3);
    assert_eq!(tabs[0].id, tab, "the old tab keeps its place");
    assert!(matches!(&tabs[0].root, Node::Pane(p) if p.id == pane));
    assert!(
        matches!(&tabs[1].root, Node::Pane(p) if p.id == new && p.cwd == "/tmp/q"),
        "right after its own"
    );
}

/// The app's copy of a switched project knows nothing of the agent the
/// server saved for a pane; replacing the project must keep it, or the
/// agent is not resumed after a reboot.
#[test]
fn replace_project_keeps_each_panes_agent() {
    let (mut ws, project, _, pane) = ws_with_tab();
    let agent = zetty_model::agents::AgentInfo {
        harness: zetty_model::agents::Harness::Claude,
        session: "s-1".into(),
        cwd: None,
        config: None,
    };
    ws.apply(Edit::SetAgent {
        pane,
        agent: Some(agent.clone()),
    })
    .unwrap();
    let mut copy = ws.project(project).unwrap().clone();
    for p in copy.tabs[0].root.panes_mut() {
        p.agent = None;
        p.cwd = "/tmp/p/src".into();
    }
    let applied = ws.apply(Edit::ReplaceProject { project: copy }).unwrap();
    assert!(applied.created.is_empty() && applied.removed.is_empty());
    let (_, _, p) = ws.find_pane(pane).unwrap();
    assert_eq!(p.agent, Some(agent), "the server's agent survives");
    assert_eq!(p.cwd, "/tmp/p/src", "the app's layout wins");
}

/// A workspace with one split tab, as saved; `edit` changes its JSON first.
fn saved(edit: impl FnOnce(&mut serde_json::Value)) -> Workspace {
    let (mut ws, _, _, pane) = ws_with_tab();
    ws.apply(Edit::Split {
        pane,
        dir: Dir::Horizontal,
        cwd: "/tmp/p".into(),
        account: None,
    })
    .unwrap();
    let mut v = serde_json::to_value(&ws).unwrap();
    edit(&mut v);
    serde_json::from_value(v).unwrap()
}

#[test]
fn a_sound_workspace_passes_its_check() {
    assert_eq!(saved(|_| {}).validate(), Ok(()));
}

#[test]
fn a_pane_whose_session_is_not_its_own_fails_the_check() {
    // Its session name is what the server starts, probes and ends: one
    // edited in by hand could name any session, or none a holder takes.
    let mut ws = saved(|v| {
        v["projects"][0]["tabs"][0]["root"]["split"]["first"]["pane"]["session"] = "../evil".into()
    });
    assert!(ws.validate().is_err());
}

#[test]
fn an_id_used_twice_fails_the_check() {
    let mut ws = saved(|v| {
        let first = v["projects"][0]["tabs"][0]["root"]["split"]["first"]["pane"].clone();
        v["projects"][0]["tabs"][0]["root"]["split"]["second"]["pane"] = first;
    });
    assert!(ws.validate().is_err());
}

#[test]
fn a_ratio_out_of_range_is_brought_into_it() {
    let mut ws = saved(|v| v["projects"][0]["tabs"][0]["root"]["split"]["ratio"] = 7.0.into());
    assert_eq!(ws.validate(), Ok(()));
    match &ws.projects[0].tabs[0].root {
        Node::Split { ratio, .. } => assert!(*ratio <= zetty_model::RATIO_MAX),
        other => panic!("{other:?}"),
    }
}

/// Splits one inside another: a saved workspace must stay within what
/// serde_json reads back (128 levels), or the next start sets it aside.
#[test]
fn splits_nest_only_as_deep_as_a_saved_workspace_reads_back() {
    let (mut ws, _, _, mut pane) = ws_with_tab();
    let split = |ws: &mut Workspace, pane| {
        ws.apply(Edit::Split {
            pane,
            dir: Dir::Vertical,
            cwd: "/tmp".into(),
            account: None,
        })
    };
    for _ in 0..zetty_model::MAX_SPLIT_DEPTH {
        pane = split(&mut ws, pane).unwrap().created[0].id;
    }
    let e = split(&mut ws, pane).unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
    let saved = serde_json::to_string(&ws).unwrap();
    let back: Workspace = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        back.projects[0].tabs[0].root.panes().len(),
        zetty_model::MAX_SPLIT_DEPTH + 1
    );
}

/// A project brought in nested deeper than a split can make is refused.
#[test]
fn an_import_nested_too_deep_is_refused() {
    let (mut ws, project, _, mut pane) = ws_with_tab();
    for _ in 0..zetty_model::MAX_SPLIT_DEPTH {
        pane = ws
            .apply(Edit::Split {
                pane,
                dir: Dir::Vertical,
                cwd: "/tmp".into(),
                account: None,
            })
            .unwrap()
            .created[0]
            .id;
    }
    let mut deep = ws
        .projects
        .iter()
        .find(|p| p.id == project)
        .unwrap()
        .clone();
    let root = deep.tabs[0].root.clone();
    let extra = match &root {
        Node::Split { second, .. } => second.panes()[0].clone(),
        Node::Pane(p) => p.clone(),
    };
    let mut other = extra.clone();
    other.id = Id::random();
    other.session = format!("p-{}", &other.id.to_string()[..12]);
    // One more level, around the whole tree.
    deep.tabs[0].root = Node::Split {
        dir: Dir::Horizontal,
        ratio: 0.5,
        first: Box::new(root),
        second: Box::new(Node::Pane(other)),
    };
    let e = ws
        .apply(Edit::ReplaceProject { project: deep })
        .unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
}
