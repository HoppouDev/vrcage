//! The supervisor: owns every process of a session and tears all of it down together.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{info, warn};
use vrcage_sandbox::{Facts, env, gpu, paths, vr};

use crate::config::{Config, Profile};

pub mod inner;
mod landlock;
mod monitor;
pub mod netns;
mod sandbox;
mod services;

pub use services::Gamescope;
use services::Services;

/// The `timeouts` config section, in seconds.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeouts {
    /// For the sandbox to connect to the relay.
    pub relay_connect: u64,
    /// For the sandbox to exit after SIGTERM.
    pub stop: u64,
    /// For the audio and X servers to come up.
    pub service_start: u64,
}

impl Timeouts {
    pub fn validate(&self) -> Result<()> {
        if [self.relay_connect, self.stop, self.service_start].contains(&0) {
            bail!("timeouts: must be nonzero");
        }
        Ok(())
    }
}

/// What to run in the sandbox.
pub struct Spec {
    /// Steam app id of the game.
    pub app_id: String,
    /// Entry point, Proton and the game (or nothing extra for a probe).
    pub inner: Vec<String>,
    pub profile: Profile,
    /// Variables the game needs on top of the host's (standalone launches set Steam's).
    pub extra_env: Vec<(String, String)>,
    pub desktop: bool,
    /// Run `vrcage inner --probe` instead of the game.
    pub probe: bool,
}

/// Imports the host's OpenXR runtime into the Steam Linux Runtime, for VR sessions only:
/// in other games DXVK would also request the runtime's Vulkan extensions, which can make
/// device creation fail.
const VR_ENV: (&str, &str) = ("PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES", "1");

pub async fn run(spec: Spec, cfg: &Config) -> Result<i32> {
    ensure_tools()?;
    info!("app {}", spec.app_id);
    let host = Locations::discover(&spec, cfg)?;

    // Two sandboxes on one Wine prefix would corrupt it.
    std::fs::create_dir_all(&host.steam.compat)?;
    let prefix = std::fs::File::open(&host.steam.compat)?;
    let _lock = Flock::lock(prefix, FlockArg::LockExclusiveNonblock)
        .map_err(|_| anyhow::anyhow!("this game is already running in a sandbox"))?;

    let dir = session_dir(&host.runtime_dir)?;
    let result = supervise(&spec, cfg, host, &dir).await;
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Host locations a session needs, found before anything starts.
struct Locations {
    home: PathBuf,
    runtime_dir: PathBuf,
    steam: paths::SteamPaths,
    /// Steam Linux Runtime directory: the entry point's.
    runtime: PathBuf,
    proton: Option<PathBuf>,
}

impl Locations {
    fn discover(spec: &Spec, cfg: &Config) -> Result<Self> {
        let game = std::env::var_os("STEAM_COMPAT_INSTALL_PATH")
            .map(PathBuf::from)
            .or_else(|| paths::game_dir_of(crate::command::game_part(&spec.inner)));
        let steam = paths::SteamPaths::discover(
            &crate::dirs::steam_root(&cfg.steam),
            &cfg.steam.runtime_parts,
            &spec.app_id,
            std::env::var_os("STEAM_COMPAT_DATA_PATH").map(PathBuf::from),
            game,
        )?;
        let entry = spec.inner.first().context("empty game command")?;
        Ok(Self {
            home: crate::dirs::home()?,
            runtime_dir: crate::dirs::runtime_dir()?,
            steam,
            runtime: Path::new(entry)
                .parent()
                .context("entry point has no directory")?
                .to_owned(),
            proton: crate::command::proton_of(&spec.inner)
                .and_then(|p| p.parent().map(Path::to_owned)),
        })
    }
}

/// `$XDG_RUNTIME_DIR/vrcage-<pid>`, private to this session; leftovers of killed
/// sessions are removed first.
fn session_dir(runtime_dir: &Path) -> Result<PathBuf> {
    for e in runtime_dir.read_dir()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(pid) = name
            .strip_prefix("vrcage-")
            .and_then(|p| p.parse::<i32>().ok())
            && !Path::new(&format!("/proc/{pid}")).exists()
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let dir = runtime_dir.join(format!("vrcage-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

async fn supervise(spec: &Spec, cfg: &Config, host: Locations, dir: &Path) -> Result<i32> {
    // Handlers first: a signal arriving during startup must not kill the supervisor
    // with its children left behind. It is acted on once startup is done.
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;

    let shares = spec
        .profile
        .share
        .iter()
        .map(|s| {
            let real = paths::check_share(s, &host.home, &host.runtime_dir, &host.steam.root)?;
            Ok((real, s.clone()))
        })
        .collect::<Result<_>>()?;
    let mut services = Services::start(
        dir,
        &spec.profile.gamescope,
        spec.desktop,
        Duration::from_secs(cfg.timeouts.service_start),
    )
    .await?;
    let facts = facts(spec, cfg, host, shares, &services)?;

    let (mut child, relay) = if facts.steam_client {
        // No pasta (it always adds a PID namespace) and no relay: the game shares the
        // host's network and reaches OSC apps directly.
        (sandbox::spawn_bwrap(&facts, &spec.inner)?, None)
    } else {
        let (pasta, relay) =
            sandbox::spawn_pasta(&facts, &spec.inner, spec.probe, dir, cfg).await?;
        (pasta, Some(relay))
    };

    let grace = Duration::from_secs(cfg.timeouts.stop);
    let code = tokio::select! {
        status = child.wait() => status?.code().unwrap_or(1),
        () = services.window_closed() => {
            info!("window closed, stopping the sandbox");
            sandbox::stop(&mut child, grace).await
        }
        _ = term.recv() => sandbox::stop(&mut child, grace).await,
        _ = int.recv() => sandbox::stop(&mut child, grace).await,
    };
    if let Some(relay) = relay {
        relay.abort();
    }
    services.stop().await;
    Ok(code)
}

/// The sandbox layout: the host's locations, the private servers and what the profile
/// lets in.
fn facts(
    spec: &Spec,
    cfg: &Config,
    host: Locations,
    shares: Vec<(PathBuf, PathBuf)>,
    services: &Services,
) -> Result<Facts> {
    let p = &spec.profile;
    if p.steam_client {
        warn!(
            "steam_client: the game can list your processes and their command lines (/proc), and shares /dev/shm"
        );
    }
    // VR runtimes only for VR sessions: mounted into a non-VR game they can break its
    // graphics setup, and they are exposure it doesn't need.
    let (vr, vr_env) = if p.vr {
        (
            vr::discover(&host.home, &cfg.vr, p.steamvr_ipc),
            Some(VR_ENV),
        )
    } else {
        (vr::VrMounts::default(), None)
    };
    for w in &vr.warnings {
        warn!("{w}");
    }
    let shader_cache = host
        .home
        .join(".local/share/vrcage/shadercache")
        .join(&spec.app_id);
    std::fs::create_dir_all(&shader_cache)?;
    // The private X server is display 0 inside its own network namespace; in the
    // host's (steam_client) it needs a number no host X server uses.
    let x_display = if p.steam_client {
        vrcage_sandbox::unused_display(&std::fs::read_to_string("/proc/net/unix")?)
    } else {
        0
    };
    let extra = spec
        .extra_env
        .iter()
        .cloned()
        .chain(vr_env.map(|(k, v)| (k.to_owned(), v.to_owned())))
        .chain(p.env.clone());
    Ok(Facts {
        env: env::sandbox_env(
            std::env::vars().chain(extra),
            &[p.pass_env.clone(), p.env.keys().cloned().collect()].concat(),
            &spec.app_id,
            &host.runtime_dir,
            &format!(":{x_display}"),
            p.steam_client,
        ),
        steam_client: p.steam_client,
        steam_links: paths::steam_links(&host.home),
        gpu: gpu::discover(),
        shares,
        home: host.home,
        runtime_dir: host.runtime_dir,
        steam: host.steam,
        runtime: host.runtime,
        proton: host.proton,
        exe: std::env::current_exe()?,
        vr,
        pulse_socket: services.pulse_socket.clone(),
        x_socket: services.x_socket.clone(),
        x_display,
        shader_cache,
    })
}

fn ensure_tools() -> Result<()> {
    for tool in ["bwrap", "pasta", "gamescope", "pipewire"] {
        let found = std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()));
        if !found {
            bail!("{tool} is not installed");
        }
    }
    Ok(())
}
