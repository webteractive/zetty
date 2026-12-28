use std::time::Duration;

use zetty_agent_core::seams::{Clock, Pane};
use zetty_agent_core::testing::{FakeClock, ScriptedPane};

#[test]
fn a_scripted_pane_replays_its_screens_and_records_keys() {
    let p = ScriptedPane::new(vec!["a", "b"]);
    assert_eq!(p.screen().unwrap(), "a");
    assert_eq!(p.screen().unwrap(), "b");
    // The last screen repeats.
    assert_eq!(p.screen().unwrap(), "b");
    p.send(b"x").unwrap();
    assert_eq!(p.sent(), vec![b"x".to_vec()]);
}

#[test]
fn a_fake_clock_moves_only_when_slept() {
    let c = FakeClock::at(100.0);
    assert_eq!(c.now(), 100.0);
    c.sleep(Duration::from_millis(1500));
    assert_eq!(c.now(), 101.5);
}
