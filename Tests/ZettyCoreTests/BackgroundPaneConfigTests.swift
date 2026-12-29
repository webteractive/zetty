import Foundation
import Testing
@testable import ZettyCore

// MARK: - Orphan cwd files

@Test func orphanCwdFilesFindsOnlyUnownedPaneFiles() {
    let owned = UUID()
    let gone = UUID()
    let names = ["\(owned.uuidString).cwd", "\(gone.uuidString).cwd"]
    let orphans = SessionPersistence.orphanCwdFiles(existing: names, liveSurfaceIDs: [owned])
    #expect(orphans == ["\(gone.uuidString).cwd"])
}

@Test func orphanCwdFilesIgnoresAnythingItCannotParse() {
    // This drives deletion, so an unrecognized name must never be an orphan.
    let names = ["notes.txt", "README", ".DS_Store", "not-a-uuid.cwd", "abc.cwd"]
    #expect(SessionPersistence.orphanCwdFiles(existing: names, liveSurfaceIDs: []).isEmpty)
}

@Test func orphanCwdFilesMatchesCaseInsensitively() {
    let owned = UUID()
    let lower = ["\(owned.uuidString.lowercased()).cwd"]
    #expect(SessionPersistence.orphanCwdFiles(existing: lower, liveSurfaceIDs: [owned]).isEmpty)
}
