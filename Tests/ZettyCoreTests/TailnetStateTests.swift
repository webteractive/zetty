import Foundation
import Testing
@testable import ZettyCore

@Test func onlyARealLoginURLIsKept() {
    // The URL is opened in the browser, so nothing but https to Tailscale.
    #expect(TailnetState.loginURL("file:///etc/passwd") == nil)
    #expect(TailnetState.loginURL("https://evil.example/a") == nil)
    #expect(TailnetState.loginURL("https://login.tailscale.com/a/x") == URL(string: "https://login.tailscale.com/a/x"))
}
