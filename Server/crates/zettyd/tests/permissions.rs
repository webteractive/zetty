//! The holder's grants, read through the server. No test asks for a real
//! grant: that would prompt on the machine running them.

mod common;

use common::{Server, server_dir};
use zetty_proto::{ErrorCode, Msg};

#[test]
fn get_permissions_answers_three_grants() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    match s.conn().request(Msg::GetPermissions).unwrap() {
        Msg::Permissions { report } => {
            let kinds: Vec<_> = report["grants"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["kind"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(kinds, ["full_disk", "accessibility", "screen_recording"]);
            assert_eq!(report["supported"], cfg!(target_os = "macos"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_request_for_an_unknown_kind_is_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    match s
        .conn()
        .request(Msg::RequestPermission {
            kind: "bogus".into(),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::BadName),
        other => panic!("{other:?}"),
    }
}

/// Only this machine may make a prompt appear on its screen: a request
/// through the SSH relay (or a tailnet peer) is refused before any holder
/// starts. The kind is bogus so nothing could prompt even before the fix.
#[test]
fn a_request_from_elsewhere_is_refused() {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    use zetty_proto::{Frame, write_frame};
    use zettyd::client::Conn;
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut raw = UnixStream::connect(s.socket()).unwrap();
    write_frame(&mut raw, &Frame::Control(Msg::Relayed)).unwrap();
    let mut c = Conn::over(raw, "test", Duration::from_secs(5)).unwrap();
    match c
        .request(Msg::RequestPermission {
            kind: "bogus".into(),
        })
        .unwrap()
    {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::Refused, "{message}");
            assert!(message.contains("this machine"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}
