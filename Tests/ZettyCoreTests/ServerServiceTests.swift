import Testing
@testable import ZettyCore

private let bundled = "/Applications/zetty.app/Contents/Helpers"

@Test func installWhenEnabledAndMissing() {
    #expect(ServerService.action(enabled: true, installedBin: nil, bundledBin: bundled) == .install)
}

@Test func reinstallWhenTheAppMoved() {
    #expect(ServerService.action(enabled: true, installedBin: "/Old/zetty.app/Contents/Helpers", bundledBin: bundled) == .install)
}

@Test func nothingWhenCurrent() {
    #expect(ServerService.action(enabled: true, installedBin: bundled, bundledBin: bundled) == .none)
}

@Test func uninstallWhenDisabled() {
    #expect(ServerService.action(enabled: false, installedBin: bundled, bundledBin: bundled) == .uninstall)
}

@Test func nothingWhenDisabledAndAbsent() {
    #expect(ServerService.action(enabled: false, installedBin: nil, bundledBin: bundled) == .none)
}

/// What `zettyd service install --bin-dir <Helpers>` writes (service.rs).
@Test func readsTheInstalledBin() {
    let plist = """
    <?xml version="1.0" encoding="UTF-8"?>
    <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
    <plist version="1.0">
    <dict>
      <key>Label</key>
      <string>co.webteractive.zetty.server</string>
      <key>ProgramArguments</key>
      <array>
        <string>/Applications/zetty.app/Contents/Helpers/zettyd</string>
        <string>serve</string>
        <string>--holder</string>
        <string>/Applications/zetty.app/Contents/Helpers/zetty-holder</string>
      </array>
    </dict>
    </plist>
    """
    #expect(ServerService.installedBin(plist: plist) == bundled)
    #expect(ServerService.installedBin(plist: "not a plist") == nil)
}
