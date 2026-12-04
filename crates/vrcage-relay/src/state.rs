//! Bookkeeping for one relay half, free of I/O so its trust rules are testable.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;

use crate::Side;

pub struct State {
    pub side: Side,
    /// Most proxies the inner half may make the host announce.
    max_proxies: usize,
    /// Local services seen over mDNS: name -> (OSC address, OSCQuery address).
    seen: HashMap<String, (Option<SocketAddr>, Option<SocketAddr>)>,
    /// Address pairs already handed to a tree fetch.
    fetched: HashMap<String, (SocketAddr, SocketAddr)>,
    /// Local services whose OSCQuery tree was fetched: name -> OSC address.
    verified: HashMap<String, SocketAddr>,
    /// Names of the other side's services proxied here.
    proxies: HashSet<String>,
}

impl State {
    pub fn new(side: Side, max_proxies: usize) -> Self {
        Self {
            side,
            max_proxies,
            seen: HashMap::new(),
            fetched: HashMap::new(),
            verified: HashMap::new(),
            proxies: HashSet::new(),
        }
    }

    /// Records a discovery. Returns the (OSC, OSCQuery) pair to fetch once both are
    /// known and not fetched with these addresses before.
    pub fn discovered(
        &mut self,
        name: &str,
        addr: SocketAddr,
        query: bool,
    ) -> Option<(SocketAddr, SocketAddr)> {
        let entry = self.seen.entry(name.to_owned()).or_default();
        if query {
            entry.1 = Some(addr)
        } else {
            entry.0 = Some(addr)
        }
        let pair = (entry.0?, entry.1?);
        (self.fetched.insert(name.to_owned(), pair) != Some(pair)).then_some(pair)
    }

    pub fn verified(&mut self, name: &str, osc: SocketAddr) {
        self.verified.insert(name.to_owned(), osc);
    }

    /// Where a packet for `name` may go: only a verified local service.
    pub fn target(&self, name: &str) -> Option<SocketAddr> {
        self.verified.get(name).copied()
    }

    /// Whether a proxy for the other side's `name` may be registered (refreshes always may).
    pub fn proxy_allowed(&mut self, name: &str) -> bool {
        if self.proxies.contains(name) {
            return true;
        }
        if self.side == Side::Host && self.proxies.len() >= self.max_proxies {
            return false;
        }
        self.proxies.insert(name.to_owned())
    }

    /// Verified VRChat clients with their address pairs.
    pub fn vrchat_services(&self) -> Vec<(String, (SocketAddr, SocketAddr))> {
        self.fetched
            .iter()
            .filter(|(n, _)| n.starts_with("VRChat-Client-") && self.verified.contains_key(*n))
            .map(|(n, p)| (n.clone(), *p))
            .collect()
    }
}

#[test]
fn host_trust_rules() {
    let a: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    let q: SocketAddr = "127.0.0.1:40001".parse().unwrap();
    let mut s = State::new(Side::Host, 32);
    // A fetch is requested once both addresses are known, and only once.
    assert_eq!(s.discovered("App", a, false), None);
    assert_eq!(s.discovered("App", q, true), Some((a, q)));
    assert_eq!(s.discovered("App", q, true), None);
    // Packets only reach services whose tree fetch succeeded.
    assert_eq!(s.target("App"), None);
    s.verified("App", a);
    assert_eq!(s.target("App"), Some(a));
    assert_eq!(s.target("Ollama"), None);
    // The sandbox can't make the host announce unlimited proxies.
    for i in 0..32 {
        assert!(s.proxy_allowed(&format!("p{i}")));
    }
    assert!(!s.proxy_allowed("one-too-many"));
    assert!(
        s.proxy_allowed("p0"),
        "refreshing an existing proxy is fine"
    );
}
