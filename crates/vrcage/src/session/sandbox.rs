//! The sandbox's outermost process: pasta in front of bwrap, or bwrap alone.

use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::net::UnixListener;
use tokio::process::{Child, Command};
use tracing::warn;
use vrcage_relay::Side;
use vrcage_sandbox::{Facts, SECCOMP_FD, bwrap, net, seccomp};

use super::landlock;
use crate::config::Config;

/// The normal sandbox: pasta in front (own network namespace), `netns-setup`, bwrap,
/// then `vrcage inner`. Returns pasta and the host relay once the inner half connected.
pub async fn spawn_pasta(
    facts: &Facts,
    inner: &[String],
    probe: bool,
    dir: &Path,
    cfg: &Config,
) -> Result<(Child, tokio::task::JoinHandle<()>)> {
    let exe = &facts.exe;
    let relay_path = dir.join("relay.sock");
    let listener = UnixListener::bind(&relay_path)?;
    std::fs::set_permissions(&relay_path, std::fs::Permissions::from_mode(0o600))?;
    let route4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let route6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
    let mut pasta = Command::new("pasta");
    pasta
        .args(net::pasta_args(
            net::default_if4(&route4).as_deref(),
            net::default_if6(&route6).as_deref(),
        ))
        .arg("--")
        .arg(exe)
        .arg("netns-setup")
        .arg("--relay")
        .arg(&relay_path)
        .arg("--network-config")
        .arg(serde_json::to_string(&cfg.network)?)
        .arg("--")
        .args(bwrap::args(facts))
        .arg("--")
        .arg(exe)
        .arg("inner")
        .arg("--relay-config")
        .arg(serde_json::to_string(&cfg.relay)?);
    if probe {
        pasta.arg("--probe");
    }
    pasta.arg("--").args(inner).kill_on_drop(true);
    let mut pasta = pasta.spawn().context("starting pasta")?;

    // Exactly one connection: the inner half. The socket file goes away right after.
    let (stream, _) = tokio::select! {
        accepted = tokio::time::timeout(Duration::from_secs(cfg.timeouts.relay_connect), listener.accept()) => {
            accepted.context("the sandbox never connected to the relay")??
        }
        status = pasta.wait() => bail!("the sandbox exited during startup ({})", status?),
    };
    drop(listener);
    let _ = std::fs::remove_file(&relay_path);
    let relay = cfg.relay;
    let relay = tokio::spawn(async move {
        if let Err(e) = vrcage_relay::run(Side::Host, stream, relay).await {
            warn!("relay: {e:#}");
        }
    });

    Ok((pasta, relay))
}

/// `steam_client`: bwrap straight from the supervisor, in the host's network and PID
/// namespaces, with the seccomp program on its fd.
pub fn spawn_bwrap(facts: &Facts, inner: &[String]) -> Result<Child> {
    let reader = seccomp_pipe()?;
    let fd = reader.as_raw_fd();
    let ruleset = landlock::ruleset();
    let ruleset_fd = ruleset.as_ref().map(|r| r.as_raw_fd());
    let mut cmd = Command::new("bwrap");
    cmd.args(bwrap::args(facts))
        .arg("--")
        .args(inner)
        .kill_on_drop(true);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if let Some(rfd) = ruleset_fd {
                landlock::restrict_self(rfd)?;
            }
            // dup2 clears close-on-exec on the target; a no-op if already in place.
            if fd != SECCOMP_FD && nix::libc::dup2(fd, SECCOMP_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if fd == SECCOMP_FD {
                nix::libc::fcntl(fd, nix::libc::F_SETFD, 0);
            }
            Ok(())
        });
    }
    let child = cmd.spawn().context("starting bwrap")?;
    drop(reader);
    Ok(child)
}

/// Ending pasta (or bwrap itself) ends bwrap's sandbox (`--die-with-parent`).
pub async fn stop(pasta: &mut Child, grace: Duration) -> i32 {
    if let Some(pid) = pasta.id() {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
    }
    match tokio::time::timeout(grace, pasta.wait()).await {
        Ok(Ok(s)) => s.code().unwrap_or(1),
        _ => {
            let _ = pasta.kill().await;
            1
        }
    }
}

/// The seccomp program on a pipe, for bwrap's `--seccomp`.
pub fn seccomp_pipe() -> std::io::Result<std::io::PipeReader> {
    let (reader, mut writer) = std::io::pipe()?;
    std::io::Write::write_all(&mut writer, &seccomp::bpf_bytes())?;
    Ok(reader)
}
