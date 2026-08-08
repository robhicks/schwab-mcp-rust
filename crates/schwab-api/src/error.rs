#[derive(Debug, thiserror::Error)]
pub enum SchwabApiError {
    #[error("http request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("schwab api error (status {status}): {detail}")]
    Api { status: u16, detail: String },
    #[error("unauthorized")]
    Unauthorized,
}
