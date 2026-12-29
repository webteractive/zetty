import Foundation
import Testing
@testable import ZettyCore

@Test func theConfigFileFollowsXDGConfigHome() {
    let url = ConfigFileLocation.url(environment: ["XDG_CONFIG_HOME": "/Users/me/xdg"], home: "/Users/me")
    #expect(url.path == "/Users/me/xdg/zetty/config")
}

@Test func withoutXDGConfigHomeTheConfigFileIsInDotConfig() {
    #expect(ConfigFileLocation.url(environment: [:], home: "/Users/me").path == "/Users/me/.config/zetty/config")
    #expect(ConfigFileLocation.url(environment: ["XDG_CONFIG_HOME": ""], home: "/Users/me").path
        == "/Users/me/.config/zetty/config")
}
