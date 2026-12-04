mod cli;
mod command;
mod config;
mod dirs;
mod enter;
mod inner;
mod netns;
mod probe;
mod ps;
mod services;
mod session;
mod sessions;

use std::os::unix::process::CommandExt;

use anyhow::{Context, Result, bail};
use clap::Parser;
use tracing_subscriber::EnvFilter;

use cli::{Cli, Cmd};
use session::Spec;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // vrchat_osc warns about every malformed mDNS record from other devices.
            EnvFilter::new("info,vrchat_osc::mdns::utils=off")
        }))
        .with_writer(std::io::stderr)
        .compact()
        .without_time()
        .init();

    let code = match Cli::parse().cmd {
        Cmd::Launch { args } => launch(args).await?,
        Cmd::Steam { command } => steam(command).await?,
        Cmd::Inner {
            probe,
            relay_config,
            command,
        } => inner::run(probe, &relay_config, &command).await?,
        Cmd::NetnsSetup {
            relay,
            network_config,
            bwrap,
        } => {
            netns::run(&relay, &network_config, &bwrap)?;
            0
        }
        Cmd::Enter { game, pid } => {
            enter::run(game, pid)?;
            0
        }
        Cmd::Ps { pid } => {
            ps::run(pid)?;
            0
        }
        Cmd::Config { app_id } => {
            config::show(app_id.as_deref())?;
            0
        }
        Cmd::Probe => probe::run().await?,
    };
    std::process::exit(code);
}

/// VRChat without Steam, with the command Steam would run.
async fn launch(args: Vec<String>) -> Result<i32> {
    session::ensure_tools()?;
    let cfg = config::load()?;
    let profile = cfg.profile(vrcage_sandbox::VRCHAT_APP_ID)?;
    let steam = dirs::steam_root(&cfg.steam);
    let inner = command::standalone(&steam, profile.proton.as_deref(), profile.eac, &args)?;
    let mut extra_env = if profile.vr { vr_env() } else { Vec::new() };
    extra_env.extend([
        (
            "STEAM_COMPAT_CLIENT_INSTALL_PATH".into(),
            steam.display().to_string(),
        ),
        (
            "STEAM_COMPAT_DATA_PATH".into(),
            steam
                .join("steamapps/compatdata")
                .join(vrcage_sandbox::VRCHAT_APP_ID)
                .display()
                .to_string(),
        ),
    ]);
    session::run(
        Spec {
            app_id: vrcage_sandbox::VRCHAT_APP_ID.into(),
            desktop: command::desktop_mode(&args),
            inner,
            profile,
            extra_env,
            probe: false,
        },
        &cfg,
    )
    .await
}

/// Steam mode, for any game Steam runs through the Steam Linux Runtime. Steam's launch
/// wrapper and reaper must stay on the host and be this process's ancestors, so the
/// first call re-runs `vrcage steam` under them with only the sandboxed part; that
/// second call is the supervisor.
async fn steam(command: Vec<String>) -> Result<i32> {
    if let Some(flag) = command.first().filter(|a| a.starts_with('-')) {
        bail!(
            "unknown option {flag}: sandbox options are set in ~/.config/vrcage (see `vrcage config`)"
        );
    }
    let mut split = command::split(&command)
        .context("not a Steam Linux Runtime launch; refusing to run unsandboxed")?;
    if !split.host.is_empty() {
        let exe = std::env::current_exe()?;
        let mut cmd = std::process::Command::new(&split.host[0]);
        cmd.args(&split.host[1..])
            .arg(exe)
            .args(["steam", "--"])
            .args(split.inner);
        // The reaper's `AppId=` names the game when Steam's environment doesn't.
        if std::env::var_os("SteamAppId").is_none()
            && let Some(id) = split.host.iter().find_map(|a| a.strip_prefix("AppId="))
        {
            cmd.env("SteamAppId", id);
        }
        return Err(cmd.exec().into());
    }
    session::ensure_tools()?;
    let cfg = config::load()?;
    let app_id = std::env::var("SteamAppId")
        .or_else(|_| std::env::var("STEAM_COMPAT_APP_ID"))
        .context("Steam didn't say which game this is (no SteamAppId)")?;
    let profile = cfg.profile(&app_id)?;
    let vrchat = app_id == vrcage_sandbox::VRCHAT_APP_ID;
    if vrchat && !profile.eac {
        command::skip_eac(&mut split.inner);
    }
    if vrchat {
        command::remember(&split.inner)?;
    }
    let extra_env = if profile.vr { vr_env() } else { Vec::new() };
    // VRChat picks VR or desktop with --no-vr; other games are desktop games here.
    let desktop = !vrchat || command::desktop_mode(&split.inner);
    session::run(
        Spec {
            app_id,
            desktop,
            inner: split.inner,
            profile,
            extra_env,
            probe: false,
        },
        &cfg,
    )
    .await
}

/// Imports the host's OpenXR runtime into the Steam Linux Runtime, for VR sessions only:
/// in other games DXVK would also request the runtime's Vulkan extensions, which can make
/// device creation fail.
fn vr_env() -> Vec<(String, String)> {
    vec![(
        "PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES".into(),
        "1".into(),
    )]
}
