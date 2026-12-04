//! Steam, prefix and game locations.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The `steam` config section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steam {
    /// Install root when Steam's environment names none.
    pub root: PathBuf,
    /// Directories in the root that Proton and pressure-vessel load, read-only.
    pub runtime_parts: Vec<String>,
}

/// The Steam client and user data: never a runtime part.
const STEAM_PRIVATE: &[&str] = &[
    "config",
    "userdata",
    "linux32",
    "linux64",
    "steamapps",
    "appcache",
    "depotcache",
    "logs",
    "package",
    "steamui",
    "clientui",
];

impl Steam {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_absolute() {
            bail!("steam.root: `{}` is not absolute", self.root.display());
        }
        for part in &self.runtime_parts {
            let plain = matches!(
                Path::new(part).components().collect::<Vec<_>>()[..],
                [Component::Normal(_)]
            );
            if !plain || STEAM_PRIVATE.contains(&part.as_str()) {
                bail!("steam.runtime_parts: `{part}` is not allowed");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct SteamPaths {
    /// Steam install root (resolved, no symlinks).
    pub root: PathBuf,
    /// The game's Proton prefix directory (`compatdata/<app id>`).
    pub compat: PathBuf,
    /// The game's install directory.
    pub game: PathBuf,
    /// The game's directory in Steam's shader cache.
    pub shader_cache: PathBuf,
    /// The game's Workshop downloads, in the game's library.
    pub workshop: PathBuf,
    /// Steam runtime directories Proton and pressure-vessel load.
    pub runtime_parts: Vec<PathBuf>,
}

impl SteamPaths {
    /// `compat` and `game` come from Steam's environment when it launched us; without
    /// them only VRChat's locations are known.
    pub fn discover(
        root: &Path,
        runtime_parts: &[String],
        app_id: &str,
        compat: Option<PathBuf>,
        game: Option<PathBuf>,
    ) -> Result<Self> {
        let root = root
            .canonicalize()
            .with_context(|| format!("Steam not found at {}", root.display()))?;
        let apps = root.join("steamapps");
        let game = match game {
            Some(g) => g,
            None if app_id == crate::VRCHAT_APP_ID => apps.join("common/VRChat"),
            None => bail!("don't know where app {app_id} is installed"),
        };
        if !game.is_dir() {
            bail!("{} is not installed", game.display());
        }
        // <library>/steamapps/common/<game> → <library>/steamapps/workshop/content/<app id>
        let workshop = game
            .parent()
            .and_then(Path::parent)
            .unwrap_or(&apps)
            .join("workshop/content")
            .join(app_id);
        Ok(Self {
            compat: compat.unwrap_or_else(|| apps.join("compatdata").join(app_id)),
            workshop,
            shader_cache: apps.join("shadercache").join(app_id),
            runtime_parts: runtime_parts.iter().map(|p| root.join(p)).collect(),
            game,
            root,
        })
    }
}

/// `share` resolved, unless it is, sits inside or contains a path the sandbox must not
/// get: kernel interfaces, the session's runtime directory and X sockets, or the Steam
/// client's data.
pub fn check_share(
    share: &Path,
    home: &Path,
    runtime_dir: &Path,
    steam_root: &Path,
) -> Result<PathBuf> {
    let real = share
        .canonicalize()
        .with_context(|| format!("share {}", share.display()))?;
    let protected = ["/proc", "/sys", "/dev", "/run", "/tmp/.X11-unix"]
        .map(PathBuf::from)
        .into_iter()
        .chain(["config", "userdata", "linux32", "linux64"].map(|p| steam_root.join(p)))
        .chain([runtime_dir.to_owned(), home.join(".steam")]);
    for p in protected {
        let p = p.canonicalize().unwrap_or(p);
        // The share is mounted at its own path too, so that path must be clear as well.
        if [&real, share]
            .iter()
            .any(|s| s.starts_with(&p) || p.starts_with(s))
        {
            bail!("share {} overlaps {}", share.display(), p.display());
        }
    }
    Ok(real)
}

/// `~/.steam` entries are symlinks into the Steam root. Binding a symlink would
/// mount its whole target, so the sandbox recreates them as symlinks.
pub fn steam_links(home: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(dir) = home.join(".steam").read_dir() else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| Some((e.path().read_link().ok()?, e.path())))
        .collect()
}

/// The install directory in the game part of a Steam command (what follows the runtime
/// and Proton): the `steamapps/common/<name>` prefix of the first argument that has one.
pub fn game_dir_of(args: &[String]) -> Option<PathBuf> {
    args.iter().find_map(|a| {
        let (base, rest) = a.split_once("/steamapps/common/")?;
        let name = rest.split('/').next().filter(|n| !n.is_empty())?;
        Some(PathBuf::from(format!("{base}/steamapps/common/{name}")))
    })
}

#[test]
fn shares_never_reach_protected_paths() {
    let check = |s: &str| {
        check_share(
            Path::new(s),
            Path::new("/usr"),
            Path::new("/run/user/1000"),
            Path::new("/opt/steam"),
        )
    };
    assert!(check("/usr/share").is_ok());
    for bad in ["/", "/usr", "/proc/self", "/tmp", "/dev/shm", "/sys"] {
        assert!(check(bad).is_err(), "{bad} shared");
    }
}

#[test]
fn finds_the_game_dir_in_a_steam_command() {
    let game = [
        "/s/steamapps/common/Half-Life 2/hl2.exe".to_owned(),
        "-novid".to_owned(),
    ];
    assert_eq!(
        game_dir_of(&game).unwrap(),
        Path::new("/s/steamapps/common/Half-Life 2")
    );
    assert!(game_dir_of(&["-novid".to_owned()]).is_none());
}
