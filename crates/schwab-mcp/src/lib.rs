pub mod auth;
pub mod config;
pub mod http_client;
pub mod log_redaction;
pub mod server;
pub mod storage;
pub mod tools;

use auth::middleware::{bearer_auth, AuthState};
use auth::provider::{provider_router, AppState};
use config::AppConfig;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use server::SchwabTools;
use storage::Storage;

pub async fn build_router(config: &AppConfig) -> anyhow::Result<axum::Router> {
    let storage = Storage::connect(&config.database_url).await?;
    storage.migrate().await?;

    let schwab_config = config.schwab_auth_config();
    let app_state = AppState {
        storage: storage.clone(),
        schwab_config: schwab_config.clone(),
        http: http_client::build_client(),
        public_base_url: config.public_base_url.clone(),
    };
    let oauth_routes = provider_router(app_state);

    let mcp_storage = storage.clone();
    let mcp_schwab_config = schwab_config.clone();
    let mcp_service = StreamableHttpService::new(
        move || Ok(SchwabTools::new(mcp_storage.clone(), mcp_schwab_config.clone())),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );
    let auth_state = AuthState { storage: storage.clone(), public_base_url: config.public_base_url.clone() };
    let mcp_router = axum::Router::new()
        .nest_service("/mcp", mcp_service)
        .layer(axum::middleware::from_fn_with_state(auth_state, bearer_auth));

    Ok(oauth_routes.merge(mcp_router))
}
