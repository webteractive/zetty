import Foundation
import Testing
@testable import ZettyCore

@Test func theFeedIsGitHubsLatestRelease() {
    #expect(UpdateFeed.endpoint(environment: [:]).absoluteString
        == "https://api.github.com/repos/webteractive/zetty/releases/latest")
}

/// A local release (`release.sh --local`) is tested by pointing the app at
/// its release.json, as `zettyd update` is.
@Test func zettyUpdateURLPointsAtALocalRelease() {
    let local = "https://releases.example.com/zetty-releases/release.json"
    #expect(UpdateFeed.endpoint(environment: ["ZETTY_UPDATE_URL": local]).absoluteString == local)
}

/// Only https: the download is checked against a checksum from the same
/// place, so a plain-http feed would let anyone on the path swap both.
@Test func aFeedThatIsNotHTTPSIsIgnored() {
    for bad in ["http://mac.example/release.json", "file:///tmp/release.json", "not a url", "", "https://"] {
        #expect(UpdateFeed.endpoint(environment: ["ZETTY_UPDATE_URL": bad]) == UpdateFeed.github, "\(bad)")
    }
}
