use zetty_model::peers::{
    self, Node, Refusal, Status, admit, candidates, find, parse_status, parse_whois,
};

fn node(id: &str, host: &str, user: i64, os: &str, tags: &[&str]) -> Node {
    Node {
        stable_id: id.into(),
        host_name: host.into(),
        dns_name: format!("{host}.tailnet.example"),
        os: os.into(),
        user_id: user,
        tags: tags.iter().map(|t| t.to_string()).collect(),
        addresses: vec!["192.0.2.16".into()],
        online: true,
        last_seen: None,
    }
}

fn me() -> Node {
    node("n-me", "zetty-mini", 7, "macOS", &[])
}

#[test]
fn an_unknown_peer_is_refused() {
    assert_eq!(admit(&me(), None), Err(Refusal::Unknown));
}

#[test]
fn this_node_is_refused() {
    assert_eq!(admit(&me(), Some(&me())), Err(Refusal::ThisNode));
}

#[test]
fn a_tagged_device_is_refused_before_its_user_is_asked() {
    let peer = node("n-2", "zetty-ci", 99, "linux", &["tag:ci"]);
    assert_eq!(admit(&me(), Some(&peer)), Err(Refusal::Tagged));
}

#[test]
fn another_users_zetty_is_refused() {
    let peer = node("n-2", "zetty-laptop", 8, "macOS", &[]);
    assert_eq!(admit(&me(), Some(&peer)), Err(Refusal::OtherUser));
}

#[test]
fn a_device_not_named_zetty_is_refused() {
    // The Mac's own Tailscale device: every account, container and VM on
    // that Mac reaches the tailnet through it.
    for host in ["glens-macbook", "zetty-", "zettybox"] {
        let peer = node("n-2", host, 7, "macOS", &[]);
        assert_eq!(admit(&me(), Some(&peer)), Err(Refusal::NotZetty), "{host}");
    }
}

#[test]
fn a_linux_zetty_of_the_same_user_is_admitted() {
    let peer = node("n-2", "Zetty-Box", 7, "linux", &[]);
    assert_eq!(admit(&me(), Some(&peer)), Ok(()));
}

#[test]
fn refusals_name_the_machine_in_plain_words() {
    assert_eq!(
        Refusal::NotZetty.message("glens-macbook"),
        "glens-macbook isn't a Zetty"
    );
    assert_eq!(
        Refusal::OtherUser.message("x"),
        "x isn't signed in to Tailscale as you"
    );
}

#[test]
fn whois_from_the_bridge_parses() {
    let json = r#"{"Node":{"ID":123,"StableID":"nStable1","Name":"zetty-box.tailnet.example.",
        "User":7,"Tags":null,"Addresses":["192.0.2.16/32","fd7a:115c:a1e0::9/128"],
        "Hostinfo":{"OS":"linux","Hostname":"zetty-box"}},
        "UserProfile":{"ID":7,"LoginName":"me@example.com"}}"#;
    let n = parse_whois(json.as_bytes()).unwrap();
    assert_eq!(n.stable_id, "nStable1");
    assert_eq!(n.host_name, "zetty-box");
    assert_eq!(n.dns_name, "zetty-box.tailnet.example");
    assert_eq!((n.user_id, n.os.as_str()), (7, "linux"));
    assert_eq!(n.addresses, vec!["192.0.2.16", "fd7a:115c:a1e0::9"]);
    assert!(n.tags.is_empty());
    assert!(parse_whois(br#"{"Node":null}"#).is_none());
    assert!(parse_whois(br#"{"Node":{"StableID":"","User":7}}"#).is_none());
}

#[test]
fn status_lists_admitted_online_peers_as_candidates() {
    let json = r#"{"BackendState":"Running",
        "Self":{"ID":"n-me","HostName":"zetty-mini","DNSName":"zetty-mini.tailnet.example.","OS":"macOS",
                "UserID":7,"TailscaleIPs":["192.0.2.10"],"Online":true},
        "Peer":{
          "k1":{"ID":"n-1","HostName":"zetty-box","OS":"linux","UserID":7,"TailscaleIPs":["192.0.2.11"],"Online":true},
          "k2":{"ID":"n-2","HostName":"zetty-off","OS":"macOS","UserID":7,"TailscaleIPs":["192.0.2.12"],"Online":false},
          "k3":{"ID":"n-3","HostName":"glens-macbook","OS":"macOS","UserID":7,"TailscaleIPs":["192.0.2.13"],"Online":true},
          "k4":{"ID":"n-4","HostName":"zetty-ci","OS":"linux","UserID":9,"Tags":["tag:ci"],"TailscaleIPs":["192.0.2.14"],"Online":true}
        },
        "User":{"7":{"LoginName":"me@example.com"}}}"#;
    let st = parse_status(json.as_bytes()).unwrap();
    assert_eq!(st.backend, "Running");
    assert_eq!(st.me.as_ref().unwrap().host_name, "zetty-mini");
    assert_eq!(st.login_name.as_deref(), Some("me@example.com"));
    assert_eq!(st.peers.len(), 4);
    let names: Vec<_> = candidates(&st)
        .iter()
        .map(|n| n.host_name.clone())
        .collect();
    assert_eq!(names, vec!["zetty-box"]);
}

#[test]
fn a_device_name_is_zetty_and_dns_safe() {
    use zetty_model::peers::device_name;
    assert_eq!(device_name("Glen's MacBook Pro"), "zetty-glens-macbook-pro");
    assert_eq!(device_name("build  box server"), "zetty-build-box-server");
    assert_eq!(device_name("--"), "zetty-mac");
    let long = device_name(&"a".repeat(100));
    assert_eq!(long.len(), 63);
    assert!(long.starts_with("zetty-") && !long.ends_with('-'));
    assert_eq!(
        device_name(&format!("{}-x", "a".repeat(56))),
        format!("zetty-{}", "a".repeat(56))
    );
}

/// Another user's device may carry the same host name as ours.
fn twins() -> Status {
    let mut theirs = node("n-8", "zetty-two", 8, "linux", &[]);
    theirs.dns_name = "zetty-two-1.tailnet.example".into();
    theirs.addresses = vec!["192.0.2.12".into()];
    let mut ours = node("n-2", "zetty-two", 7, "linux", &[]);
    ours.addresses = vec!["192.0.2.11".into()];
    Status {
        backend: "Running".into(),
        me: Some(me()),
        peers: vec![theirs, ours],
        login_name: None,
    }
}

#[test]
fn a_host_name_two_devices_share_finds_the_admitted_one() {
    assert_eq!(find(&twins(), "zetty-two").unwrap().stable_id, "n-2");
}

#[test]
fn a_dns_name_or_address_finds_that_device_whatever_its_host_name() {
    let status = twins();
    assert_eq!(
        find(&status, "zetty-two-1.tailnet.example.")
            .unwrap()
            .stable_id,
        "n-8"
    );
    assert_eq!(find(&status, "192.0.2.12").unwrap().stable_id, "n-8");
    assert_eq!(
        find(&status, "ZETTY-TWO.tailnet.example")
            .unwrap()
            .stable_id,
        "n-2"
    );
    assert!(find(&status, "zetty-three").is_none());
}

#[test]
fn among_admitted_devices_a_dns_name_beats_another_host_name() {
    let mut status = twins();
    // Both ours: one named zetty-two, the other whose MagicDNS name is it.
    status.peers[0].user_id = 7;
    status.peers[0].host_name = "zetty-other".into();
    status.peers[0].dns_name = "zetty-two".into();
    // The tailnet keeps MagicDNS names unique: the host name's is taken.
    status.peers[1].dns_name = "zetty-two-1.tailnet.example".into();
    status.peers.swap(0, 1);
    assert_eq!(find(&status, "zetty-two").unwrap().stable_id, "n-8");
}

/// Two of ours with one host name: MagicDNS gives the second `-1`, and the
/// list names each by that, so the app's rows and dials tell them apart.
fn our_twins() -> Status {
    let mut status = twins();
    status.peers[0].user_id = 7;
    status
}

#[test]
fn a_device_is_listed_by_its_magicdns_label() {
    use zetty_model::peers::listed_name;
    let status = our_twins();
    assert_eq!(listed_name(&status.peers[0]), "zetty-two-1");
    assert_eq!(listed_name(&status.peers[1]), "zetty-two");
    let mut bare = node("n-3", "zetty-three", 7, "linux", &[]);
    bare.dns_name = String::new();
    assert_eq!(listed_name(&bare), "zetty-three");
}

#[test]
fn a_magicdns_label_finds_that_device() {
    let status = our_twins();
    assert_eq!(find(&status, "zetty-two-1").unwrap().stable_id, "n-8");
    assert_eq!(find(&status, "zetty-two").unwrap().stable_id, "n-2");
}

#[test]
fn an_online_device_beats_an_offline_one_of_the_same_name() {
    let mut status = our_twins();
    // Neither named by its MagicDNS label: only the host name matches.
    status.peers[0].dns_name = "a.tailnet.example".into();
    status.peers[1].dns_name = "b.tailnet.example".into();
    status.peers[0].online = false;
    assert_eq!(find(&status, "zetty-two").unwrap().stable_id, "n-2");
    status.peers[0].online = true;
    status.peers[1].online = false;
    assert_eq!(find(&status, "zetty-two").unwrap().stable_id, "n-8");
}

/// An offline peer's last sighting comes through, so the sidebar can say
/// "seen 2h ago"; Tailscale's zero time (never seen) is no sighting.
#[test]
fn a_peers_last_sighting_is_kept() {
    let json = r#"{"BackendState":"Running",
        "Self":{"ID":"n-me","HostName":"zetty-mini","UserID":7},
        "Peer":{
          "k1":{"ID":"n-1","HostName":"zetty-box","UserID":7,"Online":false,"LastSeen":"2026-12-26T01:02:03Z"},
          "k2":{"ID":"n-2","HostName":"zetty-new","UserID":7,"Online":false,"LastSeen":"0001-01-01T00:00:00Z"}
        }}"#;
    let st = parse_status(json.as_bytes()).unwrap();
    let seen = |host: &str| {
        st.peers
            .iter()
            .find(|p| p.host_name == host)
            .unwrap()
            .last_seen
            .clone()
    };
    assert_eq!(seen("zetty-box").as_deref(), Some("2026-12-26T01:02:03Z"));
    assert_eq!(seen("zetty-new"), None);
}

#[test]
fn a_ping_straight_to_the_peer_is_direct() {
    let json = br#"{"IP":"192.0.2.2","Err":"","LatencySeconds":0.0042,"Endpoint":"192.168.1.5:41641","PeerRelay":"","DERPRegionID":0,"DERPRegionCode":""}"#;
    let path = peers::parse_ping(json).unwrap();
    assert!(path.direct);
    assert_eq!(path.relay, None);
    assert_eq!(path.latency_ms, 4);
}

#[test]
fn a_ping_through_derp_names_its_region() {
    let json = br#"{"IP":"192.0.2.2","Err":"","LatencySeconds":0.1301,"Endpoint":"","PeerRelay":"","DERPRegionID":30,"DERPRegionCode":"hkg"}"#;
    let path = peers::parse_ping(json).unwrap();
    assert!(!path.direct);
    assert_eq!(path.relay.as_deref(), Some("hkg"));
    assert_eq!(path.latency_ms, 130);
}

#[test]
fn a_ping_through_a_peer_relay_says_so() {
    let json = br#"{"IP":"192.0.2.2","Err":"","LatencySeconds":0.02,"Endpoint":"","PeerRelay":"10.0.0.9:7777:vni:3","DERPRegionID":0,"DERPRegionCode":""}"#;
    let path = peers::parse_ping(json).unwrap();
    assert!(!path.direct);
    assert_eq!(path.relay.as_deref(), Some("a peer relay"));
}

#[test]
fn a_failed_ping_is_its_error() {
    let json = br#"{"IP":"192.0.2.2","Err":"timeout","LatencySeconds":0}"#;
    assert_eq!(peers::parse_ping(json), Err("timeout".to_owned()));
    assert!(peers::parse_ping(b"not json").is_err());
}
