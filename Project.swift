import ProjectDescription

// External SPM package: prebuilt libghostty-spm (ships xcframework, no zig/submodule build)
let libghosttyPackage: Package = .remote(
    url: "https://github.com/Lakr233/libghostty-spm.git",
    requirement: .upToNextMinor(from: "2.2.2026121401")
)

// Stamps the built app's Info.plist with the short git commit ("*" suffix when
// the working tree is dirty) so the status bar can show which build is running,
// and with a monotonic CFBundleVersion (git commit count): Launch Services picks
// the HIGHEST CFBundleVersion among registered copies when routing ssh:// opens,
// so without this every build ties at the default "1.0" and a stale
// DerivedData/build stray can win over /Applications.
// The processed Info.plist is declared as a script input so the build system
// orders the stamp AFTER ProcessInfoPlistFile — without it the script can run
// first and plist processing then wipes the stamp.
let stampBuildCommit = """
PLIST="${TARGET_BUILD_DIR}/${INFOPLIST_PATH}"
COMMIT=$(git -C "${SRCROOT}" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [ -n "$(git -C "${SRCROOT}" status --porcelain 2>/dev/null)" ]; then COMMIT="${COMMIT}*"; fi
/usr/libexec/PlistBuddy -c "Set :ZettyBuildCommit ${COMMIT}" "${PLIST}" 2>/dev/null \\
  || /usr/libexec/PlistBuddy -c "Add :ZettyBuildCommit string ${COMMIT}" "${PLIST}"
BUILDNUM=$(git -C "${SRCROOT}" rev-list --count HEAD 2>/dev/null || echo 1)
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${BUILDNUM}" "${PLIST}" 2>/dev/null \\
  || /usr/libexec/PlistBuddy -c "Add :CFBundleVersion string ${BUILDNUM}" "${PLIST}"
"""

// Panes run Ghostty's own bash/zsh shell integration, not libghostty-spm's.
// The package points GHOSTTY_RESOURCES_DIR at its bundle right before
// ghostty_init (GhosttyRuntimeResources), which is the only time Ghostty reads
// it, so Zetty cannot redirect it at runtime. The package's scripts are an MIT
// rewrite with no ssh wrapper, which left `ssh-env,ssh-terminfo` doing nothing
// and remote hosts receiving TERM=xterm-ghostty (from v0.1.50 to the fix). So
// the build copies Ghostty's scripts over the package's, and fails if the
// package moves them rather than shipping a silent regression again.
let overlayShellIntegration = """
DEST="${TARGET_BUILD_DIR}/${UNLOCALIZED_RESOURCES_FOLDER_PATH}/GhosttyKit_GhosttyTerminal.bundle/Contents/Resources/Ghostty/shell-integration"
if [ ! -d "${DEST}/zsh" ]; then
  echo "error: libghostty-spm's shell integration is not at ${DEST}; update the overlay in Project.swift (third-party-notices.md)" >&2
  exit 1
fi
ditto "${SRCROOT}/App/Resources/ghostty/shell-integration" "${DEST}"
"""

// Zetty's embedded Tailscale node (Bridge/tailnet) is Go, built into a static
// library before Swift compiles (remote-machines.md). The script skips the
// build when nothing changed; it needs Go (DEVELOPMENT.md).
let buildTailnetBridge = """
"${SRCROOT}/scripts/build-tailnet-bridge.sh" ${ARCHS}
"""

// zmx (session preservation) ships inside the app at Contents/Helpers/zmx,
// pinned and checksummed in scripts/zmx.pin (session-preservation.md). The
// fetch runs before compiling; the copy runs after the other phases, and Xcode
// signs the app (sealing the helper) after every script phase.
let fetchZmx = """
"${SRCROOT}/scripts/fetch-zmx.sh"
"""

// Zetty's own session server (Server/, Rust) is built before the ZettyServer
// framework compiles: zettyd, zetty-holder and the zetty-client library it
// links (zetty-server.md). The script skips the build when nothing changed;
// it needs Rust and Zig (DEVELOPMENT.md).
let buildServer = """
"${SRCROOT}/scripts/build-server.sh" ${ARCHS}
"""

let bundleZmx = """
set -euo pipefail
SRC="${SRCROOT}/Derived/zmx/zmx"
DEST="${TARGET_BUILD_DIR}/${CONTENTS_FOLDER_PATH}/Helpers"
mkdir -p "${DEST}"
ditto "${SRC}" "${DEST}/zmx"
codesign --force --options runtime --timestamp=none --identifier co.webteractive.zetty.zmx --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "${DEST}/zmx"
"""

// zettyd and zetty-holder ship beside zmx in Contents/Helpers, each with its
// own signing identifier: macOS judges a disclaimed pane session by the
// holder's identity, not the app's (zetty-server.md), so the holder carries
// the app's privacy entitlements, without which the hardened runtime refuses
// a pane program Apple Events, the microphone or the camera unasked
// (releasing.md). zetty-rs is the `zetty` command while the server is on: it
// hands the app's verbs to the app's own binary. Nothing runs them unless
// zetty-server is on.
let bundleServer = """
set -euo pipefail
DEST="${TARGET_BUILD_DIR}/${CONTENTS_FOLDER_PATH}/Helpers"
mkdir -p "${DEST}"
ditto "${SRCROOT}/Derived/server/zettyd" "${DEST}/zettyd"
ditto "${SRCROOT}/Derived/server/zetty-holder" "${DEST}/zetty-holder"
ditto "${SRCROOT}/Derived/server/zetty-rs" "${DEST}/zetty-rs"
codesign --force --options runtime --timestamp=none --identifier co.webteractive.zetty.server --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "${DEST}/zettyd"
codesign --force --options runtime --timestamp=none --identifier co.webteractive.zetty.cli --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "${DEST}/zetty-rs"
codesign --force --options runtime --timestamp=none --identifier co.webteractive.zetty.session --entitlements "${SRCROOT}/App/Zetty.entitlements" --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "${DEST}/zetty-holder"
"""

let project = Project(
    name: "zetty",
    packages: [
        libghosttyPackage,
        // Local ZettyCore SPM package (Tasks 1-4)
        .local(path: "."),
    ],
    targets: [
        // ── App target ─────────────────────────────────────────────
        .target(
            name: "zetty",
            destinations: .macOS,
            product: .app,
            bundleId: "co.webteractive.zetty",
            deploymentTargets: .macOS("14.0"),
            infoPlist: .extendingDefault(with: [
                "LSUIElement": false,
                "LSApplicationCategoryType": "public.app-category.developer-tools",
                "NSPrincipalClass": "NSApplication",
                // Only one Zetty instance at a time — launching again (e.g. after
                // an update while the old copy still runs) activates the existing
                // window instead of spawning a second "double" window.
                "LSMultipleInstancesProhibited": true,
                // Register Zetty as a handler for ssh:// URLs so a handover from
                // another app (Terminal, a browser, `open ssh://…`) opens an ssh
                // session in a new Home tab (see AppDelegate.application(_:open:)).
                "CFBundleURLTypes": [
                    [
                        "CFBundleURLName": "co.webteractive.zetty.ssh",
                        "CFBundleTypeRole": "Viewer",
                        "CFBundleURLSchemes": ["ssh"],
                    ],
                ],
                // Brand: the app/binary/CLI are "zetty"; internal module names
                // (ZettyCore/ZettyGhostty) are renamed in the repo layer.
                "CFBundleName": "Zetty",
                "CFBundleDisplayName": "Zetty",
                "CFBundleIconFile": "AppIcon",
                "CFBundleShortVersionString": "0.1.64",
                // Folder-access (TCC) prompt copy: terminals launched in a pane
                // touch these protected folders, so macOS asks once per folder
                // until the user grants Full Disk Access. These strings just
                // make the prompt say why — they don't remove it.
                "NSDesktopFolderUsageDescription":
                    "Zetty needs access so terminals you open in it can read and write files on your Desktop.",
                "NSDocumentsFolderUsageDescription":
                    "Zetty needs access so terminals you open in it can read and write files in your Documents.",
                "NSDownloadsFolderUsageDescription":
                    "Zetty needs access so terminals you open in it can read and write files in your Downloads.",
                "NSRemovableVolumesUsageDescription":
                    "Zetty needs access so terminals you open in it can read and write files on removable volumes.",
                "NSNetworkVolumesUsageDescription":
                    "Zetty needs access so terminals you open in it can read and write files on network volumes.",
                // The same for what App/Zetty.entitlements lets programs in a
                // pane ask for: the prompt names Zetty, and says why.
                "NSAppleEventsUsageDescription":
                    "A program running in Zetty wants to control another app.",
                "NSMicrophoneUsageDescription":
                    "A program running in Zetty wants to use the microphone.",
                "NSCameraUsageDescription":
                    "A program running in Zetty wants to use the camera.",
                "NSContactsUsageDescription":
                    "A program running in Zetty wants to read your contacts.",
                "NSCalendarsUsageDescription":
                    "A program running in Zetty wants to use your calendars.",
                "NSCalendarsFullAccessUsageDescription":
                    "A program running in Zetty wants to use your calendars.",
                "NSRemindersUsageDescription":
                    "A program running in Zetty wants to use your reminders.",
                "NSRemindersFullAccessUsageDescription":
                    "A program running in Zetty wants to use your reminders.",
                "NSLocationUsageDescription":
                    "A program running in Zetty wants to know your location.",
                "NSPhotoLibraryUsageDescription":
                    "A program running in Zetty wants to use your photo library.",
            ]),
            sources: ["App/Sources/App/**"],
            resources: [
                "App/Resources/**/*.svg", "App/Resources/*.icns",
                "App/Resources/Fonts/**",
                // Bundled ghostty shell-integration + terminfo (folder reference
                // so the tree, dotfiles, and terminfo hash dirs copy verbatim).
                // GHOSTTY_RESOURCES_DIR (main.swift) points here; terminfo keeps
                // xterm-ghostty resolvable so keys (backspace) don't break.
                .folderReference(path: "App/Resources/ghostty"),
                // Zetty's Claude Code mod, a folder reference for the same
                // reason: `.claude-plugin/` is a dotfolder. `ModInstaller`
                // copies it out to ~/.zetty/mods — it is never loaded from
                // inside the bundle, where Claude Code would write beside it.
                .folderReference(path: "Mods"),
                // Third-party notices and full license texts, which must travel
                // with the binary, not only the repo (THIRD_PARTY_NOTICES.md).
                "THIRD_PARTY_NOTICES.md",
                .folderReference(path: "licenses"),
            ],
            entitlements: .file(path: "App/Zetty.entitlements"),
            scripts: [
                .pre(script: fetchZmx,
                     name: "Fetch the pinned zmx",
                     outputPaths: ["$(SRCROOT)/Derived/zmx/zmx"],
                     basedOnDependencyAnalysis: false),
                .pre(script: buildTailnetBridge,
                     name: "Build the Tailscale bridge",
                     outputPaths: ["$(SRCROOT)/Derived/tailnet/libzettytailnet.a"],
                     basedOnDependencyAnalysis: false),
                .post(script: stampBuildCommit,
                      name: "Stamp build commit",
                      inputPaths: ["$(TARGET_BUILD_DIR)/$(INFOPLIST_PATH)"],
                      basedOnDependencyAnalysis: false),
                .post(script: overlayShellIntegration,
                      name: "Use Ghostty's shell integration",
                      basedOnDependencyAnalysis: false),
                .post(script: bundleZmx,
                      name: "Bundle zmx",
                      basedOnDependencyAnalysis: false),
                .post(script: bundleServer,
                      name: "Bundle the server",
                      basedOnDependencyAnalysis: false),
            ],
            dependencies: [
                .target(name: "ZettyGhostty"),
                .target(name: "ZettyServer"),
                // Xcode runs its App Intents metadata pass for app targets even
                // when they define no intents. Declaring the system framework
                // keeps that no-op pass valid instead of emitting a warning.
                .sdk(name: "AppIntents", type: .framework),
                // What the Go runtime and Tailscale need from the system.
                .sdk(name: "Security", type: .framework),
                .sdk(name: "CoreFoundation", type: .framework),
                .sdk(name: "SystemConfiguration", type: .framework),
                .sdk(name: "resolv", type: .library),
            ],
            settings: .settings(base: [
                // The Tailscale bridge's module, and ZettyServer's C module,
                // which whoever imports ZettyServer loads too.
                "SWIFT_INCLUDE_PATHS": "$(inherited) $(SRCROOT)/Derived/tailnet/include $(SRCROOT)/Derived/server/include",
                "LIBRARY_SEARCH_PATHS": "$(inherited) $(SRCROOT)/Derived/tailnet",
                "ENABLE_USER_SCRIPT_SANDBOXING": "NO",
            ])
        ),

        // ── ZettyGhostty framework ────────────────────────────────
        // Named "ZettyGhostty" (not "GhosttyKit") to avoid a module-name
        // clash with the libghostty-spm product also called "GhosttyKit".
        //
        // libghostty.a (the prebuilt xcframework) embeds a Metal/IOSurface
        // rendering backend, so we must explicitly declare those system
        // frameworks to satisfy the static-archive linker symbols when this
        // dynamic framework is built.
        .target(
            name: "ZettyGhostty",
            destinations: .macOS,
            product: .framework,
            bundleId: "co.webteractive.zetty.ZettyGhostty",
            deploymentTargets: .macOS("14.0"),
            sources: ["App/Sources/ZettyGhostty/**"],
            dependencies: [
                .package(product: "GhosttyKit"),
                .package(product: "GhosttyTerminal"),
                .package(product: "ZettyCore"),
                .sdk(name: "AppIntents", type: .framework),
                .sdk(name: "Carbon", type: .framework),
                .sdk(name: "CoreVideo", type: .framework),
                .sdk(name: "IOSurface", type: .framework),
                .sdk(name: "Metal", type: .framework),
                .sdk(name: "QuartzCore", type: .framework),
                .sdk(name: "c++", type: .library),
            ]
        ),

        // ── ZettyServer framework ─────────────────────────────────
        // The app's client for Zetty's session server: Swift over the
        // zetty-client library's C ABI (module ZettyClientC, a module map
        // build-server.sh writes beside the header).
        .target(
            name: "ZettyServer",
            destinations: .macOS,
            product: .framework,
            bundleId: "co.webteractive.zetty.ZettyServer",
            deploymentTargets: .macOS("14.0"),
            sources: ["App/Sources/ZettyServer/**"],
            scripts: [
                .pre(script: buildServer,
                     name: "Build the server",
                     outputPaths: ["$(SRCROOT)/Derived/server/libzetty_client.a"],
                     basedOnDependencyAnalysis: false),
            ],
            dependencies: [
                .sdk(name: "iconv", type: .library),
            ],
            settings: .settings(base: [
                "SWIFT_INCLUDE_PATHS": "$(inherited) $(SRCROOT)/Derived/server/include",
                "LIBRARY_SEARCH_PATHS": "$(inherited) $(SRCROOT)/Derived/server",
                "ENABLE_USER_SCRIPT_SANDBOXING": "NO",
            ])
        ),

        .target(
            name: "ZettyServerTests",
            destinations: .macOS,
            product: .unitTests,
            bundleId: "co.webteractive.zetty.ZettyServerTests",
            deploymentTargets: .macOS("14.0"),
            sources: ["App/Tests/ZettyServerTests/**"],
            dependencies: [
                .target(name: "ZettyServer"),
            ],
            // Whoever imports ZettyServer loads its C module too.
            settings: .settings(base: [
                "SWIFT_INCLUDE_PATHS": "$(inherited) $(SRCROOT)/Derived/server/include",
            ])
        ),

        // ── Smoke-test target ───────────────────────────────────────
        .target(
            name: "ZettyGhosttyTests",
            destinations: .macOS,
            product: .unitTests,
            bundleId: "co.webteractive.zetty.ZettyGhosttyTests",
            deploymentTargets: .macOS("14.0"),
            sources: ["App/Tests/ZettyGhosttyTests/**"],
            dependencies: [
                .target(name: "ZettyGhostty"),
            ]
        ),
    ],
    schemes: [
        // Explicit scheme so `tuist test` discovers and runs the unit tests
        // (Tuist's auto-generated schemes weren't attaching the test target).
        .scheme(
            name: "ZettyGhosttyTests",
            shared: true,
            buildAction: .buildAction(targets: ["ZettyGhostty"]),
            testAction: .targets(["ZettyGhosttyTests"])
        ),
        .scheme(
            name: "ZettyServerTests",
            shared: true,
            buildAction: .buildAction(targets: ["ZettyServer"]),
            testAction: .targets(["ZettyServerTests"])
        ),
    ]
)
