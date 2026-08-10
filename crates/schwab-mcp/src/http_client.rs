use std::time::Duration;

/// Shared `reqwest::Client` builder for every outbound HTTP call this server makes
/// (to Schwab's OAuth/API endpoints, and internally within `SchwabTools`).
///
/// A bounded connect timeout and overall request timeout keep a stalled upstream
/// from hanging a request — or an MCP tool call — indefinitely. Callers should
/// build one `reqwest::Client` per long-lived component and clone it for reuse
/// (`reqwest::Client` clones share the underlying connection pool), rather than
/// constructing a fresh client per call.
pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("reqwest client builds")
}
