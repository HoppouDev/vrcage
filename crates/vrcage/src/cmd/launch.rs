//! `vrcage launch`: VRChat without Steam, with the command Steam would run.

use anyhow::Result;
use vrcage_sandbox::VRCHAT_APP_ID;

use crate::session::{self, Spec};
use crate::{config, dirs, game};

pub async fn run(args: Vec<String>) -> Result<i32> {
    let cfg = config::load()?;
    let profile = cfg.profile(VRCHAT_APP_ID)?;
    let steam = dirs::steam_root(&cfg.steam);
    let inner = game::standalone(&steam, profile.proton.as_deref(), profile.eac, &args)?;
    // What Steam would set.
    let extra_env = vec![
        (
            "STEAM_COMPAT_CLIENT_INSTALL_PATH".into(),
            steam.display().to_string(),
        ),
        (
            "STEAM_COMPAT_DATA_PATH".into(),
            steam
                .join("steamapps/compatdata")
                .join(VRCHAT_APP_ID)
                .display()
                .to_string(),
        ),
    ];
    session::run(
        Spec {
            app_id: VRCHAT_APP_ID.into(),
            desktop: game::desktop_mode(&args),
            inner,
            profile,
            extra_env,
            probe: false,
        },
        &cfg,
    )
    .await
}
