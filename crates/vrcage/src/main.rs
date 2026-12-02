mod cli;
mod command;
mod enter;
mod inner;
mod netns;
mod probe;
mod ps;
mod services;
mod session;
mod sessions;

use std::os::unix::process::CommandExt;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use tracing_subscriber::EnvFilter;

use cli::{Cli, Cmd, SandboxOpts};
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
        Cmd::Launch {
            no_vr,
            no_eac,
            proton,
            opts,
            mut args,
        } => {
            session::ensure_tools()?;
            let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
            let steam = std::env::var_os("STEAM_COMPAT_CLIENT_INSTALL_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share/Steam"));
            if no_vr {
                args.insert(0, "--no-vr".into());
            }
            let inner = command::standalone(&steam, proton.as_deref(), no_eac, &args)?;
            let extra_env = vec![
                (
                    "STEAM_COMPAT_CLIENT_INSTALL_PATH".into(),
                    steam.display().to_string(),
                ),
                (
                    "STEAM_COMPAT_DATA_PATH".into(),
                    steam
                        .join("steamapps/compatdata")
                        .join(vrcage_sandbox::APP_ID)
                        .display()
                        .to_string(),
                ),
            ];
            session::run(Spec {
                desktop: no_vr,
                inner,
                opts,
                extra_env,
                probe: false,
            })
            .await?
        }
        Cmd::Steam {
            no_eac,
            opts,
            command,
        } => steam(no_eac, opts, command).await?,
        Cmd::Inner { probe, command } => inner::run(probe, &command).await?,
        Cmd::NetnsSetup { relay, bwrap } => {
            netns::run(&relay, &bwrap)?;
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
        Cmd::Probe { opts } => probe::run(opts).await?,
    };
    std::process::exit(code);
}

/// Steam mode. Steam's launch wrapper and reaper must stay on the host and be this
/// process's ancestors, so the first call re-runs `vrcage steam` under them with only
/// the sandboxed part; that second call is the supervisor.
async fn steam(no_eac: bool, opts: SandboxOpts, command: Vec<String>) -> Result<i32> {
    let mut split = command::split(&command)
        .context("not a Steam Linux Runtime launch; refusing to run unsandboxed")?;
    if !split.host.is_empty() {
        let mut args: Vec<String> = vec!["steam".into()];
        if no_eac {
            args.push("--no-eac".into());
        }
        if opts.steamvr_ipc {
            args.push("--steamvr-ipc".into());
        }
        for s in &opts.shares {
            args.extend(["--share".into(), s.display().to_string()]);
        }
        args.push("--".into());
        args.extend(split.inner);
        let exe = std::env::current_exe()?;
        let (program, rest) = split.host.split_first().unwrap();
        return Err(std::process::Command::new(program)
            .args(rest)
            .arg(exe)
            .args(args)
            .exec()
            .into());
    }
    session::ensure_tools()?;
    if no_eac {
        command::skip_eac(&mut split.inner);
    }
    command::remember(&split.inner)?;
    let desktop = command::desktop_mode(&split.inner);
    session::run(Spec {
        desktop,
        inner: split.inner,
        opts,
        extra_env: Vec::new(),
        probe: false,
    })
    .await
}
