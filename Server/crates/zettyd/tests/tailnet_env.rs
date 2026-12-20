//! The node's setup leaves the process's environment as it was, so nothing
//! started from it (a server's holders, the app's own panes) inherits the
//! node's Tailscale tuning. One test in its own process: it sets variables.
#![cfg(feature = "tailnet")]

use std::ffi::OsString;

#[test]
fn the_node_setup_leaves_the_process_environment_as_it_was() {
    // SAFETY: the only test in this binary; no other thread reads the
    // environment yet.
    unsafe {
        std::env::set_var("TS_NETSTACK_KEEPALIVE_IDLE", "1m");
        std::env::remove_var("TS_NETSTACK_KEEPALIVE_INTERVAL");
        std::env::remove_var("TS_NO_LOGS_NO_SUPPORT");
    }
    zettyd::tailnet::prepare_env();
    assert_eq!(
        std::env::var_os("TS_NETSTACK_KEEPALIVE_IDLE"),
        Some(OsString::from("1m"))
    );
    assert_eq!(std::env::var_os("TS_NETSTACK_KEEPALIVE_INTERVAL"), None);
    assert_eq!(std::env::var_os("TS_NO_LOGS_NO_SUPPORT"), None);
}
