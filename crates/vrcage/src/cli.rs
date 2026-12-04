//! Command line.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Run VRChat in a sandbox with minimum exposure to your system.
#[derive(Parser)]
#[command(version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

/// Options shared by every way of starting a sandbox.
#[derive(Args, Clone, Default)]
pub struct SandboxOpts {
    /// Share a host path read-write with the sandbox (repeatable).
    #[arg(long = "share", value_name = "PATH")]
    pub shares: Vec<PathBuf>,
    /// Give a game other than VRChat the VR runtimes (VRChat always gets them).
    #[arg(long)]
    pub vr: bool,
    /// Let VRChat reach SteamVR; shares the host's /dev/shm (experimental).
    #[arg(long)]
    pub steamvr_ipc: bool,
    /// Let the game reach the Steam client (Steam login, achievements, DRM). Weakens the
    /// sandbox: it shares the host's process list and /dev/shm.
    #[arg(long)]
    pub steam_client: bool,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Start VRChat without Steam.
    Launch {
        /// Desktop mode instead of VR.
        #[arg(long)]
        no_vr: bool,
        /// Skip Easy Anti-Cheat (VRChat's offline testing mode).
        #[arg(long)]
        no_eac: bool,
        /// Proton directory or script (default: the one Steam used last).
        #[arg(long)]
        proton: Option<PathBuf>,
        #[command(flatten)]
        opts: SandboxOpts,
        /// Extra arguments for VRChat.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Steam launch option: `vrcage steam %command%`.
    Steam {
        /// Skip Easy Anti-Cheat (VRChat's offline testing mode).
        #[arg(long)]
        no_eac: bool,
        #[command(flatten)]
        opts: SandboxOpts,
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
    Probe {
        #[command(flatten)]
        opts: SandboxOpts,
    },
    /// Runs inside the sandbox: relay inner half and the game.
    #[command(hide = true)]
    Inner {
        #[arg(long)]
        probe: bool,
        /// The `relay` config section as JSON.
        #[arg(long)]
        relay_config: String,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// pasta's command: LAN routes, relay socket and seccomp fds, then bwrap.
    #[command(hide = true)]
    NetnsSetup {
        #[arg(long)]
        relay: PathBuf,
        /// The `network` config section as JSON.
        #[arg(long)]
        network_config: String,
        #[arg(last = true)]
        bwrap: Vec<String>,
    },
}
