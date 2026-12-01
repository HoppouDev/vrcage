use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().compact().without_time().init();

    info!("Hello, world");

    Ok(())
}
