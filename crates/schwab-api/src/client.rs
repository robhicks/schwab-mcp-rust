use crate::error::{SchwabApiError, SchwabErrorEnvelope};
use serde::Serialize;
use serde_json::Value;
use std::sync::RwLock;

pub struct SchwabClient {
    http: reqwest::Client,
    base_url: String,
    access_token: RwLock<String>,
}

impl SchwabClient {
    /// Builds a `SchwabClient` with its own dedicated `reqwest::Client`, bounded by a
    /// 10s connect timeout and 30s overall request timeout so a stalled Schwab response
    /// can't hang a caller indefinitely. Prefer `with_http` when a `reqwest::Client` is
    /// already available (e.g. one shared across a long-lived component) — its clones
    /// share the underlying connection pool, avoiding a fresh TLS handshake per client.
    pub fn new(base_url: String, access_token: String) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("reqwest client builds");
        Self::with_http(http, base_url, access_token)
    }

    /// Builds a `SchwabClient` that reuses an existing `reqwest::Client` (and therefore
    /// its connection pool) instead of constructing a new one.
    pub fn with_http(http: reqwest::Client, base_url: String, access_token: String) -> Self {
        Self {
            http,
            base_url,
            access_token: RwLock::new(access_token),
        }
    }

    pub fn set_access_token(&self, token: String) {
        *self.access_token.write().unwrap() = token;
    }

    fn token(&self) -> String {
        self.access_token.read().unwrap().clone()
    }

    async fn handle_response(resp: reqwest::Response) -> Result<Value, SchwabApiError> {
        let status = resp.status();
        if status.as_u16() == 401 {
            return Err(SchwabApiError::Unauthorized);
        }
        if !status.is_success() {
            let detail = match resp.json::<SchwabErrorEnvelope>().await {
                Ok(env) => env
                    .errors
                    .into_iter()
                    .map(|e| e.detail)
                    .collect::<Vec<_>>()
                    .join("; "),
                Err(_) => "unknown error".to_string(),
            };
            return Err(SchwabApiError::Api { status: status.as_u16(), detail });
        }
        if resp.content_length() == Some(0) {
            return Ok(Value::Null);
        }
        let bytes = resp.bytes().await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn get_json<Q: Serialize>(&self, path: &str, query: &Q) -> Result<Value, SchwabApiError> {
        let resp = self
            .http
            .get(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .query(query)
            .send()
            .await?;
        Self::handle_response(resp).await
    }

    pub async fn post_json<B: Serialize>(&self, path: &str, body: &B) -> Result<Value, SchwabApiError> {
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .json(body)
            .send()
            .await?;
        Self::handle_response(resp).await
    }

    pub async fn put_json<B: Serialize>(&self, path: &str, body: &B) -> Result<Value, SchwabApiError> {
        let resp = self
            .http
            .put(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .json(body)
            .send()
            .await?;
        Self::handle_response(resp).await
    }

    pub async fn delete(&self, path: &str) -> Result<(), SchwabApiError> {
        let resp = self
            .http
            .delete(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .send()
            .await?;
        Self::handle_response(resp).await?;
        Ok(())
    }

    /// For placeOrder/replaceOrder, which return an empty body and put the new
    /// order's location in the `Location` header.
    pub async fn post_json_location<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<Option<String>, SchwabApiError> {
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .json(body)
            .send()
            .await?;
        let location = resp
            .headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        Self::handle_response(resp).await?;
        Ok(location)
    }

    pub async fn put_json_location<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<Option<String>, SchwabApiError> {
        let resp = self
            .http
            .put(format!("{}{}", self.base_url, path))
            .bearer_auth(self.token())
            .json(body)
            .send()
            .await?;
        let location = resp
            .headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        Self::handle_response(resp).await?;
        Ok(location)
    }
}
