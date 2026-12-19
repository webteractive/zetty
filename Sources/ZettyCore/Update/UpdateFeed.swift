import Foundation

/// Where the app looks for a newer release: GitHub's latest release, or a
/// local release's `release.json` (`scripts/release.sh --local`, served on
/// the tailnet) named by `ZETTY_UPDATE_URL`, as `zettyd update` reads it.
public enum UpdateFeed {
    public static let github = URL(string: "https://api.github.com/repos/webteractive/zetty/releases/latest")!

    /// `ZETTY_UPDATE_URL` when it is an https URL with a host, else GitHub.
    /// Only https: the image is checked against a checksum from the same
    /// place, so a plain-http feed would let anyone on the path swap both.
    public static func endpoint(environment: [String: String]) -> URL {
        guard let text = environment["ZETTY_UPDATE_URL"], let url = URL(string: text),
              url.scheme?.lowercased() == "https", let host = url.host, !host.isEmpty else { return github }
        return url
    }
}
