use zetty_proto::{
    Frame, MAX_FRAME, Msg, ProtoError, negotiate, read_frame, valid_name, write_frame,
};

fn encode(f: &Frame) -> Vec<u8> {
    let mut out = Vec::new();
    write_frame(&mut out, f).unwrap();
    out
}

#[test]
fn frames_round_trip() {
    let frames = [
        Frame::Control(Msg::Hello {
            min: 1,
            max: 1,
            client: "t".into(),
        }),
        Frame::Output(vec![0, 1, 0x1c, 255]),
        Frame::Input(vec![]),
    ];
    for f in frames {
        let bytes = encode(&f);
        let back = read_frame(&mut &bytes[..]).unwrap().unwrap();
        assert_eq!(back, f);
    }
}

#[test]
fn eof_between_frames_is_none() {
    assert!(read_frame(&mut &[][..]).unwrap().is_none());
}

#[test]
fn eof_inside_a_frame_is_truncated() {
    let bytes = encode(&Frame::Output(b"hello".to_vec()));
    let err = read_frame(&mut &bytes[..3]).unwrap_err();
    assert!(matches!(err, ProtoError::Truncated), "{err:?}");
    let err = read_frame(&mut &bytes[..bytes.len() - 1]).unwrap_err();
    assert!(matches!(err, ProtoError::Truncated), "{err:?}");
}

#[test]
fn oversize_length_is_refused_before_allocating() {
    let len = (MAX_FRAME as u32) + 1;
    let mut bytes = len.to_be_bytes().to_vec();
    bytes.push(1);
    let err = read_frame(&mut &bytes[..]).unwrap_err();
    assert!(
        matches!(err, ProtoError::TooLarge(n) if n == MAX_FRAME + 1),
        "{err:?}"
    );
}

#[test]
fn unknown_kind_is_refused() {
    let bytes = [0u8, 0, 0, 1, 9];
    let err = read_frame(&mut &bytes[..]).unwrap_err();
    assert!(matches!(err, ProtoError::BadKind(9)), "{err:?}");
}

#[test]
fn negotiation_picks_highest_common() {
    assert_eq!(negotiate(1, 5).unwrap(), 1);
}

#[test]
fn negotiation_refuses_disjoint_ranges() {
    assert!(matches!(
        negotiate(2, 3),
        Err(Msg::Refuse { min: 1, max: 1, .. })
    ));
}

#[test]
fn names_reject_paths_and_dots() {
    let long = "x".repeat(65);
    for n in ["", ".", "..", "a/b", "../x", "a b", long.as_str()] {
        assert!(!valid_name(n), "{n:?} accepted");
    }
    assert!(valid_name("zetty-1a2b3c4d"));
    assert!(valid_name(&"x".repeat(64)));
}

#[test]
fn msg_json_is_snake_case_tagged() {
    assert_eq!(
        serde_json::to_string(&Msg::Info).unwrap(),
        r#"{"type":"info"}"#
    );
}

#[test]
fn a_message_for_a_named_session_wraps_the_holder_message() {
    let m = Msg::To {
        name: "s1".into(),
        msg: Box::new(Msg::Capture { vt: false }),
    };
    let json = serde_json::to_string(&m).unwrap();
    assert_eq!(
        json,
        r#"{"type":"to","name":"s1","msg":{"type":"capture","vt":false}}"#
    );
    assert_eq!(serde_json::from_str::<Msg>(&json).unwrap(), m);
}

#[test]
fn supported_is_this_and_the_previous_version() {
    use zetty_proto::supported;
    assert_eq!(supported(1), 1..=1);
    assert_eq!(supported(2), 1..=2);
    assert_eq!(supported(7), 6..=7);
    assert_eq!(zetty_proto::SUPPORTED, supported(zetty_proto::PROTOCOL));
}

#[test]
fn one_version_apart_agree_on_the_lower() {
    use zetty_proto::{negotiate_with, supported};
    // A server at 3 and a client at 2, either way round.
    assert_eq!(negotiate_with(&supported(3), 1, 2).unwrap(), 2);
    assert_eq!(negotiate_with(&supported(2), 2, 3).unwrap(), 2);
}

#[test]
fn two_apart_are_refused_with_both_ranges() {
    use zetty_proto::{negotiate_with, supported};
    match negotiate_with(&supported(4), 1, 2) {
        Err(Msg::Refuse {
            min: 3,
            max: 4,
            reason,
        }) => {
            assert!(
                reason.contains("1..=2") && reason.contains("3..=4"),
                "{reason}"
            )
        }
        other => panic!("{other:?}"),
    }
}

/// Holders outlive the builds that started them, so whoever greets one
/// offers every version since the first: a supervisor two bumps on still
/// reaches a holder from before both.
#[test]
fn a_holder_from_two_bumps_back_is_still_reached() {
    use zetty_proto::{HOLDERS, PROTOCOL, holder_window, negotiate_with, supported};
    let old_holder = supported(1);
    let hello = holder_window(3);
    assert_eq!(
        negotiate_with(&old_holder, *hello.start(), *hello.end()),
        Ok(1)
    );
    let peers = supported(3);
    assert!(negotiate_with(&old_holder, *peers.start(), *peers.end()).is_err());
    assert_eq!(HOLDERS, holder_window(PROTOCOL));
}

#[test]
fn a_device_waiting_for_its_admin_says_so() {
    let info = zetty_proto::TailnetInfo {
        state: "NeedsMachineAuth".into(),
        ..Default::default()
    };
    assert_eq!(
        info.describe(),
        "waiting for your tailnet's admin to approve this device"
    );
}

// The agent core's additions: each new message round-trips, and an older
// client's Busy (no `hibernating`) still reads.
#[test]
fn agent_core_messages_round_trip() {
    for m in [
        Msg::Busy {
            panes: vec!["0123456789abcdef0123456789abcdef".into()],
            hibernating: true,
        },
        Msg::AgentAttention {
            pane: "0123456789abcdef0123456789abcdef".into(),
            raised: false,
            finished: true,
        },
        Msg::RestartAgent {
            pane: "p".into(),
            force: false,
            keep_input: false,
        },
        Msg::Handoff {
            pane: "p".into(),
            to: Some("codex".into()),
            asking: true,
            force: false,
            cancel: false,
            brief_only: true,
        },
        Msg::HandoffAsked {
            prompt: "Write a handoff brief".into(),
        },
        Msg::HandoffStarted,
        Msg::WakePane {
            project: "p".into(),
            pane: "q".into(),
            start: "handoff:q".into(),
        },
        Msg::DeleteHandoff { pane: "q".into() },
        Msg::GetHandoffs {
            project: "p".into(),
        },
        Msg::HandoffList {
            records: vec![serde_json::json!({"surface": "q"})],
        },
        Msg::SetSettings {
            values: [("hibernate-after".to_owned(), "2h".to_owned())].into(),
        },
        Msg::GetSettings,
        Msg::OwnHibernation,
        Msg::Handoffs {
            panes: [("p".to_owned(), "writing".to_owned())].into(),
        },
        Msg::Scratch {
            owner: Some("t".into()),
        },
        Msg::ScratchMade {
            project: "p".into(),
            pane: "q".into(),
        },
        Msg::ScratchClear { force: true },
        Msg::Settings {
            values: [("preserve-sessions".to_owned(), "true".to_owned())].into(),
            app: true,
            from_file: true,
        },
        Msg::AppUse {
            on_screen: vec!["p".into()],
            used: vec!["q".into()],
        },
        Msg::HandoffCancelled,
        Msg::AgentJob {
            pane: "p".into(),
            job: zetty_proto::AgentJobKind::Restart,
            phase: zetty_proto::JobPhase::Finished,
            finish: Some("back".into()),
            message: None,
        },
    ] {
        let bytes = encode(&Frame::Control(m.clone()));
        assert_eq!(
            read_frame(&mut &bytes[..]).unwrap().unwrap(),
            Frame::Control(m)
        );
    }
    let old: Msg = serde_json::from_str(r#"{"type":"busy","panes":[]}"#).unwrap();
    assert_eq!(
        old,
        Msg::Busy {
            panes: vec![],
            hibernating: false
        }
    );
    // An older client's restart keeps what the box holds.
    let old: Msg = serde_json::from_str(r#"{"type":"restart_agent","pane":"p"}"#).unwrap();
    assert!(matches!(
        old,
        Msg::RestartAgent {
            keep_input: true,
            force: false,
            ..
        }
    ));
    let old: Msg = serde_json::from_str(r#"{"type":"handoff","pane":"p"}"#).unwrap();
    assert!(matches!(
        old,
        Msg::Handoff {
            to: None,
            brief_only: false,
            ..
        }
    ));
    let at: Msg = serde_json::from_str(
        r#"{"type":"agent_attention","pane":"p","raised":true,"finished":false}"#,
    )
    .unwrap();
    assert!(matches!(at, Msg::AgentAttention { raised: true, .. }));
}

/// An older zettyd's `Settings` has no `from_file`.
#[test]
fn settings_without_from_file_decodes_as_false() {
    let old: Msg = serde_json::from_str(r#"{"type":"settings","values":{},"app":true}"#).unwrap();
    assert_eq!(
        old,
        Msg::Settings {
            values: Default::default(),
            app: true,
            from_file: false
        }
    );
}
