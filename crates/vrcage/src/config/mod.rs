//! The configuration: built-in defaults with the user's HCL files merged over them.

mod load;

use std::collections::BTreeMap;
use std::path::{Component, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use vrcage_sandbox::{net, paths, vr};

pub use load::load;

use crate::services::Gamescope;
use crate::session::Timeouts;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub steam: paths::Steam,
    pub network: net::Network,
    pub vr: vr::Sockets,
    pub relay: vrcage_relay::Config,
    pub timeouts: Timeouts,
    defaults: hcl::Value,
    game: BTreeMap<String, hcl::Value>,
    /// The user's files that were read, in merge order.
    #[serde(skip)]
    pub files: Vec<PathBuf>,
}

/// What one game gets: `defaults` with its `game "<app id>"` block merged over.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Give the game the VR runtimes.
    pub vr: bool,
    /// Share the host's `/dev/shm` so VRChat can reach SteamVR.
    pub steamvr_ipc: bool,
    /// Let the game reach the Steam client, sharing the host's process list and `/dev/shm`.
    pub steam_client: bool,
    /// VRChat: start through Easy Anti-Cheat.
    pub eac: bool,
    /// VRChat standalone launches: Proton directory or script.
    pub proton: Option<PathBuf>,
    /// Host paths shared read-write.
    pub share: Vec<PathBuf>,
    /// Variables set in the sandbox.
    pub env: BTreeMap<String, String>,
    /// Host variables passed through on top of the built-in allowlist (`NAME` or `PREFIX*`).
    pub pass_env: Vec<String>,
    pub gamescope: Gamescope,
}

impl Profile {
    fn validate(&self) -> Result<()> {
        for s in &self.share {
            if !s.is_absolute() || s.components().any(|c| c == Component::ParentDir) {
                bail!(
                    "share: `{}` is not an absolute path without `..`",
                    s.display()
                );
            }
        }
        Ok(())
    }
}

impl Config {
    pub fn profile(&self, app_id: &str) -> Result<Profile> {
        let mut value = self.defaults.clone();
        let game = self.game.get(app_id);
        if let Some(g) = game {
            load::merge(&mut value, g.clone());
        }
        let section = match game {
            Some(_) => format!("game \"{app_id}\""),
            None => "defaults".to_owned(),
        };
        let profile: Profile = hcl::from_value(value).with_context(|| section.clone())?;
        profile.validate().context(section)?;
        Ok(profile)
    }

    fn validate(&self) -> Result<()> {
        self.steam.validate()?;
        self.network.validate()?;
        self.vr.validate()?;
        self.relay.validate()?;
        self.timeouts.validate()?;
        self.profile("")?;
        for id in self.game.keys() {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                bail!("game \"{id}\": labels are Steam app ids");
            }
            self.profile(id)?;
        }
        Ok(())
    }
}

/// `vrcage config`: the merged configuration, or one game's profile, as HCL.
pub fn show(app_id: Option<&str>) -> Result<()> {
    let cfg = load()?;
    let files: String = cfg
        .files
        .iter()
        .map(|f| format!(", {}", f.display()))
        .collect();
    println!("# built-in{files}");
    let out = match app_id {
        Some(id) => hcl::to_string(&cfg.profile(id)?)?,
        None => hcl::to_string(&cfg)?,
    };
    print!("{out}");
    Ok(())
}
