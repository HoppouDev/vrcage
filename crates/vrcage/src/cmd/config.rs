//! `vrcage config`: the merged configuration, or one game's profile, as HCL.

use anyhow::Result;

use crate::config;

pub fn run(app_id: Option<&str>) -> Result<()> {
    let cfg = config::load()?;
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
