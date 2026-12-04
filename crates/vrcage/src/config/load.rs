//! Reading, evaluating and merging the HCL sources.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hcl::Value;
use hcl::eval::Context as Vars;

use super::Config;

const BUILT_IN: &str = include_str!("default.hcl");

/// The built-in defaults, then `$XDG_CONFIG_HOME/vrcage/*.hcl` in name order.
pub fn load() -> Result<Config> {
    let var = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .with_context(|| format!("{name} is not set"))
    };
    let home = var("HOME")?;
    let dir = var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| home.join(".config"))
        .join("vrcage");
    let files = files(&dir)?;
    let mut sources = vec![("built-in".to_owned(), BUILT_IN.to_owned())];
    for f in &files {
        let text =
            std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
        sources.push((f.display().to_string(), text));
    }
    let vars = vars(&home, &var("XDG_RUNTIME_DIR")?, std::env::vars());
    let mut cfg = parse(&sources, &vars)?;
    cfg.files = files;
    Ok(cfg)
}

/// `*.hcl` in `dir` by name, without dotfiles (editor lock files); none if it is missing.
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match dir.read_dir() {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut files = Vec::new();
    for e in entries {
        let path = e?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".hcl") && !name.starts_with('.') {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Variables every source can use.
fn vars(
    home: &Path,
    runtime_dir: &Path,
    env: impl IntoIterator<Item = (String, String)>,
) -> Vars<'static> {
    let mut vars = Vars::new();
    vars.declare_var("home", home.display().to_string());
    vars.declare_var("runtime_dir", runtime_dir.display().to_string());
    let env: hcl::Map<String, Value> = env.into_iter().map(|(k, v)| (k, v.into())).collect();
    vars.declare_var("env", env);
    vars
}

/// Evaluates `(name, text)` sources in order, merges and validates them.
fn parse(sources: &[(String, String)], vars: &Vars) -> Result<Config> {
    let mut merged = Value::Object(hcl::Map::new());
    for (name, text) in sources {
        merge(
            &mut merged,
            hcl::eval::from_str(text, vars).with_context(|| format!("in {name}"))?,
        );
    }
    let cfg: Config = hcl::from_value(merged).context("in the merged configuration")?;
    cfg.validate()?;
    Ok(cfg)
}

/// Objects merge key by key; anything else in `over` replaces.
pub(super) fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (k, v) in over {
                match base.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        base.insert(k, v);
                    }
                }
            }
        }
        (base, over) => *base = over,
    }
}

#[cfg(test)]
fn try_parse(user: &[&str]) -> Result<Config> {
    let mut sources = vec![("built-in".to_owned(), BUILT_IN.to_owned())];
    sources.extend(user.iter().map(|t| ("user".to_owned(), (*t).to_owned())));
    let env = [("GAMES".to_owned(), "/mnt/games".to_owned())];
    parse(
        &sources,
        &vars(Path::new("/home/u"), Path::new("/run/user/1000"), env),
    )
}

#[test]
fn built_in_defaults() {
    let cfg = try_parse(&[]).unwrap();
    assert_eq!(cfg.steam.root, Path::new("/home/u/.local/share/Steam"));
    assert_eq!(cfg.vr.wivrn, Path::new("/run/user/1000/wivrn/comp_ipc"));
    assert!(cfg.profile("438100").unwrap().vr);
    let other = cfg.profile("620").unwrap();
    assert!(!other.vr && other.eac && other.proton.is_none());
    assert_eq!(other.gamescope.width, None);
}

#[test]
fn later_sources_and_games_win() {
    let cfg = try_parse(&[
        r#"
        relay { osc_in = 9100 }
        defaults {
          share = ["${home}/a"]
          env = { A = "1" }
          gamescope { width = 2560 }
        }
        game "620" {
          share = ["${env.GAMES}/b"]
          env = { B = "2" }
          gamescope { args = ["-F", "fsr"] }
        }
        "#,
        r#"game "620" { steam_client = true }"#,
        r#"game "438100" { vr = false }"#,
    ])
    .unwrap();
    assert_eq!((cfg.relay.osc_in, cfg.relay.osc_out), (9100, 9001));
    let p = cfg.profile("620").unwrap();
    assert!(p.steam_client);
    // Lists replace, objects merge.
    assert_eq!(p.share, [Path::new("/mnt/games/b")]);
    assert_eq!(p.env.len(), 2);
    assert_eq!(p.gamescope.width, Some(2560));
    assert_eq!(p.gamescope.args, ["-F", "fsr"]);
    assert_eq!(cfg.profile("1").unwrap().share, [Path::new("/home/u/a")]);
    assert!(!cfg.profile("438100").unwrap().vr);
}

#[test]
fn refuses_what_breaks_invariants() {
    for bad in [
        "steam { runtime_parts = [\"linux64\"] }",
        "steam { runtime_parts = [\"ubuntu12_32/../config\"] }",
        "network { blackhole = [\"10.0.0/8\"] }",
        "vr { wivrn = \"${runtime_dir}/wayland-0\" }",
        "relay { osc_out = 9000 }",
        "timeouts { stop = 0 }",
        "defaults { share = [\"relative\"] }",
        "game \"620\" { shares = [] }",
        "game \"VRChat\" { vr = true }",
        "typo = 1",
    ] {
        assert!(try_parse(&[bad]).is_err(), "accepted {bad}");
    }
}
