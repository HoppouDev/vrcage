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
    /// The session's Wayland socket.
    pub wayland_socket: Option<PathBuf>,
    /// Host path of the private pulse server's socket.
    pub pulse_socket: PathBuf,
    /// Host path of the private X server's socket.
    pub x_socket: PathBuf,
    /// Private shader cache mounted over the game's Steam shader cache.
    pub shader_cache: PathBuf,
    /// Extra host paths shared read-write (`--share`).
    pub shares: Vec<PathBuf>,
    /// The complete sandbox environment.
    pub env: Vec<(String, String)>,
    /// Let the game reach the Steam client. Costs isolation: the sandbox shares the
    /// host's process namespace and `/dev/shm`, so the game can see host processes
    /// and, through `/proc/<pid>/root`, read what they can.
    pub steam_client: bool,
}
