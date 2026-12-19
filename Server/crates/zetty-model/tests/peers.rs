use zetty_model::peers::{Node, Refusal, admit, candidates, parse_status, parse_whois};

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
