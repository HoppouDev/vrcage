//! The supervisor: owns every process of a session and tears all of it down together.

use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use tokio::net::UnixListener;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{info, warn};
use vrcage_relay::Side;
use vrcage_sandbox::{Facts, SECCOMP_FD, bwrap, env, gpu, net, paths, seccomp, vr};

use crate::config::{Config, Profile};
use crate::services;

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
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let runtime_dir =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?);
    let game = std::env::var_os("STEAM_COMPAT_INSTALL_PATH")
        .map(PathBuf::from)
        .or_else(|| paths::game_dir_of(crate::command::game_part(&spec.inner)));
    let steam = paths::SteamPaths::discover(
        &crate::command::steam_root(&cfg.steam),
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
        (spawn_bwrap(&facts, &spec.inner)?, None)
    } else {
        let (pasta, relay) = spawn_pasta(&facts, &spec.inner, spec.probe, &exe, dir, cfg).await?;
        (pasta, Some(relay))
    };

    let grace = Duration::from_secs(cfg.timeouts.stop);
    let code = tokio::select! {
        status = sandbox.wait() => status?.code().unwrap_or(1),
        _ = gamescope.wait() => {
            info!("window closed, stopping the sandbox");
            stop(&mut sandbox, grace).await
        }
        _ = term.recv() => stop(&mut sandbox, grace).await,
        _ = int.recv() => stop(&mut sandbox, grace).await,
    };
    if let Some(relay) = relay {
        relay.abort();
    }
    let _ = gamescope.start_kill();
    let _ = pulse.start_kill();
    let _ = tokio::join!(gamescope.wait(), pulse.wait());
    Ok(code)
}

/// The normal sandbox: pasta in front (own network namespace), `netns-setup`, bwrap,
/// then `vrcage inner`. Returns pasta and the host relay once the inner half connected.
async fn spawn_pasta(
    facts: &Facts,
    inner: &[String],
    probe: bool,
    exe: &Path,
    dir: &Path,
    cfg: &Config,
) -> Result<(Child, tokio::task::JoinHandle<()>)> {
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
fn spawn_bwrap(facts: &Facts, inner: &[String]) -> Result<Child> {
    let (reader, mut writer) = std::io::pipe()?;
    std::io::Write::write_all(&mut writer, &seccomp::bpf_bytes())?;
    drop(writer);
    let fd = reader.as_raw_fd();
    let ruleset = landlock_ruleset();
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
                use nix::libc::{PR_SET_NO_NEW_PRIVS, SYS_landlock_restrict_self, prctl, syscall};
                if prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0
                    || syscall(SYS_landlock_restrict_self, rfd, 0) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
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

/// A Landlock ruleset that only scopes signals and abstract unix sockets. Being in any
/// Landlock domain already denies ptrace access, including the reads behind
/// `/proc/<pid>/{root,cwd,environ,fd,maps,mem}`, to every process outside it.
fn landlock_ruleset() -> Option<std::os::fd::OwnedFd> {
    use nix::libc::{SYS_landlock_create_ruleset, syscall};
    use std::os::fd::FromRawFd;
    #[repr(C)]
    struct Attr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }
    const VERSION: u32 = 1;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1;
    const SCOPE_SIGNAL: u64 = 2;
    // SAFETY: the version query takes no attribute; the ruleset call reads `attr` only.
    let abi = unsafe { syscall(SYS_landlock_create_ruleset, 0usize, 0usize, VERSION) };
    if abi < 6 {
        warn!(
            "Landlock ABI 6 or newer is unavailable: the game can read other processes through /proc"
        );
        return None;
    }
    let attr = Attr {
        handled_access_fs: 0,
        handled_access_net: 0,
        scoped: SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL,
    };
    let fd = unsafe {
        syscall(
            SYS_landlock_create_ruleset,
            &attr as *const Attr,
            size_of::<Attr>(),
            0u32,
        )
    };
    if fd < 0 {
        warn!(
            "creating the Landlock ruleset failed ({}): the game can read other processes through /proc",
            std::io::Error::last_os_error()
        );
        return None;
    }
    // SAFETY: a fresh fd the kernel just returned.
    Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) })
}

/// Ending pasta (or bwrap itself) ends bwrap's sandbox (`--die-with-parent`).
async fn stop(pasta: &mut Child, grace: Duration) -> i32 {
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
