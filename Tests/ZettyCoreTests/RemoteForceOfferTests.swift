import Foundation
import Testing
@testable import ZettyCore

/// A refusal from another Mac that would go if forced is offered back to the
/// person as a "do it anyway?" sheet. These pin the parser to the wording
/// `BusyPaneGate` writes, so the two can only change together.

@Test func busyRefusalRoundTrips() {
    let busy = [BusyPaneGate.BusyPane(pane: "ab12cd34", command: "vim")]
    let message = BusyPaneGate.refusal(busy: busy, force: false)!
    #expect(BusyPaneGate.forceOffer(in: message) == .busy(busy))
    #expect(BusyPaneGate.forceOffer(in: "mini: " + message) == .busy(busy))
}

@Test func busyRefusalListsEveryNamedPane() {
    let busy = [BusyPaneGate.BusyPane(pane: "ab12cd34", command: "vim"),
                BusyPaneGate.BusyPane(pane: "ef56ab78", command: "npm run dev")]
    let message = "mini: " + BusyPaneGate.refusal(busy: busy, force: false)!
    #expect(BusyPaneGate.forceOffer(in: message) == .busy(busy))
}

@Test func midTurnAndUnreadableAreOffers() {
    #expect(BusyPaneGate.agentMidTurn(pane: "ab12cd34")
            == "the agent in pane ab12cd34 is running a turn — pass --force to restart it anyway")
    #expect(BusyPaneGate.forceOffer(in: "mini: " + BusyPaneGate.agentMidTurn(pane: "ab12cd34"))
            == .agentMidTurn(pane: "ab12cd34"))
    #expect(BusyPaneGate.forceOffer(in: "mini: " + BusyPaneGate.unreadable) == .unreadable)
}

@Test func otherErrorsAreNotOffers() {
    #expect(BusyPaneGate.forceOffer(in: "mini: pane ab12cd34 not found") == nil)
    #expect(BusyPaneGate.forceOffer(in: "the link to mini dropped after the command was sent; it may still have "
                                    + "run there (check with zetty remote run mini status)") == nil)
    #expect(BusyPaneGate.forceOffer(in: "mini: 2 busy panes: nonsense — pass --force to close them anyway") == nil)
}

/// Machines saved before the field existed read as not taking commands
/// until their next hello says otherwise.
@Test func takesCommandsDefaultsToFalseForSavedMachines() throws {
    let saved = RemoteMachine(stableID: "m1", name: "mini", state: .online, lastSeen: nil, workspace: nil)
    var object = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(saved)) as? [String: Any])
    object.removeValue(forKey: "takesCommands")
    object.removeValue(forKey: "offersCommands")
    let machine = try JSONDecoder().decode(RemoteMachine.self, from: JSONSerialization.data(withJSONObject: object))
    #expect(machine.takesCommands == false)
    var told = machine
    told.takesCommands = true
    let back = try JSONDecoder().decode(RemoteMachine.self, from: JSONEncoder().encode(told))
    #expect(back.takesCommands)
}

/// The machine's name is stripped exactly, so a name holding ": " still
/// gets its sheet.
@Test func aMachineNameWithAColonStillOffers() {
    let busy = [BusyPaneGate.BusyPane(pane: "ab12cd34", command: "vim")]
    let message = "Studio: M2: " + BusyPaneGate.refusal(busy: busy, force: false)!
    #expect(BusyPaneGate.forceOffer(in: message, machineName: "Studio: M2") == .busy(busy))
    #expect(BusyPaneGate.forceOffer(in: "Studio: M2: " + BusyPaneGate.unreadable, machineName: "Studio: M2") == .unreadable)
}

/// zettyd declines a server pane's restart and its handoff mid-turn in two
/// wordings (the core's `restart` and `pane_handoff`); the gutter reads
/// either as "ask to interrupt", not an error (final review, Important 6).
@Test func bothMidTurnWordingsReadAsDeclined() {
    let pane = "1a2b3c4d"
    #expect(BusyPaneGate.isMidTurn(BusyPaneGate.agentMidTurn(pane: pane), pane: pane))
    #expect(BusyPaneGate.isMidTurn(
        "the agent in pane 1a2b3c4d is running a turn — pass --force to interrupt it and hand off", pane: pane))
    #expect(!BusyPaneGate.isMidTurn(
        "the agent in pane 99999999 is running a turn — pass --force to restart it anyway", pane: pane))
    #expect(!BusyPaneGate.isMidTurn("This pane's agent is restarting.", pane: pane))
}
