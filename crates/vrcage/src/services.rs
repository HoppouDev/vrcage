//! Host services the sandbox gets instead of the session's: an audio server, an X
//! server, and the monitor mode the X server should run at.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tracing::{debug, info};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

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

/// Starts the private pulse server; returns it once its socket exists.
pub async fn pulse(dir: &Path, timeout: Duration) -> Result<(Child, PathBuf)> {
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
pub async fn gamescope(
    dir: &Path,
    cfg: &Gamescope,
    desktop: bool,
    timeout: Duration,
) -> Result<(Child, PathBuf)> {
    let (w, h, hz) = monitor_mode();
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

#[derive(Default)]
struct Outputs {
    /// Current modes: (width, height, refresh in mHz).
    modes: Vec<(i32, i32, i32)>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(
        _: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "wl_output"
        {
            registry.bind::<wl_output::WlOutput, _, _>(name, version.min(2), qh, ());
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            width,
            height,
            refresh,
        } = event
            && flags.contains(wl_output::Mode::Current)
        {
            state.modes.push((width, height, refresh));
        }
    }
}

/// The highest-refresh current mode of any output, from the compositor itself, so it
/// works on every Wayland desktop. Falls back to 1920x1080 at 60 Hz.
pub fn monitor_mode() -> (u32, u32, u32) {
    let read = || -> Option<(u32, u32, u32)> {
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut outputs = Outputs::default();
        queue.roundtrip(&mut outputs).ok()?;
        queue.roundtrip(&mut outputs).ok()?;
        let (w, h, mhz) = outputs.modes.into_iter().max_by_key(|m| m.2)?;
        Some((w as u32, h as u32, ((mhz + 500) / 1000) as u32))
    };
    read().unwrap_or((1920, 1080, 60))
}
