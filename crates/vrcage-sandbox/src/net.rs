//! The sandbox network: pasta arguments, default-route interfaces and LAN isolation.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// The `network` config section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// Ranges unreachable from the sandbox, besides the host's on-link routes.
    pub blackhole: Vec<String>,
}

impl Network {
    pub fn validate(&self) -> Result<()> {
        for range in &self.blackhole {
            let valid = range.split_once('/').is_some_and(|(ip, len)| {
                match (ip.parse::<IpAddr>(), len.parse::<u8>()) {
                    (Ok(IpAddr::V4(_)), Ok(len)) => len <= 32,
                    (Ok(IpAddr::V6(_)), Ok(len)) => len <= 128,
                    _ => false,
                }
            });
            if !valid {
                bail!("network.blackhole: `{range}` is not an address range");
            }
        }
        Ok(())
    }
}

/// pasta in front of `cmd`: its own network namespace with NAT to the internet and
/// nothing else. No port forwards (OSC goes through the relay), no gateway mapping
/// to host loopback, outbound sockets bound to the default-route interfaces so the
/// host's other addresses (container bridges and the like) are unreachable.
pub fn pasta_args(if4: Option<&str>, if6: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "--config-net",
        "--quiet",
        "--no-map-gw",
        "-t",
        "none",
        "-u",
        "none",
        "-T",
        "none",
        "-U",
        "none",
    ]
    .map(String::from)
    .into();
    if let Some(i) = if4 {
        args.extend(["--outbound-if4".into(), i.into()]);
    }
    if let Some(i) = if6 {
        args.extend(["--outbound-if6".into(), i.into()]);
    }
    args
}

/// Interface of the IPv4 default route, from `/proc/net/route` contents.
pub fn default_if4(route: &str) -> Option<String> {
    route.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000") && f.get(7) == Some(&"00000000")).then(|| f[0].to_owned())
    })
}

/// Interface of the IPv6 default route, from `/proc/net/ipv6_route` contents.
pub fn default_if6(route: &str) -> Option<String> {
    route.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() == 10 && f[0] == "0".repeat(32) && f[1] == "00" && f[9] != "lo")
            .then(|| f[9].to_owned())
    })
}

/// Connected (on-link) IPv4 routes and the default gateway, from `/proc/net/route`.
pub fn routes4(route: &str) -> (Vec<(String, Ipv4Addr, u8)>, Option<Ipv4Addr>) {
    let hex = |s: &str| {
        u32::from_str_radix(s, 16)
            .ok()
            .map(|v| Ipv4Addr::from(v.swap_bytes()))
    };
    let mut connected = Vec::new();
    let mut gateway = None;
    for l in route.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (Some(dst), Some(gw), Some(mask)) = (
            f.get(1).and_then(|d| hex(d)),
            f.get(2).and_then(|g| hex(g)),
            f.get(7).and_then(|m| hex(m)),
        ) else {
            continue;
        };
        if dst.is_unspecified() {
            gateway = Some(gw);
        } else if gw.is_unspecified() {
            connected.push((f[0].to_owned(), dst, u32::from(mask).count_ones() as u8));
        }
    }
    (connected, gateway)
}

/// On-link IPv6 prefixes (the LAN's own prefixes), from `/proc/net/ipv6_route`:
/// (interface, prefix, length). Link-local, multicast and loopback routes are skipped:
/// the gateway is reached through link-local.
pub fn onlink6(route: &str) -> Vec<(String, Ipv6Addr, u8)> {
    route
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() != 10 || f[4] != "0".repeat(32) || f[9] == "lo" {
                return None;
            }
            let prefix = Ipv6Addr::from(u128::from_str_radix(f[0], 16).ok()?);
            let len = u8::from_str_radix(f[1], 16).ok()?;
            let skip =
                len == 0 || len == 128 || prefix.is_unicast_link_local() || prefix.is_multicast();
            (!skip).then(|| (f[9].to_owned(), prefix, len))
        })
        .collect()
}

/// `ip` invocations that cut the sandbox off from the local network while keeping the
/// gateway (also the DNS server on most home networks): on-link IPv4 routes become a
/// host route to the gateway, on-link IPv6 prefixes and private and link-local ranges
/// are blackholed.
pub fn lan_isolation(route4: &str, route6: &str, network: &Network) -> Vec<Vec<String>> {
    let (connected, gateway) = routes4(route4);
    let mut cmds = Vec::new();
    // Gateway host route first, so the default route never loses its next hop.
    if let (Some(gw), Some((dev, ..))) = (gateway, connected.first()) {
        cmds.push(vec![
            "-4".into(),
            "route".into(),
            "add".into(),
            format!("{gw}/32"),
            "dev".into(),
            dev.clone(),
        ]);
    }
    for (dev, net, len) in &connected {
        cmds.push(vec![
            "-4".into(),
            "route".into(),
            "del".into(),
            format!("{net}/{len}"),
            "dev".into(),
            dev.clone(),
        ]);
    }
    for range in &network.blackhole {
        let family = if range.contains(':') { "-6" } else { "-4" };
        cmds.push(
            [family, "route", "add", "blackhole", range]
                .map(String::from)
                .into(),
        );
    }
    for (dev, prefix, len) in onlink6(route6) {
        cmds.push(vec![
            "-6".into(),
            "route".into(),
            "del".into(),
            format!("{prefix}/{len}"),
            "dev".into(),
            dev,
        ]);
        cmds.push(vec![
            "-6".into(),
            "route".into(),
            "add".into(),
            "blackhole".into(),
            format!("{prefix}/{len}"),
        ]);
    }
    cmds
}

#[cfg(test)]
const ROUTE: &str =
    "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
enp5s0\t00000000\tFE00000A\t0003\t0\t0\t100\t00000000\t0\t0\t0
enp5s0\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
";

#[cfg(test)]
const V6: &str = "20010db8000100020000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 enp5s0
fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 enp5s0
00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 enp5s0
";

#[test]
fn default_route_and_lan_plan() {
    assert_eq!(default_if4(ROUTE).as_deref(), Some("enp5s0"));
    let (connected, gw) = routes4(ROUTE);
    assert_eq!(
        connected,
        vec![("enp5s0".into(), Ipv4Addr::new(10, 0, 0, 0), 24)]
    );
    assert_eq!(gw, Some(Ipv4Addr::new(10, 0, 0, 254)));
    let network = Network {
        blackhole: vec!["192.168.0.0/16".into(), "fc00::/7".into()],
    };
    let plan: Vec<String> = lan_isolation(ROUTE, V6, &network)
        .iter()
        .map(|c| c.join(" "))
        .collect();
    assert_eq!(plan[0], "-4 route add 10.0.0.254/32 dev enp5s0");
    assert_eq!(plan[1], "-4 route del 10.0.0.0/24 dev enp5s0");
    assert!(plan.contains(&"-4 route add blackhole 192.168.0.0/16".to_owned()));
    assert!(plan.contains(&"-6 route add blackhole fc00::/7".to_owned()));
    assert!(plan.contains(&"-6 route del 2001:db8:1:2::/64 dev enp5s0".to_owned()));
    assert!(plan.contains(&"-6 route add blackhole 2001:db8:1:2::/64".to_owned()));
    assert!(
        !plan.iter().any(|c| c.contains("fe80")),
        "link-local must stay"
    );
    let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 enp5s0\n";
    assert_eq!(default_if6(v6).as_deref(), Some("enp5s0"));
}
