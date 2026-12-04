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

pub async fn run(spec: Spec, cfg: &Config) -> Result<i32> {
    info!("app {}", spec.app_id);
    let home = crate::dirs::home()?;
    let runtime_dir = crate::dirs::runtime_dir()?;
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
    let entry = spec
        .inner
        .first()
        .map(PathBuf::from)
        .context("empty game command")?;
    let runtime = entry
        .parent()
        .context("entry point has no directory")?
        .to_owned();
    let proton =
        crate::command::proton_of(&spec.inner).and_then(|p| p.parent().map(Path::to_owned));

    // Two sandboxes on one Wine prefix would corrupt it.
    std::fs::create_dir_all(&steam.compat)?;
    let prefix = std::fs::File::open(&steam.compat)?;
    let _lock = Flock::lock(prefix, FlockArg::LockExclusiveNonblock)
        .map_err(|_| anyhow::anyhow!("this game is already running in a sandbox"))?;

    let dir = session_dir(&runtime_dir)?;
    let result = supervise(spec, cfg, home, runtime_dir, steam, runtime, proton, &dir).await;
    let _ = std::fs::remove_dir_all(&dir);
    result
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

#[allow(clippy::too_many_arguments)]
async fn supervise(
    spec: Spec,
    cfg: &Config,
    home: PathBuf,
    runtime_dir: PathBuf,
    steam: paths::SteamPaths,
    runtime: PathBuf,
    proton: Option<PathBuf>,
    dir: &Path,
) -> Result<i32> {
    // Handlers first: a signal arriving during startup must not kill the supervisor
    // with its children left behind. It is acted on once startup is done.
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let exe = std::env::current_exe()?;

    let p = &spec.profile;
    let shares = p
        .share
        .iter()
        .map(|s| {
            Ok((
                paths::check_share(s, &home, &runtime_dir, &steam.root)?,
                s.clone(),
            ))
        })
        .collect::<Result<_>>()?;
    let start = Duration::from_secs(cfg.timeouts.service_start);
    let (pulse, gamescope) = tokio::join!(
        services::pulse(dir, start),
        services::gamescope(dir, &p.gamescope, spec.desktop, start)
    );
    let (mut pulse, pulse_socket) = pulse?;
    let (mut gamescope, x_socket) = gamescope?;

    if p.steam_client {
        warn!(
            "steam_client: the game can list your processes and their command lines (/proc), and shares /dev/shm"
        );
    }
    // VR runtimes only for VR sessions: mounted into a non-VR game they can break its
    // graphics setup, and they are exposure it doesn't need.
    let vr = if p.vr {
        vr::discover(&home, &cfg.vr, p.steamvr_ipc)
    } else {
        vr::VrMounts::default()
    };
    for w in &vr.warnings {
        warn!("{w}");
    }
    let shader_cache = home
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
    let display = format!(":{x_display}");
    let facts = Facts {
        env: env::sandbox_env(
            std::env::vars().chain(spec.extra_env).chain(p.env.clone()),
            &[p.pass_env.clone(), p.env.keys().cloned().collect()].concat(),
            &spec.app_id,
            &runtime_dir,
            &display,
            p.steam_client,
        ),
        steam_client: p.steam_client,
        steam_links: paths::steam_links(&home),
        gpu: gpu::discover(),
        shares,
        home,
        runtime_dir,
        steam,
        runtime,
        proton,
        exe: exe.clone(),
        vr,
        pulse_socket,
        x_socket,
        x_display,
        shader_cache,
    };

    let (mut sandbox, relay) = if spec.profile.steam_client {
        // No pasta (it always adds a PID namespace) and no relay: the game shares the
        // host's network and reaches OSC apps directly.
        (sandbox::spawn_bwrap(&facts, &spec.inner)?, None)
    } else {
        let (pasta, relay) =
            sandbox::spawn_pasta(&facts, &spec.inner, spec.probe, &exe, dir, cfg).await?;
        (pasta, Some(relay))
    };

    let grace = Duration::from_secs(cfg.timeouts.stop);
    let code = tokio::select! {
        status = sandbox.wait() => status?.code().unwrap_or(1),
        _ = gamescope.wait() => {
            info!("window closed, stopping the sandbox");
            sandbox::stop(&mut sandbox, grace).await
        }
        _ = term.recv() => sandbox::stop(&mut sandbox, grace).await,
        _ = int.recv() => sandbox::stop(&mut sandbox, grace).await,
    };
    if let Some(relay) = relay {
        relay.abort();
    }
    let _ = gamescope.start_kill();
    let _ = pulse.start_kill();
    let _ = tokio::join!(gamescope.wait(), pulse.wait());
    Ok(code)
}

pub fn ensure_tools() -> Result<()> {
    for tool in ["bwrap", "pasta", "gamescope", "pipewire"] {
        let found = std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()));
        if !found {
            bail!("{tool} is not installed");
        }
    }
    Ok(())
}
