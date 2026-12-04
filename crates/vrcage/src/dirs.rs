//! Host directories, from the environment.

use std::path::PathBuf;

use anyhow::{Context, Result};
use vrcage_sandbox::paths;

fn var(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .with_context(|| format!("{name} is not set"))
}

pub fn home() -> Result<PathBuf> {
    var("HOME")
}

pub fn runtime_dir() -> Result<PathBuf> {
    var("XDG_RUNTIME_DIR")
}

/// `$XDG_CONFIG_HOME/vrcage`, by default `~/.config/vrcage`.
pub fn config_dir() -> Result<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME/vrcage`, by default `~/.local/state/vrcage`.
pub fn state_dir() -> Result<PathBuf> {
    xdg("XDG_STATE_HOME", ".local/state")
}

fn xdg(name: &str, default: &str) -> Result<PathBuf> {
    let base = match var(name) {
        Ok(dir) => dir,
        Err(_) => home()?.join(default),
    };
    Ok(base.join("vrcage"))
}

/// Steam's install root: from Steam's environment when it launched us, else the config's.
pub fn steam_root(steam: &paths::Steam) -> PathBuf {
    std::env::var_os("STEAM_COMPAT_CLIENT_INSTALL_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| steam.root.clone())
}
