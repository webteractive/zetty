//! `scratch` and `scratch-clear` run on the server: no app needed.

mod common;

use common::*;

#[test]
fn a_cli_scratch_pane_needs_no_app() {
    let s = plain();
    let pane = ok(s.run(&["scratch"]));
    let pane = pane.trim();
    assert_eq!(pane.len(), 8, "the pane's short id: {pane:?}");
    let status = ok(s.run(&["status", "--json"]));
    assert!(status.contains(pane), "{status}");
    assert!(status.contains("\"scratch\""), "{status}");
    assert_eq!(ok(s.run(&["scratch-clear"])), "cleared\n");
    let status = ok(s.run(&["status", "--json"]));
    assert!(!status.contains(pane), "{status}");
}
