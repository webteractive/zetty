import Foundation
import Testing
@testable import ZettyCore

@Test func rowsAreTheThreeInOrder() {
    let report: [String: Any] = ["supported": true, "grants": [
        ["kind": "screen_recording", "status": "missing"],
        ["kind": "full_disk", "status": "granted"],
        ["kind": "accessibility", "status": "unknown"],
    ]]
    let rows = HolderGrant.rows(report: report)
    #expect(rows.map(\.grant) == [.fullDisk, .accessibility, .screenRecording])
    #expect(rows.map(\.status) == [.granted, .unknown, .missing])
}

@Test func aMissingReportIsAllUnknown() {
    #expect(HolderGrant.rows(report: nil).map(\.status) == [.unknown, .unknown, .unknown])
    #expect(HolderGrant.rows(report: ["grants": "nonsense"]).count == 3)
}

@Test func anUnknownStatusStringIsUnknown() {
    let rows = HolderGrant.rows(report: ["grants": [["kind": "full_disk", "status": "maybe"]]])
    #expect(rows[0].status == .unknown)
}

@Test func onlyFullDiskCannotPrompt() {
    #expect(HolderGrant.allCases.filter { !$0.canPrompt } == [.fullDisk])
}

@Test func settingsURLsNameEachPane() {
    #expect(HolderGrant.fullDisk.settingsURL.absoluteString.hasSuffix("Privacy_AllFiles"))
    #expect(HolderGrant.accessibility.settingsURL.absoluteString.hasSuffix("Privacy_Accessibility"))
    #expect(HolderGrant.screenRecording.settingsURL.absoluteString.hasSuffix("Privacy_ScreenCapture"))
    for grant in HolderGrant.allCases {
        #expect(grant.settingsURL.scheme == "x-apple.systempreferences")
        #expect(!grant.title.isEmpty && !grant.why.isEmpty)
    }
}

/// macOS prompts once per identity: after an ask that left the grant
/// missing, the row's button opens System Settings instead.
@Test func aGrantAskedOnceOpensSettingsNext() {
    #expect(HolderGrant.accessibility.action(status: .missing, asked: false) == .ask)
    #expect(HolderGrant.accessibility.action(status: .missing, asked: true) == .openSettings)
    #expect(HolderGrant.screenRecording.action(status: .granted, asked: false) == .openSettings)
    #expect(HolderGrant.screenRecording.action(status: .unknown, asked: false) == .openSettings)
    #expect(HolderGrant.fullDisk.action(status: .missing, asked: false) == .openSettings)
}
