//! The game command: Steam's `%command%` or one assembled for standalone launches.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Steam's install root: from Steam's environment when it launched us, else the default.
pub fn steam_root() -> Result<PathBuf> {
    match std::env::var_os("STEAM_COMPAT_CLIENT_INSTALL_PATH") {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".local/share/Steam"),
        ),
    }
}

/// Steam's command split at the Steam Linux Runtime entry point.
#[derive(Debug, PartialEq)]
pub struct Split {
    /// Steam's launch wrapper and reaper: they stay on the host.
    pub host: Vec<String>,
    /// Entry point, Proton and the game: they run in the sandbox.
    pub inner: Vec<String>,
}

pub fn split(command: &[String]) -> Option<Split> {
    let at = command
        .iter()
        .position(|a| a.ends_with("/_v2-entry-point"))?;
    Some(Split {
        host: command[..at].to_vec(),
        inner: command[at..].to_vec(),
    })
}

/// `launch.exe` starts the game through Easy Anti-Cheat; `VRChat.exe` starts it directly.
pub fn skip_eac(inner: &mut [String]) {
    for a in inner {
        if let Some(dir) = a.strip_suffix("/VRChat/launch.exe") {
            *a = format!("{dir}/VRChat/VRChat.exe");
        }
    }
}

/// The game part of the sandboxed command: what follows the runtime's `--` and, for
/// Proton games, Proton and its verb.
pub fn game_part(inner: &[String]) -> &[String] {
    let Some(sep) = inner.iter().position(|a| a == "--") else {
        return &[];
    };
    let rest = &inner[sep + 1..];
    if rest.first().is_some_and(|a| a.ends_with("/proton")) {
        rest.get(2..).unwrap_or_default()
    } else {
        rest
    }
}

pub fn desktop_mode(inner: &[String]) -> bool {
    inner.iter().any(|a| a == "--no-vr")
}

pub fn proton_of(inner: &[String]) -> Option<PathBuf> {
    inner
        .iter()
        .find(|a| a.ends_with("/proton"))
        .map(PathBuf::from)
}

/// What the last Steam launch used, reused by standalone launches.
#[derive(Debug, Serialize, Deserialize)]
pub struct LastSteam {
    pub entry_point: PathBuf,
    pub proton: PathBuf,
}

fn last_steam_file() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    state.join("vrcage/steam.json")
}

pub fn remember(inner: &[String]) -> Result<()> {
    let (Some(entry), Some(proton)) = (inner.first(), proton_of(inner)) else {
        return Ok(());
    };
    let file = last_steam_file();
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(
        &file,
        serde_json::to_vec(&LastSteam {
            entry_point: entry.into(),
            proton,
        })?,
    )?;
    Ok(())
}

fn last_steam() -> Option<LastSteam> {
    std::fs::read(last_steam_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

/// The Steam Linux Runtime entry point the last Steam launch used, or the default one.
pub fn entry_point(steam: &Path) -> PathBuf {
    last_steam()
        .map(|l| l.entry_point)
        .unwrap_or_else(|| steam.join("steamapps/common/SteamLinuxRuntime_4/_v2-entry-point"))
}

/// The command Steam would run, for launches without Steam.
pub fn standalone(
    steam: &Path,
    proton: Option<&Path>,
    no_eac: bool,
    args: &[String],
) -> Result<Vec<String>> {
    let last = last_steam();
    let entry = entry_point(steam);
    let proton = match proton {
        Some(p) if p.is_dir() => p.join("proton"),
        Some(p) => p.to_owned(),
        None => last
            .map(|l| l.proton)
            .context("no Proton known yet: launch VRChat from Steam once, or pass --proton")?,
    };
    for p in [&entry, &proton] {
        if !p.exists() {
            bail!("{} does not exist", p.display());
        }
    }
    let exe = if no_eac { "VRChat.exe" } else { "launch.exe" };
    let game = steam.join("steamapps/common/VRChat").join(exe);
    let mut cmd: Vec<String> = [
        entry.display().to_string(),
        "--verb=waitforexitandrun".into(),
        "--".into(),
        proton.display().to_string(),
        "waitforexitandrun".into(),
        game.display().to_string(),
        "--enable-avpro-in-proton".into(),
    ]
    .into();
    cmd.extend_from_slice(args);
    Ok(cmd)
}

#[test]
fn splits_steam_command_and_skips_eac() {
    let cmd: Vec<String> = [
        "/s/steamrt64/steam-launch-wrapper",
        "--",
        "/s/steamrt64/reaper",
        "SteamLaunch",
        "AppId=438100",
        "--",
        "/s/steamapps/common/SteamLinuxRuntime_4/_v2-entry-point",
        "--verb=waitforexitandrun",
        "--",
        "/usr/share/steam/compatibilitytools.d/proton-x/proton",
        "waitforexitandrun",
        "/s/steamapps/common/VRChat/launch.exe",
        "--no-vr",
    ]
    .map(String::from)
    .into();
    let mut s = split(&cmd).unwrap();
    assert_eq!(s.host.len(), 6);
    assert!(s.inner[0].ends_with("_v2-entry-point"));
    assert!(desktop_mode(&s.inner));
    assert_eq!(
        proton_of(&s.inner).unwrap(),
        Path::new("/usr/share/steam/compatibilitytools.d/proton-x/proton")
    );
    assert_eq!(
        game_part(&s.inner)[0],
        "/s/steamapps/common/VRChat/launch.exe"
    );
    skip_eac(&mut s.inner);
    assert_eq!(s.inner[5], "/s/steamapps/common/VRChat/VRChat.exe");
    assert!(split(&["/bin/true".to_owned()]).is_none());
}
