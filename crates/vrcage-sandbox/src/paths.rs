//! Steam, prefix and game locations.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::APP_ID;

#[derive(Debug, Clone)]
pub struct SteamPaths {
    /// Steam install root (resolved, no symlinks).
    pub root: PathBuf,
    /// VRChat's Proton prefix directory (`compatdata/<app id>`).
    pub compat: PathBuf,
    /// VRChat's install directory.
    pub game: PathBuf,
    /// VRChat's directory in Steam's shader cache.
    pub shader_cache: PathBuf,
}

impl SteamPaths {
    /// `root` and `compat` come from Steam's environment when it launched us.
    pub fn discover(home: &Path, root: Option<PathBuf>, compat: Option<PathBuf>) -> Result<Self> {
        let root = root.unwrap_or_else(|| home.join(".local/share/Steam"));
        let root = root
            .canonicalize()
            .with_context(|| format!("Steam not found at {}", root.display()))?;
        let apps = root.join("steamapps");
        let game = apps.join("common/VRChat");
        if !game.is_dir() {
            bail!("VRChat is not installed at {}", game.display());
        }
        Ok(Self {
            compat: compat.unwrap_or_else(|| apps.join("compatdata").join(APP_ID)),
            shader_cache: apps.join("shadercache").join(APP_ID),
            game,
            root,
        })
    }

    /// Steam runtime parts Proton and pressure-vessel load. Never the Steam client
    /// (`linux32`, `linux64`), its pipe and pid files, `registry.vdf`, `config.vdf`,
    /// `userdata`, the overlay or the client DLLs.
    pub fn runtime_parts(&self) -> Vec<PathBuf> {
        [
            "ubuntu12_32",
            "ubuntu12_64",
            "steamrt32",
            "steamrt64",
            "legacycompat",
            "compatibilitytools.d",
        ]
        .iter()
        .map(|p| self.root.join(p))
        .collect()
    }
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
