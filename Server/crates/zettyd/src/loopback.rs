//! A stand-in tailnet for tests, in debug builds only (a release build has
//! no such code): `ZETTY_TEST_TAILNET=<dir>` and `ZETTY_TEST_TAILNET_ME=<addr>`.
//! Each node listens on `<dir>/<addr>-<port>.sock`; `<dir>/whois.json` maps
//! addresses to nodes (the string "error" makes WhoIs fail, "slow" makes it
//! take 30 s first); a dialler
//! sends its address as a first line, which the listener takes as the
//! peer's address. `ZETTY_TEST_TAILNET_SIGNED_OUT=1` starts the node only
//! to sign in, `ZETTY_TEST_TAILNET_START_SECS` makes a start take that
//! long, `ZETTY_TEST_TAILNET_START_ERROR` makes it fail with that text,
//! and each start adds a line `start <device name>` to `<dir>/starts`; a
//! rename writes the name to `<dir>/<addr>.name`. `<dir>/path.json` (a
//! `LinkPath`) is how every peer is reached; without it, directly.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use zetty_model::peers::{LinkPath, Node, Status};

use crate::transport::{Listener, Transport};

pub struct Loopback {
    dir: PathBuf,
    me: String,
}

pub fn from_env(signing_in: bool, name: &str) -> io::Result<Option<Loopback>> {
    let Some(dir) = std::env::var_os("ZETTY_TEST_TAILNET").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let set = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
    if set("ZETTY_TEST_TAILNET_SIGNED_OUT").is_some() && !signing_in {
        return Ok(None);
    }
    let me = std::env::var("ZETTY_TEST_TAILNET_ME").map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "ZETTY_TEST_TAILNET needs ZETTY_TEST_TAILNET_ME",
        )
    })?;
    let dir = PathBuf::from(dir);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("starts"))?
        .write_all(format!("start {name}\n").as_bytes())?;
    if let Some(secs) = set("ZETTY_TEST_TAILNET_START_SECS").and_then(|v| v.parse().ok()) {
        std::thread::sleep(Duration::from_secs(secs));
    }
    if set("ZETTY_TEST_TAILNET_LOCKED").is_some_and(|p| Path::new(&p).exists()) {
        return Err(crate::transport::keychain_locked());
    }
    if let Some(why) = set("ZETTY_TEST_TAILNET_START_ERROR") {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    Ok(Some(Loopback { dir, me }))
}

impl Loopback {
    fn table(&self) -> io::Result<HashMap<String, Value>> {
        let raw = std::fs::read(self.dir.join("whois.json"))?;
        serde_json::from_slice(&raw).map_err(io::Error::other)
    }

    fn socket(&self, addr: &str, port: u16) -> PathBuf {
        self.dir.join(format!("{addr}-{port}.sock"))
    }
}

impl Transport for Loopback {
    fn me(&self) -> io::Result<Node> {
        self.whois(&self.me)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "this node is not in whois.json")
        })
    }

    fn listen(&self, port: u16) -> io::Result<Box<dyn Listener>> {
        let path = self.socket(&self.me, port);
        let _ = std::fs::remove_file(&path);
        Ok(Box::new(LoopbackListener(UnixListener::bind(path)?)))
    }

    fn whois(&self, addr: &str) -> io::Result<Option<Node>> {
        match self.table()?.remove(addr) {
            None => Ok(None),
            Some(Value::String(s)) if s == "error" => Err(io::Error::other("whois failed")),
            Some(Value::String(s)) if s == "slow" => {
                std::thread::sleep(Duration::from_secs(30));
                Err(io::Error::other("whois was slow"))
            }
            Some(v) => serde_json::from_value(v)
                .map(Some)
                .map_err(io::Error::other),
        }
    }

    fn dial(&self, addr: &str, port: u16, timeout: Duration) -> io::Result<UnixStream> {
        // ZETTY_TEST_TAILNET_DIAL_SECS: a slow network, within the timeout.
        if let Some(secs) = std::env::var("ZETTY_TEST_TAILNET_DIAL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            let delay = Duration::from_secs(secs);
            std::thread::sleep(delay.min(timeout));
            if delay >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the dial timed out",
                ));
            }
        }
        let mut s = UnixStream::connect(self.socket(addr, port))?;
        s.set_write_timeout(Some(timeout))?;
        writeln!(s, "{}", self.me)?;
        s.set_write_timeout(None)?;
        Ok(s)
    }

    /// Records the attempt in `<dir>/logouts`; the stand-in cannot sign
    /// out, so it still says so, unless `<dir>/can-sign-out` exists.
    fn logout(&self) -> io::Result<()> {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("logouts"))?
            .write_all(b"logout\n")?;
        if self.dir.join("can-sign-out").exists() {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this node cannot sign out",
        ))
    }

    fn rename(&self, name: &str) -> io::Result<()> {
        std::fs::write(self.dir.join(format!("{}.name", self.me)), name)
    }

    fn path(&self, _addr: &str, _timeout: Duration) -> io::Result<LinkPath> {
        match std::fs::read(self.dir.join("path.json")) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LinkPath {
                direct: true,
                relay: None,
                latency_ms: 0,
            }),
            Err(e) => Err(e),
        }
    }

    fn status(&self) -> io::Result<Status> {
        let mut me = self.me()?;
        if me.addresses.is_empty() {
            me.addresses.push(self.me.clone());
        }
        let mut peers: Vec<Node> = self
            .table()?
            .into_iter()
            .filter(|(addr, _)| *addr != self.me)
            .filter_map(|(addr, v)| {
                let mut n: Node = serde_json::from_value(v).ok()?;
                if n.addresses.is_empty() {
                    n.addresses.push(addr);
                }
                Some(n)
            })
            .collect();
        peers.sort_by_key(|p| p.host_name.to_lowercase());
        Ok(Status {
            backend: "Running".into(),
            me: Some(me),
            peers,
            login_name: None,
        })
    }
}

struct LoopbackListener(UnixListener);

impl Listener for LoopbackListener {
    fn accept(&self) -> io::Result<(UnixStream, String)> {
        loop {
            let (mut s, _) = self.0.accept()?;
            // The dialler's address, a byte at a time: nothing past the
            // line may be taken from the peer's protocol.
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut addr = Vec::new();
            let mut b = [0u8; 1];
            let ok = loop {
                match s.read(&mut b) {
                    Ok(1) if b[0] == b'\n' => break true,
                    Ok(1) if addr.len() < 64 => addr.push(b[0]),
                    _ => break false,
                }
            };
            s.set_read_timeout(None)?;
            if ok {
                return Ok((s, String::from_utf8_lossy(&addr).into_owned()));
            }
        }
    }
}
