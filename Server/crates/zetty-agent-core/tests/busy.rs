//! The busy gate a destructive CLI request passes (the app's `BusyPaneGate`
//! and `HibernationEligibility.handsOffQuietly`).

use zetty_agent_core::busy::{BusyPane, UNREADABLE, agent_mid_turn, hands_off_quietly, refusal};
use zetty_agent_core::foreground::PaneForeground;
use zetty_model::agents::AgentState;

fn busy(pane: &str, command: &str) -> BusyPane {
    BusyPane {
        pane: pane.into(),
        command: command.into(),
    }
}

#[test]
fn busy_panes_are_refused_with_their_ids_and_the_way_out() {
    assert_eq!(
        refusal(
            &[busy("1e3aebe3", "claude"), busy("ab12cd34", "node")],
            false
        )
        .as_deref(),
        Some(
            "2 busy panes: 1e3aebe3 (claude), ab12cd34 (node) — pass --force to close them anyway"
        )
    );
}

#[test]
fn one_busy_pane_reads_in_the_singular() {
    assert_eq!(
        refusal(&[busy("1e3aebe3", "claude")], false).as_deref(),
        Some("1 busy pane: 1e3aebe3 (claude) — pass --force to close it anyway")
    );
}

#[test]
fn force_or_nothing_busy_proceeds() {
    assert_eq!(refusal(&[busy("1e3aebe3", "claude")], true), None);
    assert_eq!(refusal(&[], false), None);
}

#[test]
fn the_other_refusals_say_what_to_pass() {
    assert_eq!(
        UNREADABLE,
        "could not read what is running in the panes — pass --force to close them anyway"
    );
    assert_eq!(
        agent_mid_turn("1e3aebe3"),
        "the agent in pane 1e3aebe3 is running a turn — pass --force to restart it anyway"
    );
}

fn tool(name: &str) -> PaneForeground {
    PaneForeground::Tool {
        name: name.into(),
        pid: 1,
    }
}

// An idle Claude is not busy: its conversation is handed off, not lost.
#[test]
fn a_requested_hibernate_ends_an_idle_claude_without_asking() {
    assert!(hands_off_quietly(
        &tool("claude"),
        Some(AgentState::Idle),
        false
    ));
    assert!(hands_off_quietly(
        &tool("claude"),
        Some(AgentState::NeedsAttention),
        false
    ));
}

#[test]
fn a_requested_hibernate_still_asks_about_anything_else() {
    assert!(!hands_off_quietly(
        &tool("claude"),
        Some(AgentState::Running),
        false
    ));
    assert!(!hands_off_quietly(&tool("claude"), None, false));
    assert!(!hands_off_quietly(
        &tool("claude"),
        Some(AgentState::Idle),
        true
    ));
    // Codex's one hook is turn ended, so idle is all it ever says.
    assert!(!hands_off_quietly(
        &tool("codex"),
        Some(AgentState::Idle),
        false
    ));
    assert!(!hands_off_quietly(
        &tool("sleep"),
        Some(AgentState::Idle),
        false
    ));
    assert!(!hands_off_quietly(
        &PaneForeground::Shell,
        Some(AgentState::Idle),
        false
    ));
    assert!(!hands_off_quietly(
        &PaneForeground::Unknown,
        Some(AgentState::Idle),
        false
    ));
}
