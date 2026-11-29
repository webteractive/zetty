import AppKit
import ZettyCore

/// Editing another Mac's shown project from the window (phase 4): the
/// window's own controls send `zetty remote run`'s requests to that Mac. The
/// view changes only when that Mac's next snapshot shows the result
/// (`RemoteEditTracker`); nothing here edits the local workspace.
extension TerminalViewController {

    /// The structural key or menu command, aimed at the shown remote pane.
    func performRemote(command: RemoteViewCommand) {
        guard let action = remoteAction(command) else { NSSound.beep(); return }
        performRemoteEdit(action)
    }

    /// A remote tab's ×, or ⇧⌘W on the shown one.
    func closeRemoteTab(at index: Int) {
        guard let tabs = shownRemoteProject?.shownProject?.tabs, tabs.indices.contains(index),
              let first = tabs[index].panes.first else { NSSound.beep(); return }
        performRemoteEdit(.closeTab(pane: first.id))
    }

    /// Sends `action` to the shown project's Mac.
    func performRemoteEdit(_ action: RemoteViewAction) {
        guard let target = shownRemoteProject?.shownTarget else { NSSound.beep(); return }
        performRemoteEdit(action, on: target, force: false)
    }

    /// Sends `action` to `target`, captured when the edit was made: refused
    /// here with a hint when that Mac can't take it or the project is gone,
    /// dropped with a beep when the same target is still pending, and
    /// otherwise sent in order on that Mac's queue. A forced resend from a
    /// sheet comes back here with the same target, whatever shows by then.
    func performRemoteEdit(_ action: RemoteViewAction, on target: RemoteEditTarget, force: Bool) {
        guard let remote = remoteProjectForAnswers else { NSSound.beep(); return }
        let machine: RemoteMachine
        let project: StatusSnapshot.Project
        switch RemoteViewEdit.current(target, in: remoteMachines) {
        case .success(let found): (machine, project) = found
        case .failure(let refusal):
            NSSound.beep()
            remoteNotice(refusal.message)
            return
        }
        if let reason = RemoteViewEdit.unavailableReason(action, machine: machine, project: project.name) {
            NSSound.beep()
            remoteNotice(reason)
            return
        }
        guard let begun = remote.beginEdit(action, key: target.trackerKey, project: project) else {
            NSSound.beep()
            return
        }
        guard let runner = remoteCommandRunner else {
            remote.editAnswered(key: begun.key, mark: begun.mark,
                                response: .error("Zetty isn't ready to send commands yet; try again"))
            return
        }
        let request = RemoteViewEdit.request(action, project: project.name, force: force)
        let names = (machine: machine.name, project: project.name)
        let answered = AnswerFlag()
        let ahead = remoteEditSender.send(request, to: machine.stableID, runner: runner) { [weak self] response in
            answered.isSet = true
            guard let self, let remote = self.remoteProjectForAnswers else { return }
            remote.editAnswered(key: begun.key, mark: begun.mark, response: response)
            guard case .error(let message) = response else { return }
            if let offer = BusyPaneGate.forceOffer(in: message, machineName: names.machine) {
                self.offerForce(offer, for: action, on: target, machine: names.machine, project: names.project)
            } else {
                self.remoteNotice(message)
            }
        }
        // A dropped link holds this one back until that answer times out;
        // a quick second press answered within a moment says nothing.
        if ahead > 0 {
            let earlier = ahead == 1 ? "an earlier change" : "\(ahead) earlier changes"
            let notice = "Waiting for \(machine.name) to answer \(earlier); this one follows"
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.remoteWaitNoticeDelay) { [weak self] in
                guard !answered.isSet else { return }
                MainActor.assumeIsolated { self?.remoteNotice(notice) }
            }
        }
    }

    /// How long an edit queued behind another waits before the window says so.
    static let remoteWaitNoticeDelay: TimeInterval = 3

    /// The "do it anyway?" sheet for a refusal that would go if forced.
    /// A window sheet, never `runModal`: nothing may block main.
    private func offerForce(_ offer: RemoteForceOffer, for action: RemoteViewAction, on target: RemoteEditTarget,
                            machine: String, project: String) {
        guard let window = view.window else { return }
        let alert = NSAlert()
        let hibernating = action == .hibernate
        let confirm: String
        switch offer {
        case .busy(let panes):
            let names = Set(panes.map(\.command)).sorted()
            let them = names.count == 1 ? "it" : "them"
            let list = names.joined(separator: ", ")
            if hibernating {
                alert.messageText = "Hibernate \(project)?"
                alert.informativeText = "Still running on \(machine): \(list). Hibernating stops \(them)."
                confirm = "Hibernate"
            } else {
                if case .closeTab = action { alert.messageText = "Close Tab?" } else { alert.messageText = "Close Pane?" }
                alert.informativeText = "Still running on \(machine): \(list). "
                    + "Closing stops \(them) and discards the output."
                confirm = "Close"
            }
        case .agentMidTurn:
            alert.messageText = "Restart the agent anyway?"
            alert.informativeText = "It is in the middle of a turn on \(machine)."
            confirm = "Restart"
        case .unreadable:
            alert.messageText = hibernating ? "Hibernate anyway?" : "Close anyway?"
            alert.informativeText = "\(machine) couldn't tell what is running in these panes."
            confirm = hibernating ? "Hibernate" : "Close"
        }
        alert.addButton(withTitle: confirm)
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            MainActor.assumeIsolated { self?.performRemoteEdit(action, on: target, force: true) }
        }
    }

    /// The action a structural command means on the shown remote pane; nil
    /// when it has no target (no focused pane, or a tab's only pane to break).
    private func remoteAction(_ command: RemoteViewCommand) -> RemoteViewAction? {
        guard let remote = shownRemoteProject else { return nil }
        let pane = remote.focusedPane?.id
        switch command {
        case .newTab: return .newTab
        case .closePane: return pane.map { .closePane(pane: $0) }
        case .splitVertical: return pane.map { .split(pane: $0, vertical: true) }
        case .splitHorizontal: return pane.map { .split(pane: $0, vertical: false) }
        case .breakPane:
            guard (remote.shownTab?.panes.count ?? 0) > 1 else { return nil }
            return pane.map { .breakPane(pane: $0) }
        }
    }

    /// Why an edit didn't happen, on the remote view while it shows, else on
    /// what the window shows now: an answer can land after the window left.
    func remoteNotice(_ text: String) {
        guard let remote = remoteProjectForAnswers else { return }
        if isShowingRemoteProject {
            remote.showNotice(text)
        } else {
            remote.showNotice(text, on: focusedTerminalView() ?? view)
        }
    }

    /// The menu commands that edit another Mac's shown project.
    func isRemoteEditSelector(_ selector: Selector) -> Bool {
        [#selector(newTab(_:)), #selector(closePane(_:)), #selector(splitVertical(_:)),
         #selector(splitHorizontal(_:)), #selector(breakPaneIntoTab(_:)), #selector(closeTab(_:))].contains(selector)
    }

    /// Whether a menu item (and its key equivalent) is off while another
    /// Mac's project shows: always for what can't reach that Mac, and for an
    /// edit when that Mac can't take it right now.
    func isUnavailableWhileRemote(_ selector: Selector) -> Bool {
        if Self.unavailableWhileRemote.contains(selector) { return true }
        let action: RemoteViewAction?
        switch selector {
        case #selector(newTab(_:)): action = remoteAction(.newTab)
        case #selector(closePane(_:)): action = remoteAction(.closePane)
        case #selector(splitVertical(_:)): action = remoteAction(.splitVertical)
        case #selector(splitHorizontal(_:)): action = remoteAction(.splitHorizontal)
        case #selector(breakPaneIntoTab(_:)): action = remoteAction(.breakPane)
        case #selector(closeTab(_:)):
            action = shownRemoteProject?.shownTab?.panes.first.map { .closeTab(pane: $0.id) }
        default:
            return false
        }
        guard let action, let remote = shownRemoteProject, let machine = remote.machine,
              let project = remote.shownProject else { return true }
        return RemoteViewEdit.unavailableReason(action, machine: machine, project: project.name) != nil
    }
}

/// Set on main once an edit's answer came back.
private final class AnswerFlag: @unchecked Sendable {
    var isSet = false
}
