//! Who may connect over Tailscale, and which tailnet machines are worth
//! dialling: other Zettys' own devices (`zetty-…`), signed in to Tailscale
//! as the same user, untagged, on any OS. The app's `PeerAdmission`, with
//! its macOS-only rule dropped (Glen, 2026-12-19).

use std::collections::HashMap;

use serde::Deserialize;

/// One machine on the tailnet, as Tailscale's status and whois describe it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Node {
    pub stable_id: String,
    /// The host name the device reports for itself (`Hostinfo.Hostname`).
    pub host_name: String,
    /// MagicDNS name, without the trailing dot.
    pub dns_name: String,
    /// `macOS`, `linux`, … as Tailscale reports it.
    pub os: String,
    pub user_id: i64,
    pub tags: Vec<String>,
    /// Bare addresses (whois's prefix lengths stripped).
    pub addresses: Vec<String>,
    pub online: bool,
    /// When Tailscale last saw it (RFC 3339), if ever: "seen 2h ago".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
}

/// Why a peer may not connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Unknown,
    ThisNode,
    Tagged,
    OtherUser,
    NotZetty,
}

impl Refusal {
    /// Plain words, naming the machine.
    pub fn message(self, machine: &str) -> String {
        match self {
            Refusal::Unknown => format!("Tailscale doesn't know {machine}"),
            Refusal::ThisNode => format!("{machine} is this Zetty"),
            Refusal::Tagged => format!("{machine} is tagged in Tailscale, so it can't join"),
            Refusal::OtherUser => format!("{machine} isn't signed in to Tailscale as you"),
            Refusal::NotZetty => format!("{machine} isn't a Zetty"),
        }
    }
}

const PREFIX: &str = "zetty-";

/// A Zetty's own device name: `zetty-` and something after it.
/// A DNS label's limit.
const MAX_NAME: usize = 63;

/// `zetty-` and `host`, lowercased and DNS-safe: letters and digits, any run
/// of anything else as one hyphen (apostrophes dropped), no hyphen at either
/// end, at most 63 characters (the app's `ZettyDeviceName.defaultName`).
pub fn device_name(host: &str) -> String {
    let mut label = String::new();
    let mut hyphen = false;
    for c in host.to_lowercase().chars() {
        if c == '\'' || c == '\u{2019}' {
            continue;
        }
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if hyphen && !label.is_empty() {
                label.push('-');
            }
            hyphen = false;
            label.push(c);
        } else {
            hyphen = true;
        }
    }
    label.truncate(MAX_NAME - PREFIX.len());
    while label.ends_with('-') {
        label.pop();
    }
    if label.is_empty() {
        label.push_str("mac");
    }
    format!("{PREFIX}{label}")
}

pub fn is_zetty(host_name: &str) -> bool {
    let lower = host_name.to_lowercase();
    lower.starts_with(PREFIX) && lower.len() > PREFIX.len()
}

/// Checked in this order. This node first; tags before the user (a tagged
/// node belongs to the tag, not a person); then the name, which keeps a
/// machine's own Tailscale device out: every account, container and VM on
/// that machine reaches the tailnet through it.
pub fn admit(me: &Node, peer: Option<&Node>) -> Result<(), Refusal> {
    let peer = peer.ok_or(Refusal::Unknown)?;
    if peer.stable_id == me.stable_id {
        return Err(Refusal::ThisNode);
    }
    if !peer.tags.is_empty() {
        return Err(Refusal::Tagged);
    }
    if peer.user_id != me.user_id {
        return Err(Refusal::OtherUser);
    }
    if !is_zetty(&peer.host_name) {
        return Err(Refusal::NotZetty);
    }
    Ok(())
}

/// Tailscale's status, reduced to what the server needs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    /// `Running`, `NeedsLogin`, `Stopped`, … as Tailscale reports it.
    pub backend: String,
    /// This node; None when Tailscale has none (an empty `ID`).
    pub me: Option<Node>,
    /// Every other node, sorted by host name.
    pub peers: Vec<Node>,
    /// The account this node is signed in to.
    pub login_name: Option<String>,
}

/// Online peers worth dialling: admitted ones, never this node.
pub fn candidates(status: &Status) -> Vec<Node> {
    let Some(me) = &status.me else {
        return Vec::new();
    };
    status
        .peers
        .iter()
        .filter(|p| p.online && admit(me, Some(p)).is_ok())
        .cloned()
        .collect()
}

/// What the peer list calls a device: the first label of its MagicDNS name,
/// which the tailnet keeps unique (a second `zetty-mac` is `zetty-mac-1`),
/// or its host name while it has none.
pub fn listed_name(node: &Node) -> String {
    match dns_label(node) {
        "" => node.host_name.clone(),
        label => label.to_owned(),
    }
}

fn dns_label(node: &Node) -> &str {
    node.dns_name.split('.').next().unwrap_or("")
}

/// The peer `wanted` names: its host name, MagicDNS name (or that name's
/// first label, as the peer list gives it) or an address. Host names are not
/// unique (another user's device, or two of ours, may share one), so an
/// admitted peer comes first, then one `wanted` names exactly, then one
/// online, then the first in the list.
pub fn find<'a>(status: &'a Status, wanted: &str) -> Option<&'a Node> {
    let wanted = wanted.trim_end_matches('.');
    status
        .peers
        .iter()
        .filter_map(|p| {
            let exact = p
                .dns_name
                .trim_end_matches('.')
                .eq_ignore_ascii_case(wanted)
                || (!dns_label(p).is_empty() && dns_label(p).eq_ignore_ascii_case(wanted))
                || p.addresses.iter().any(|a| a == wanted);
            if !exact && !p.host_name.eq_ignore_ascii_case(wanted) {
                return None;
            }
            let admitted = status
                .me
                .as_ref()
                .is_some_and(|me| admit(me, Some(p)).is_ok());
            // min_by_key keeps the first of equals.
            Some(((!admitted, !exact, !p.online), p))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, p)| p)
}

fn trim_dot(s: &str) -> String {
    s.strip_suffix('.').unwrap_or(s).to_owned()
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawPeer {
    ID: Option<String>,
    HostName: Option<String>,
    DNSName: Option<String>,
    OS: Option<String>,
    UserID: Option<i64>,
    Tags: Option<Vec<String>>,
    TailscaleIPs: Option<Vec<String>>,
    Online: Option<bool>,
    LastSeen: Option<String>,
}

impl RawPeer {
    fn node(self) -> Option<Node> {
        let id = self.ID.filter(|id| !id.is_empty())?;
        Some(Node {
            stable_id: id,
            host_name: self.HostName.unwrap_or_default(),
            dns_name: trim_dot(&self.DNSName.unwrap_or_default()),
            os: self.OS.unwrap_or_default(),
            user_id: self.UserID.unwrap_or(0),
            tags: self.Tags.unwrap_or_default(),
            addresses: self.TailscaleIPs.unwrap_or_default(),
            online: self.Online.unwrap_or(false),
            // Go's zero time is "never".
            last_seen: self.LastSeen.filter(|t| !t.starts_with("0001-")),
        })
    }
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawProfile {
    LoginName: Option<String>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawStatus {
    BackendState: Option<String>,
    #[serde(rename = "Self")]
    Me: Option<RawPeer>,
    Peer: Option<HashMap<String, RawPeer>>,
    User: Option<HashMap<String, RawProfile>>,
}

/// Parses the bridge's `zt_status_json` (`ipnstate.Status`).
pub fn parse_status(json: &[u8]) -> Option<Status> {
    let raw: RawStatus = serde_json::from_slice(json).ok()?;
    let user = raw.Me.as_ref().and_then(|m| m.UserID);
    let login_name = user.and_then(|u| raw.User.as_ref()?.get(&u.to_string())?.LoginName.clone());
    let mut peers: Vec<Node> = raw
        .Peer
        .unwrap_or_default()
        .into_values()
        .filter_map(RawPeer::node)
        .collect();
    peers.sort_by_key(|p| p.host_name.to_lowercase());
    Some(Status {
        backend: raw.BackendState.unwrap_or_default(),
        me: raw.Me.and_then(RawPeer::node),
        peers,
        login_name,
    })
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawHostinfo {
    OS: Option<String>,
    Hostname: Option<String>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawWhoisNode {
    StableID: Option<String>,
    Name: Option<String>,
    User: Option<i64>,
    Tags: Option<Vec<String>>,
    Addresses: Option<Vec<String>>,
    Hostinfo: Option<RawHostinfo>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct RawWhois {
    Node: Option<RawWhoisNode>,
}

/// Parses the bridge's `zt_whois_json` (`apitype.WhoIsResponse`); None for
/// an answer without a node, a stable ID or a user.
pub fn parse_whois(json: &[u8]) -> Option<Node> {
    let node = serde_json::from_slice::<RawWhois>(json).ok()?.Node?;
    let stable_id = node.StableID.filter(|s| !s.is_empty())?;
    let user_id = node.User?;
    let name = node.Name.unwrap_or_default();
    let (os, host) = node
        .Hostinfo
        .map(|h| (h.OS.unwrap_or_default(), h.Hostname))
        .unwrap_or_default();
    Some(Node {
        stable_id,
        host_name: host.unwrap_or_else(|| name.split('.').next().unwrap_or("").to_owned()),
        dns_name: trim_dot(&name),
        os,
        user_id,
        tags: node.Tags.unwrap_or_default(),
        addresses: node
            .Addresses
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.split('/').next().unwrap_or(&a).to_owned())
            .collect(),
        online: true,
        last_seen: None,
    })
}
