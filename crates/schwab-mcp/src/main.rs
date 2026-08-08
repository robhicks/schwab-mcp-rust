use schwab_mcp::config::AppConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();

    let config = AppConfig::from_env()?;
    let router = schwab_mcp::build_router(&config).await?;

    let listener = tokio::net::TcpListener::bind(&config.bind_address).await?;
    tracing::info!(address = %config.bind_address, "schwab-mcp listening");
    axum::serve(listener, router).await?;
    Ok(())
}
