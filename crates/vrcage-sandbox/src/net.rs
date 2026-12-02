//! The sandbox network: pasta arguments, default-route interfaces and LAN isolation.

use std::net::Ipv4Addr;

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
        let (Some(dst), Some(gw), Some(mask)) =
            (hex(f[1]), hex(f[2]), f.get(7).and_then(|m| hex(m)))
        else {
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

/// `ip` invocations that cut the sandbox off from the local network while keeping the
/// gateway (also the DNS server on most home networks): on-link routes become a host
/// route to the gateway, and private and link-local ranges are blackholed.
pub fn lan_isolation(route4: &str) -> Vec<Vec<String>> {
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
    for range in [
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "100.64.0.0/10",
        "169.254.0.0/16",
    ] {
        cmds.push(
            ["-4", "route", "add", "blackhole", range]
                .map(String::from)
                .into(),
        );
    }
    cmds.push(
        ["-6", "route", "add", "blackhole", "fc00::/7"]
            .map(String::from)
            .into(),
    );
    cmds
}

#[cfg(test)]
const ROUTE: &str =
    "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
enp5s0\t00000000\tFE00000A\t0003\t0\t0\t100\t00000000\t0\t0\t0
enp5s0\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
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
    let plan: Vec<String> = lan_isolation(ROUTE).iter().map(|c| c.join(" ")).collect();
    assert_eq!(plan[0], "-4 route add 10.0.0.254/32 dev enp5s0");
    assert_eq!(plan[1], "-4 route del 10.0.0.0/24 dev enp5s0");
    assert!(plan.contains(&"-4 route add blackhole 192.168.0.0/16".to_owned()));
    let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 enp5s0\n";
    assert_eq!(default_if6(v6).as_deref(), Some("enp5s0"));
}
