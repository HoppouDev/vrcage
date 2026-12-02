//! `vrcage enter`: a shell inside a running sandbox.
//!
//! `setns` into a user namespace needs a single-threaded process, so this hands over
//! to `nsenter` (util-linux).

use std::os::unix::process::CommandExt;
use std::process::Command;

use anyhow::{Context, Result};

use crate::sessions;

pub fn run(game: bool, pid: Option<i32>) -> Result<()> {
    let inner = sessions::find(pid)?;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut cmd = Command::new("nsenter");
    if game {
        // The game runs one level deeper, in the Steam Linux Runtime's container, which
        // adds only a user and a mount namespace.
        let vrchat = sessions::members(inner)?
            .into_iter()
            .find(|p| {
                p.cmdline()
                    .is_ok_and(|c| c.iter().any(|a| a.contains("VRChat.exe")))
            })
            .context("VRChat is not running in this sandbox")?;
        cmd.args(["-t", &vrchat.pid.to_string(), "-U", "-m"]);
    } else {
        // Network and time namespaces belong to pasta's user namespace, which the kernel
        // won't let a process inside the sandbox's user namespace join.
        cmd.args(["-t", &inner.to_string(), "-U", "-m", "-p", "-i", "-u", "-C"]);
    }
    Err(cmd.args(["--preserve-credentials", &shell]).exec()).context("starting nsenter")
}
