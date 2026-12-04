//! `vrcage steam %command%`, for any game Steam runs through the Steam Linux Runtime.
//!
//! Steam's launch wrapper and reaper must stay on the host and be this process's
//! ancestors, so the first call re-runs `vrcage steam` under them with only the sandboxed
//! part; that second call is the supervisor.

use std::os::unix::process::CommandExt;

use anyhow::{Context, Result, bail};
use vrcage_sandbox::VRCHAT_APP_ID;

use crate::session::{self, Spec};
use crate::{config, game};

pub async fn run(command: Vec<String>) -> Result<i32> {
    if let Some(flag) = command.first().filter(|a| a.starts_with('-')) {
        bail!(
            "unknown option {flag}: sandbox options are set in ~/.config/vrcage (see `vrcage config`)"
        );
    }
    let mut split = game::split(&command)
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
    let cfg = config::load()?;
    let app_id = std::env::var("SteamAppId")
        .or_else(|_| std::env::var("STEAM_COMPAT_APP_ID"))
        .context("Steam didn't say which game this is (no SteamAppId)")?;
    let profile = cfg.profile(&app_id)?;
    let vrchat = app_id == VRCHAT_APP_ID;
    if vrchat && !profile.eac {
        game::skip_eac(&mut split.inner);
    }
    if vrchat {
        game::remember(&split.inner)?;
    }
    // VRChat picks VR or desktop with --no-vr; other games are desktop games here.
    let desktop = !vrchat || game::desktop_mode(&split.inner);
    session::run(
        Spec {
            app_id,
            desktop,
            inner: split.inner,
            profile,
            extra_env: Vec::new(),
            probe: false,
        },
        &cfg,
    )
    .await
}
