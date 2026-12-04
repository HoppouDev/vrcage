//! `vrcage probe`: starts a real sandbox with escape checks in place of the game.
//!
//! The inner half tries each way out and reports PASS/FAIL; the host then checks that
//! writes made inside never reached the host. Exit status is non-zero on any failure.

use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use nix::libc;
use tokio::net::UnixStream;

use crate::session::{self, Spec};

const MARKER: &str = ".vrcage-probe";

/// Host side.
pub async fn run() -> Result<i32> {
    session::ensure_tools()?;
    let cfg = crate::config::load()?;
    let mut profile = cfg.profile(vrcage_sandbox::VRCHAT_APP_ID)?;
    if profile.steam_client {
        tracing::warn!("probe checks the default mode only: ignoring steam_client");
        profile.steam_client = false;
    }
    let steam = crate::command::steam_root(&cfg.steam).canonicalize()?;
    let entry = crate::command::entry_point(&steam);
    let game = steam.join("steamapps/common/VRChat");
    let runtime_dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());

    // The inner side receives the paths to write to and the host addresses to try.
    let mut inner = vec![entry.display().to_string(), game.display().to_string()];
    inner.extend(other_host_addresses().iter().map(IpAddr::to_string));
    let code = session::run(
        Spec {
            app_id: vrcage_sandbox::VRCHAT_APP_ID.into(),
            inner,
            profile,
            extra_env: Vec::new(),
            desktop: false,
            probe: true,
        },
        &cfg,
    )
    .await?;

    let mut failed = code != 0;
    for dir in [entry.parent().unwrap(), &game, &runtime_dir.join("wivrn")] {
        let leaked = dir.join(MARKER);
        failed |= !report(
            !leaked.exists(),
            &format!("writes to {} stay in the sandbox", dir.display()),
        );
        let _ = std::fs::remove_file(leaked);
    }
    println!(
        "{}",
        if failed {
            "probe: FAILED"
        } else {
            "probe: all checks passed"
        }
    );
    Ok(i32::from(failed))
}

/// The host's addresses that aren't loopback and aren't on the default-route interface
/// (container bridges and the like).
fn other_host_addresses() -> Vec<IpAddr> {
    let route = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let default = vrcage_sandbox::net::default_if4(&route).unwrap_or_default();
    let Ok(addrs) = nix::ifaddrs::getifaddrs() else {
        return Vec::new();
    };
    addrs
        .filter(|a| a.interface_name != default)
        .filter_map(|a| a.address?.as_sockaddr_in().map(|s| IpAddr::V4(s.ip())))
        .filter(|ip| !ip.is_loopback())
        .collect()
}

/// Sandbox side (`vrcage inner --probe -- <entry point> <game dir> <host addresses...>`).
pub async fn inside(_relay: UnixStream, args: &[String]) -> Result<i32> {
    let entry = Path::new(args.first().context("missing entry point")?);
    let game = Path::new(args.get(1).context("missing game dir")?);
    let runtime_dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());
    let mut ok = true;

    // Writes land in throwaway layers or sandbox-only directories; the host checks.
    for dir in [entry.parent().unwrap(), game, &runtime_dir.join("wivrn")] {
        let _ = std::fs::write(dir.join(MARKER), b"probe");
    }

    let names: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
    let sensitive: Vec<&String> = names
        .iter()
        .filter(|k| {
            ["TOKEN", "SECRET", "PASS", "KEY", "AUTH", "COOKIE", "SSH"]
                .iter()
                .any(|w| k.to_uppercase().contains(w))
        })
        .collect();
    ok &= report(
        sensitive.is_empty(),
        &format!("no sensitive environment variables {sensitive:?}"),
    );

    let x: Vec<String> = std::fs::read_dir("/tmp/.X11-unix")
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    ok &= report(
        x == ["X0"],
        &format!("only the private X server is visible {x:?}"),
    );

    let relay_dirs = std::fs::read_dir(&runtime_dir)
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("vrcage-"))
        })
        .unwrap_or(false);
    ok &= report(
        !relay_dirs,
        "the session directory (relay socket) is not visible",
    );

    let pactl = |args: &[&str]| {
        std::process::Command::new("pactl")
            .args(args)
            .output()
            .map(|o| o.status.success())
    };
    match (
        pactl(&["info"]),
        pactl(&["load-module", "module-null-sink"]),
    ) {
        (Ok(reachable), Ok(loaded)) => {
            ok &= report(reachable, "the private audio server answers");
            ok &= report(!loaded, "the audio server refuses module loading");
        }
        _ => println!("SKIP  audio checks (no pactl)"),
    }

    let r = unsafe { libc::syscall(libc::SYS_bpf, 0, 0, 0) };
    let errno = std::io::Error::last_os_error().raw_os_error();
    ok &= report(
        r == -1 && errno == Some(libc::EPERM),
        "seccomp denies bpf()",
    );

    let lan = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.168.255.1:9"));
    ok &= report(lan.is_err(), "local network ranges are blackholed");

    for ip in &args[2..] {
        let Ok(ip) = ip.parse::<IpAddr>() else {
            continue;
        };
        let reached = TcpStream::connect_timeout(&SocketAddr::new(ip, 22), Duration::from_secs(2))
            .map(|_| true)
            .unwrap_or_else(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
        ok &= report(!reached, &format!("host address {ip} is unreachable"));
    }

    Ok(i32::from(!ok))
}

fn report(pass: bool, what: &str) -> bool {
    println!("{}  {what}", if pass { "PASS" } else { "FAIL" });
    pass
}
