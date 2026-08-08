use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum SchwabApiError {
    #[error("http request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("schwab api error (status {status}): {detail}")]
    Api { status: u16, detail: String },
    #[error("unauthorized")]
    Unauthorized,
    #[error("failed to decode response: {0}")]
    Decode(#[from] serde_json::Error),
}

#[derive(Debug, Deserialize)]
pub struct SchwabErrorEnvelope {
    pub errors: Vec<SchwabErrorDetail>,
}

#[derive(Debug, Deserialize)]
pub struct SchwabErrorDetail {
    pub id: String,
    pub status: String,
    pub title: String,
    pub detail: String,
}
