//! The private audio and X servers the sandbox gets instead of the session's.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tracing::{debug, info};

/// A game's `gamescope` settings; unset ones follow the monitor and the desktop mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gamescope {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub refresh: Option<u32>,
    pub fullscreen: Option<bool>,
    /// Extra gamescope arguments.
    pub args: Vec<String>,
}

/// A pulse server on PipeWire with only the modules a client needs and module loading
/// disabled: the session's pulse server would let the sandbox load modules into a host
/// process.
const PULSE_CONF: &str = r#"context.properties = { }
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-rt
      args = { nice.level = -11 rtportal.enabled = false }
      flags = [ ifexists nofail ] }
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-protocol-pulse args = { } }
]
pulse.properties = {
    server.address = [ "unix:@SOCKET@" ]
    server.dbus-name = ""
    pulse.allow-module-loading = false
}
pulse.cmd = [ ]
"#;

/// The private audio and X servers of one session.
pub struct Services {
    pulse: Child,
    gamescope: Child,
    pub pulse_socket: PathBuf,
    pub x_socket: PathBuf,
}

impl Services {
    pub async fn start(
        dir: &Path,
        cfg: &Gamescope,
        desktop: bool,
        timeout: Duration,
    ) -> Result<Self> {
        let (pulse, gamescope) =
            tokio::join!(pulse(dir, timeout), gamescope(dir, cfg, desktop, timeout));
        let (pulse, pulse_socket) = pulse?;
        let (gamescope, x_socket) = gamescope?;
        Ok(Self {
            pulse,
            gamescope,
            pulse_socket,
            x_socket,
        })
    }

    /// Resolves when gamescope exits: the game's window was closed.
    pub async fn window_closed(&mut self) {
        let _ = self.gamescope.wait().await;
    }

    pub async fn stop(mut self) {
        let _ = self.gamescope.start_kill();
        let _ = self.pulse.start_kill();
        let _ = tokio::join!(self.gamescope.wait(), self.pulse.wait());
    }
}

/// Starts the private pulse server; returns it once its socket exists.
async fn pulse(dir: &Path, timeout: Duration) -> Result<(Child, PathBuf)> {
    let socket = dir.join("pulse.sock");
    let conf = dir.join("pulse.conf");
    std::fs::write(
        &conf,
        PULSE_CONF.replace("@SOCKET@", &socket.display().to_string()),
    )?;
    let child = spawn_logged(
        Command::new("pipewire").arg("-c").arg(&conf),
        "pipewire-pulse",
    )
    .context("starting pipewire (pipewire-pulse)")?;
    wait_for(&socket, "the sandbox audio server", timeout).await?;
    Ok((child, socket))
}

/// Starts gamescope as the sandbox's private X server; returns it and its X socket.
async fn gamescope(
    dir: &Path,
    cfg: &Gamescope,
    desktop: bool,
    timeout: Duration,
) -> Result<(Child, PathBuf)> {
    let (w, h, hz) = super::monitor::mode();
    let (w, h, hz) = (
        cfg.width.unwrap_or(w),
        cfg.height.unwrap_or(h),
        cfg.refresh.unwrap_or(hz),
    );
    let fullscreen = cfg.fullscreen.unwrap_or(desktop);
    info!(
        "gamescope at {w}x{h} {hz} Hz{}",
        if fullscreen { ", fullscreen" } else { "" }
    );
    let display_file = dir.join("display");
    let mut cmd = Command::new("gamescope");
    for (flag, v) in [("-w", w), ("-h", h), ("-W", w), ("-H", h), ("-r", hz)] {
        cmd.arg(flag).arg(v.to_string());
    }
    if fullscreen {
        cmd.arg("-f");
    }
    cmd.args(&cfg.args);
    // The nested X server's display is only known to gamescope's child.
    cmd.args([
        "--",
        "sh",
        "-c",
        r#"echo "$DISPLAY" > "$0"; exec sleep infinity"#,
    ])
    .arg(&display_file);
    let child = spawn_logged(&mut cmd, "gamescope").context("starting gamescope")?;
    wait_for(&display_file, "gamescope", timeout).await?;
    let display = std::fs::read_to_string(&display_file)?;
    // ":N" or ":N.screen": the socket is named after N only.
    let n = display
        .trim()
        .trim_start_matches(':')
        .split('.')
        .next()
        .unwrap_or_default();
    let socket = PathBuf::from(format!("/tmp/.X11-unix/X{n}"));
    wait_for(&socket, "gamescope's X server", timeout).await?;
    Ok((child, socket))
}

fn spawn_logged(cmd: &mut Command, name: &'static str) -> std::io::Result<Child> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    forward(child.stdout.take(), name);
    forward(child.stderr.take(), name);
    Ok(child)
}

fn forward(stream: Option<impl AsyncRead + Unpin + Send + 'static>, name: &'static str) {
    let Some(stream) = stream else { return };
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            debug!(target: "vrcage::child", "{name}: {line}");
        }
    });
}

async fn wait_for(path: &Path, what: &str, timeout: Duration) -> Result<()> {
    let step = Duration::from_millis(100);
    for _ in 0..timeout.div_duration_f64(step).ceil() as u32 {
        if path.exists()
            && std::fs::metadata(path)
                .map(|m| m.len() > 0 || !m.is_file())
                .unwrap_or(false)
        {
            return Ok(());
        }
        tokio::time::sleep(step).await;
    }
    bail!("{what} did not start")
}
