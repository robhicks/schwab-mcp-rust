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
    pub fn new(base_url: String, access_token: String) -> Self {
        Self {
            http: reqwest::Client::new(),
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
        let status = resp.status();
        if status.as_u16() == 401 {
            return Err(SchwabApiError::Unauthorized);
        }
        if !status.is_success() {
            return Err(SchwabApiError::Api { status: status.as_u16(), detail: "order request failed".to_string() });
        }
        let location = resp
            .headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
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
        let status = resp.status();
        if status.as_u16() == 401 {
            return Err(SchwabApiError::Unauthorized);
        }
        if !status.is_success() {
            return Err(SchwabApiError::Api { status: status.as_u16(), detail: "order request failed".to_string() });
        }
        let location = resp
            .headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        Ok(location)
    }
}
