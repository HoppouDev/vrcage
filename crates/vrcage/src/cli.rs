//! Command line.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde::de::DeserializeOwned;
use vrcage_sandbox::net;

/// Run VRChat in a sandbox with minimum exposure to your system.
#[derive(Parser)]
#[command(version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Start VRChat without Steam.
    Launch {
        /// Arguments for VRChat (`--no-vr` for desktop mode).
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Steam launch option: `vrcage steam %command%`.
    Steam {
        /// Steam's %command%.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Open a shell inside a running sandbox.
    Enter {
        /// The game's own view (inside the Steam Linux Runtime container).
        #[arg(long)]
        game: bool,
        /// Sandbox to enter, by the host PID of its `vrcage inner` process.
        #[arg(long)]
        pid: Option<i32>,
    },
    /// List the processes in a running sandbox.
    Ps {
        #[arg(long)]
        pid: Option<i32>,
    },
    /// Print the merged configuration, or one game's profile.
    Config {
        /// Steam app id of the game.
        app_id: Option<String>,
    },
    /// Check that nothing escapes the sandbox.
    Probe,
    /// Runs inside the sandbox: relay inner half and the game.
    #[command(hide = true)]
    Inner {
        #[arg(long)]
        probe: bool,
        /// The `relay` config section as JSON.
        #[arg(long, value_parser = json::<vrcage_relay::Config>)]
        relay_config: vrcage_relay::Config,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// pasta's command: LAN routes, relay socket and seccomp fds, then bwrap.
    #[command(hide = true)]
    NetnsSetup {
        #[arg(long)]
        relay: PathBuf,
        /// The `network` config section as JSON.
        #[arg(long, value_parser = json::<net::Network>)]
        network_config: net::Network,
        #[arg(last = true)]
        bwrap: Vec<String>,
    },
}

fn json<T: DeserializeOwned>(s: &str) -> serde_json::Result<T> {
    serde_json::from_str(s)
}
