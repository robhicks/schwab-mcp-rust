pub mod pkce;
pub mod provider;
pub mod schwab;
pub mod state;
pub mod util;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("invalid or tampered state parameter")]
    InvalidState,
    #[error("schwab api error: {0}")]
    Schwab(#[from] schwab_api::SchwabApiError),
    #[error("storage error: {0}")]
    Storage(#[from] sqlx::Error),
    #[error("invalid client credentials")]
    InvalidClient,
    #[error("invalid or expired authorization code")]
    InvalidCode,
    #[error("pkce verification failed")]
    InvalidPkce,
    #[error("unexpected response shape from Schwab: {0}")]
    SchwabResponseShape(String),
}
