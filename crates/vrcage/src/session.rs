//! The supervisor: owns every process of a session and tears all of it down together.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::fcntl::{Flock, FlockArg};
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{info, warn};
use vrcage_relay::Side;
use vrcage_sandbox::{Facts, bwrap, env, gpu, net, paths, vr};

use crate::cli::SandboxOpts;
use crate::services;

/// What to run in the sandbox.
pub struct Spec {
    /// Steam app id of the game.
    pub app_id: String,
    /// Entry point, Proton and the game (or nothing extra for a probe).
    pub inner: Vec<String>,
    pub opts: SandboxOpts,
    /// Variables the game needs on top of the host's (standalone launches set Steam's).
    pub extra_env: Vec<(String, String)>,
    pub desktop: bool,
    /// Run `vrcage inner --probe` instead of the game.
    pub probe: bool,
}

pub async fn run(spec: Spec) -> Result<i32> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let runtime_dir =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?);
    let game = std::env::var_os("STEAM_COMPAT_INSTALL_PATH")
        .map(PathBuf::from)
        .or_else(|| paths::game_dir_of(crate::command::game_part(&spec.inner)));
    let steam = paths::SteamPaths::discover(
        &home,
        &spec.app_id,
        std::env::var_os("STEAM_COMPAT_CLIENT_INSTALL_PATH").map(PathBuf::from),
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
    let result = supervise(spec, home, runtime_dir, steam, runtime, proton, &dir).await;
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
    let relay_path = dir.join("relay.sock");
    let listener = UnixListener::bind(&relay_path)?;
    std::fs::set_permissions(&relay_path, std::fs::Permissions::from_mode(0o600))?;

    let (pulse, gamescope) =
        tokio::join!(services::pulse(dir), services::gamescope(dir, spec.desktop));
    let (mut pulse, pulse_socket) = pulse?;
    let (mut gamescope, x_socket) = gamescope?;

    let vr = vr::discover(&home, &runtime_dir, spec.opts.steamvr_ipc);
    for w in &vr.warnings {
        warn!("{w}");
    }
    let shader_cache = home
        .join(".local/share/vrcage/shadercache")
        .join(&spec.app_id);
    std::fs::create_dir_all(&shader_cache)?;
    let facts = Facts {
        env: env::sandbox_env(
            std::env::vars().chain(spec.extra_env),
            &spec.app_id,
            &runtime_dir,
        ),
        steam_links: paths::steam_links(&home),
        gpu: gpu::discover(),
        wayland_socket: std::env::var_os("WAYLAND_DISPLAY").map(|w| runtime_dir.join(w)),
        shares: spec.opts.shares,
        home,
        runtime_dir,
        steam,
        runtime,
        proton,
        exe: exe.clone(),
        vr,
        pulse_socket,
        x_socket,
        shader_cache,
    };

    let route4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let route6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
    let mut pasta = Command::new("pasta");
    pasta
        .args(net::pasta_args(
            net::default_if4(&route4).as_deref(),
            net::default_if6(&route6).as_deref(),
        ))
        .arg("--")
        .arg(&exe)
        .arg("netns-setup")
        .arg("--relay")
        .arg(&relay_path)
        .arg("--")
        .args(bwrap::args(&facts))
        .arg("--")
        .arg(&exe)
        .arg("inner");
    if spec.probe {
        pasta.arg("--probe");
    }
    pasta.arg("--").args(&spec.inner).kill_on_drop(true);
    let mut pasta = pasta.spawn().context("starting pasta")?;

    // Exactly one connection: the inner half. The socket file goes away right after.
    let (stream, _) = tokio::select! {
        accepted = tokio::time::timeout(Duration::from_secs(30), listener.accept()) => {
            accepted.context("the sandbox never connected to the relay")??
        }
        status = pasta.wait() => bail!("the sandbox exited during startup ({})", status?),
    };
    drop(listener);
    let _ = std::fs::remove_file(&relay_path);
    let relay = tokio::spawn(async move {
        if let Err(e) = vrcage_relay::run(Side::Host, stream).await {
            warn!("relay: {e:#}");
        }
    });

    let code = tokio::select! {
        status = pasta.wait() => status?.code().unwrap_or(1),
        _ = gamescope.wait() => {
            info!("window closed, stopping the sandbox");
            stop(&mut pasta).await
        }
        _ = term.recv() => stop(&mut pasta).await,
        _ = int.recv() => stop(&mut pasta).await,
    };
    relay.abort();
    let _ = gamescope.start_kill();
    let _ = pulse.start_kill();
    let _ = tokio::join!(gamescope.wait(), pulse.wait());
    Ok(code)
}

/// Ending pasta ends bwrap (`--die-with-parent`) and with it the whole sandbox.
async fn stop(pasta: &mut tokio::process::Child) -> i32 {
    if let Some(pid) = pasta.id() {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
    }
    match tokio::time::timeout(Duration::from_secs(5), pasta.wait()).await {
        Ok(Ok(s)) => s.code().unwrap_or(1),
        _ => {
            let _ = pasta.kill().await;
            1
        }
    }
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
