//! `vrcage netns-setup`: runs as pasta's command, inside the sandbox's new network
//! namespace but before bwrap. It still sees the host filesystem and holds
//! `CAP_NET_ADMIN` over the namespace, which bwrap's sandbox never does.

use std::os::fd::{IntoRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use nix::libc;
use tracing::warn;
use vrcage_sandbox::{RELAY_FD, SECCOMP_FD, net, seccomp};

pub fn run(relay: &Path, network: &str, bwrap: &[String]) -> Result<()> {
    let network: net::Network = serde_json::from_str(network)?;
    // The relay socket file lives on the host and is never mounted into the sandbox;
    // the supervisor deletes it once this connection is accepted.
    let relay = UnixStream::connect(relay).context("connecting to the relay")?;

    match std::fs::read_to_string("/proc/net/route") {
        Ok(route) => {
            let route6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
            for args in net::lan_isolation(&route, &route6, &network) {
                let ok = Command::new("ip")
                    .args(&args)
                    .status()
                    .is_ok_and(|s| s.success());
                if !ok {
                    warn!("LAN isolation incomplete: `ip {}` failed", args.join(" "));
                }
            }
        }
        Err(e) => warn!("LAN isolation skipped: {e}"),
    }

    let (reader, mut writer) = std::io::pipe()?;
    std::io::Write::write_all(&mut writer, &seccomp::bpf_bytes())?;
    drop(writer);

    // Park both fds high first, so placing one never clobbers the other.
    let relay = park(relay.into_raw_fd())?;
    let seccomp = park(reader.into_raw_fd())?;
    place(relay, RELAY_FD)?;
    place(seccomp, SECCOMP_FD)?;

    Err(Command::new("bwrap").args(bwrap).exec()).context("starting bwrap")
}

fn park(fd: RawFd) -> Result<RawFd> {
    let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 64) };
    if high < 0 {
        bail!("fcntl: {}", std::io::Error::last_os_error());
    }
    Ok(high)
}

/// Moves `fd` to `target`, inheritable across exec (`dup2` clears close-on-exec).
fn place(fd: RawFd, target: RawFd) -> Result<()> {
    if unsafe { libc::dup2(fd, target) } < 0 {
        bail!("dup2: {}", std::io::Error::last_os_error());
    }
    Ok(())
}
