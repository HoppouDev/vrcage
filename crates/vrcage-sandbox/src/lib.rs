//! What the sandbox sees: bubblewrap and pasta arguments built from discovered facts.
//!
//! Discovery reads the filesystem; everything else is pure, so the security
//! invariants of the generated arguments are unit-testable.

pub mod bwrap;
pub mod env;
pub mod gpu;
pub mod net;
pub mod paths;
pub mod seccomp;
pub mod vr;

use std::path::PathBuf;

/// VRChat's Steam app id: the app `vrcage launch` and `vrcage probe` run.
pub const VRCHAT_APP_ID: &str = "438100";
/// File descriptor the relay socket is placed on before bwrap starts.
pub const RELAY_FD: i32 = 3;
/// File descriptor the seccomp program is placed on before bwrap starts.
pub const SECCOMP_FD: i32 = 4;

/// Everything the sandbox layout depends on, discovered on the host.
#[derive(Debug, Clone)]
pub struct Facts {
    pub home: PathBuf,
    /// The host's `$XDG_RUNTIME_DIR`; the sandbox gets an empty one at the same path.
    pub runtime_dir: PathBuf,
    pub steam: paths::SteamPaths,
    /// Steam Linux Runtime directory (the entry point's parent), mounted behind a throwaway overlay.
    pub runtime: PathBuf,
    /// Proton directory, read-only.
    pub proton: Option<PathBuf>,
    /// This binary, mounted read-only so `vrcage inner` can run inside.
    pub exe: PathBuf,
    /// `~/.steam` symlinks as (target, link).
    pub steam_links: Vec<(PathBuf, PathBuf)>,
    pub gpu: Vec<gpu::GpuNode>,
    pub vr: vr::VrMounts,
    /// Host path of the private pulse server's socket.
    pub pulse_socket: PathBuf,
    /// Host path of the private X server's socket.
    pub x_socket: PathBuf,
    /// The private X server's display number inside the sandbox.
    pub x_display: u32,
    /// Private shader cache mounted over the game's Steam shader cache.
    pub shader_cache: PathBuf,
    /// Host paths shared read-write, as (resolved host path, path in the sandbox).
    pub shares: Vec<(PathBuf, PathBuf)>,
    /// The complete sandbox environment.
    pub env: Vec<(String, String)>,
    /// Let the game reach the Steam client. Costs isolation: the sandbox shares the
    /// host's process namespace and `/dev/shm`, so the game can list host processes.
    pub steam_client: bool,
}

/// A display number for the private X server inside a sandbox in the host's network
/// namespace (`steam_client`): one no host X server listens on, abstract or file, given
/// `/proc/net/unix`. Clients try `:N`'s abstract socket first; with no listener that fails
/// as not found and they fall back to the mounted file, whereas a host server's abstract
/// socket would be denied by Landlock, which libxcb does not fall back from.
pub fn unused_display(net_unix: &str) -> u32 {
    (100..)
        .find(|n| {
            let name = format!("/tmp/.X11-unix/X{n}");
            !net_unix.lines().any(|l| l.ends_with(&name))
        })
        .unwrap()
}

#[test]
fn unused_display_skips_listening_servers() {
    let net_unix = "Num RefCount Protocol Flags Type St Inode Path\n\
        0: 00000002 00000000 00010000 0001 01 1 @/tmp/.X11-unix/X100\n\
        0: 00000002 00000000 00010000 0001 01 2 /tmp/.X11-unix/X101\n\
        0: 00000002 00000000 00010000 0001 01 3 /tmp/.X11-unix/X1020\n";
    assert_eq!(unused_display(net_unix), 102);
}
