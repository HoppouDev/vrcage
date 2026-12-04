//! `vrcage inner`: the sandbox's first process. Runs the relay's inner half beside
//! the game and exits with the game.

use std::os::fd::FromRawFd;

use anyhow::{Context, Result};
use tokio::net::UnixStream;
use tokio::process::Command;
use tracing::warn;
use vrcage_relay::Side;
use vrcage_sandbox::RELAY_FD;

pub async fn run(probe: bool, relay: &str, command: &[String]) -> Result<i32> {
    let relay: vrcage_relay::Config = serde_json::from_str(relay)?;
    // netns-setup placed the relay connection on RELAY_FD before bwrap started.
    let std = unsafe { std::os::unix::net::UnixStream::from_raw_fd(RELAY_FD) };
    std.set_nonblocking(true)?;
    let stream = UnixStream::from_std(std)?;
    if probe {
        return crate::cmd::probe::inside(stream, command).await;
    }
    tokio::spawn(async move {
        if let Err(e) = vrcage_relay::run(Side::Inner, stream, relay).await {
            warn!("relay: {e:#}");
        }
    });
    let (program, args) = command.split_first().context("no command to run")?;
    let status = Command::new(program).args(args).status().await?;
    Ok(status.code().unwrap_or(1))
}
