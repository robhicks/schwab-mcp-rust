use schwab_mcp::config::AppConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::from_env()?;
    schwab_mcp::log_redaction::init_tracing(&config.log_level);

    let router = schwab_mcp::build_router(&config).await?;

    let listener = tokio::net::TcpListener::bind(&config.bind_address).await?;
    tracing::info!(address = %config.bind_address, "schwab-mcp listening");
    axum::serve(listener, router).await?;
    Ok(())
}
