mod cli;
mod cmd;
mod config;
mod dirs;
mod game;
mod session;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use cli::{Cli, Cmd};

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
        Cmd::Launch { args } => cmd::launch::run(args).await,
        Cmd::Steam { command } => cmd::steam::run(command).await,
        Cmd::Probe => cmd::probe::run().await,
        Cmd::Config { app_id } => cmd::config::run(app_id.as_deref()).map(|()| 0),
        Cmd::Enter { game, pid } => cmd::enter::run(game, pid).map(|()| 0),
        Cmd::Ps { pid } => cmd::ps::run(pid).map(|()| 0),
        Cmd::Inner {
            probe,
            relay_config,
            command,
        } => session::inner::run(probe, &relay_config, &command).await,
        Cmd::NetnsSetup {
            relay,
            network_config,
            bwrap,
        } => session::netns::run(&relay, &network_config, &bwrap).map(|()| 0),
    }?;
    std::process::exit(code);
}
