# schwab-mcp Rust Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port sudowealth/schwab-mcp (TypeScript, Cloudflare Workers) to a standalone Rust MCP server using the official `rmcp` SDK, PostgreSQL for storage, and a Streamable HTTP transport.

**Architecture:** Two-crate Cargo workspace. `schwab-api` is a Schwab REST client with no MCP/auth awareness. `schwab-mcp` is the server: a dual OAuth layer (provider to MCP clients, client to Schwab), Postgres-backed storage, and 22 MCP tools built on `rmcp`'s `#[tool_router]` macros, served over Streamable HTTP via Axum.

**Tech Stack:** Rust, Tokio, Axum, `rmcp` + `rmcp-macros`, `reqwest`, `sqlx` (Postgres), `serde`/`serde_json`, `schemars`, `thiserror`, `tracing`, `wiremock` (tests).

## Global Constraints

- Base URLs: market data `https://api.schwabapi.com/marketdata/v1`, trading `https://api.schwabapi.com/trader/v1`, OAuth `https://api.schwabapi.com/v1/oauth`. Sandbox host is `api-sandbox.schwabapi.com` with the same paths — make the host configurable, not hardcoded.
- Schwab OAuth token requests use HTTP Basic auth (`client_id:client_secret`), `Content-Type: application/x-www-form-urlencoded`, `grant_type=authorization_code|refresh_token`. Access tokens expire in 30 minutes (`expires_in: 1800`); refresh tokens hard-expire after 7 days (non-renewable).
- Schwab response types are deserialized as `serde_json::Value`, not fully-typed structs — the 22 endpoints' response schemas include large discriminated unions (11+ instrument asset types) that are not reliably documented; typing every variant risks silent deserialization failures on real accounts. Only request **params** are strongly typed (needed for MCP tool JSON-Schema generation), plus the few response shapes the server's own logic depends on: token responses, the Schwab error-envelope (`{"errors": [...]}`), and `getAccountNumbers` (needed for account-identifier scrubbing).
- `placeOrder`/`replaceOrder` return HTTP 201 with an **empty body**; the new order ID is in the `Location` response header, not JSON.
- `getQuoteBySymbolId` wraps its single result the same way bulk `getQuotes` does: `{"SYMBOL": {...}}`, not a bare object.
- Account-scoped endpoints take the **hashed** account number from `getAccountNumbers`/`getAccounts`, never the plain account number.
- `rmcp` API surface used here (`#[tool_router]`, `#[tool]`, `Parameters<T>`, `ServerHandler`, `#[tool_handler]`, `CallToolResult`, `StreamableHttpService`) reflects the SDK's README/examples as researched. If a specific method signature has drifted in the installed crate version, check `cargo doc -p rmcp --open` — the macro + `ServerHandler` + `StreamableHttpService` shape is the stable contract this plan relies on.
- Schema refinement over the design doc: `oauth_codes` gains a `schwab_user_id` column (not in the original spec table). Reason: the Schwab-facing OAuth flow must complete (resolving `schwab_user_id`) *before* an authorization code for the MCP-client-facing provider is minted — so the code row is only ever created at that point, by the `/schwab/callback` handler, and can carry `schwab_user_id` directly. This removes the need for a separate "pending authorization" table; the client_id/redirect_uri/code_challenge/scope are carried from `/oauth/authorize` to `/schwab/callback` via the signed+encrypted `state` parameter, not a DB row.
- PKCE split: research into three independent sources (schwab-py, an archived copy of Schwab's own docs, a field guide) found no mention of PKCE in Schwab's own OAuth flow, only plain Basic-auth + `grant_type=authorization_code`/`refresh_token` (Task 3 implements exactly that, no `code_verifier`). PKCE (S256) is used only on the *MCP-client-facing* provider side (Tasks 12-13), where it's a hard OAuth 2.1 requirement for public clients like Claude Desktop — our server there only ever *verifies* a client-supplied `code_challenge`/`code_verifier` pair, it never generates one.
- Schwab token refresh is proactive-only, matching the original's `EnhancedTokenManager` policy exactly: `schwab_client_for_session()` (Task 15) refreshes whenever the stored token expires within 5 minutes, before making any Schwab API call. There is no reactive retry-on-401 in the tool-call path — a 401 despite a seemingly-valid stored expiry indicates revocation, not staleness, and is surfaced to the MCP client as an error rather than silently retried.
- MCP-provider-issued bearer tokens (`mcp_tokens`) are long-lived (1 year) with no refresh-token grant for this layer — a deliberate simplification since there's no library equivalent to lean on; Schwab-side tokens (the ones that actually matter for security exposure) keep their native 30-min/7-day lifetimes and real refresh logic.

---

## Task 1: Workspace scaffold

**Files:**
- Create: `Cargo.toml` (workspace root)
- Create: `crates/schwab-api/Cargo.toml`
- Create: `crates/schwab-api/src/lib.rs`
- Create: `crates/schwab-mcp/Cargo.toml`
- Create: `crates/schwab-mcp/src/lib.rs`
- Create: `crates/schwab-mcp/src/main.rs`
- Create: `.gitignore`

**Interfaces:**
- Produces: two workspace members, `schwab-api` (lib crate) and `schwab-mcp` (lib+bin crate), both compiling.

- [ ] **Step 1: Create the workspace root `Cargo.toml`**

```toml
[workspace]
resolver = "2"
members = ["crates/schwab-api", "crates/schwab-mcp"]

[workspace.package]
edition = "2021"
license = "MIT"
```

- [ ] **Step 2: Create `crates/schwab-api/Cargo.toml`**

```toml
[package]
name = "schwab-api"
version = "0.1.0"
edition.workspace = true
license.workspace = true

[dependencies]
reqwest = { version = "0.12", features = ["json"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
tokio = { version = "1", features = ["sync"] }
tracing = "0.1"

[dev-dependencies]
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
wiremock = "0.6"
```

- [ ] **Step 3: Create `crates/schwab-api/src/lib.rs`**

```rust
pub mod client;
pub mod error;
pub mod market;
pub mod token;
pub mod trader;

pub use client::SchwabClient;
pub use error::SchwabApiError;
```

- [ ] **Step 4: Create empty placeholder modules so the crate compiles**

Create `crates/schwab-api/src/error.rs`:
```rust
#[derive(Debug, thiserror::Error)]
pub enum SchwabApiError {
    #[error("http request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("schwab api error (status {status}): {detail}")]
    Api { status: u16, detail: String },
    #[error("unauthorized")]
    Unauthorized,
}
```

Create `crates/schwab-api/src/client.rs` with just `pub struct SchwabClient;` for now (filled in Task 2).
Create `crates/schwab-api/src/market.rs` and `crates/schwab-api/src/trader.rs` as empty files.
Create `crates/schwab-api/src/token.rs` as an empty file.

- [ ] **Step 5: Create `crates/schwab-mcp/Cargo.toml`**

```toml
[package]
name = "schwab-mcp"
version = "0.1.0"
edition.workspace = true
license.workspace = true

[[bin]]
name = "schwab-mcp"
path = "src/main.rs"

[dependencies]
schwab-api = { path = "../schwab-api" }
rmcp = { version = "0", features = ["server", "schemars", "transport-streamable-http-server"] }
axum = "0.7"
tokio = { version = "1", features = ["full"] }
tokio-util = "0.7"
sqlx = { version = "0.8", features = ["runtime-tokio-rustls", "postgres", "chrono", "uuid"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
schemars = "0.8"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
reqwest = { version = "0.12", features = ["json"] }
chrono = { version = "0.4", features = ["serde"] }
uuid = { version = "1", features = ["v4", "serde"] }
rand = "0.8"
sha2 = "0.10"
hmac = "0.12"
base64 = "0.22"
aes-gcm = "0.10"
anyhow = "1"

[dev-dependencies]
wiremock = "0.6"
```

- [ ] **Step 6: Create `crates/schwab-mcp/src/lib.rs`**

```rust
pub mod auth;
pub mod config;
pub mod server;
pub mod storage;
pub mod tools;
```

Create empty `auth/mod.rs`, `config.rs`, `server.rs`, `storage.rs` (as a single file for now, split later if needed), `tools/mod.rs` — each with no content beyond a doc-free empty file (Rust allows empty modules).

- [ ] **Step 7: Create `crates/schwab-mcp/src/main.rs`**

```rust
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    tracing::info!("schwab-mcp starting");
    Ok(())
}
```

- [ ] **Step 8: Create `.gitignore`**

```
/target
.env
```

- [ ] **Step 9: Verify the workspace builds**

Run: `cargo build`
Expected: both crates compile with no errors (warnings about unused/empty modules are fine).

- [ ] **Step 10: Commit**

```bash
git add Cargo.toml crates .gitignore
git commit -m "Scaffold two-crate workspace"
```

---

## Task 2: Generic Schwab HTTP client

**Files:**
- Modify: `crates/schwab-api/src/client.rs`
- Modify: `crates/schwab-api/src/error.rs`
- Test: `crates/schwab-api/tests/client.rs`

**Interfaces:**
- Produces: `SchwabClient::new(base_url: String, access_token: String) -> SchwabClient`, `SchwabClient::set_access_token(&self, token: String)`, `async fn get_json<Q: Serialize>(&self, path: &str, query: &Q) -> Result<serde_json::Value, SchwabApiError>`, `async fn post_json<B: Serialize>(&self, path: &str, body: &B) -> Result<serde_json::Value, SchwabApiError>`, `async fn put_json<B: Serialize>(&self, path: &str, body: &B) -> Result<serde_json::Value, SchwabApiError>`, `async fn delete(&self, path: &str) -> Result<(), SchwabApiError>`, `async fn post_json_location<B: Serialize>(&self, path: &str, body: &B) -> Result<Option<String>, SchwabApiError>` (returns the `Location` header value, for placeOrder/replaceOrder). `SchwabApiError::Unauthorized` is returned on HTTP 401 so callers can retry after a token refresh.
- Consumes: nothing outside this crate.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/client.rs`:
```rust
use schwab_api::SchwabClient;
use serde::Serialize;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Serialize)]
struct Q {
    symbols: String,
}

#[tokio::test]
async fn get_json_sends_bearer_and_query_and_parses_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .and(query_param("symbols", "AAPL,MSFT"))
        .and(header("Authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "test-token".to_string());
    let body = client
        .get_json("/marketdata/v1/quotes", &Q { symbols: "AAPL,MSFT".to_string() })
        .await
        .unwrap();

    assert_eq!(body["AAPL"], serde_json::json!({}));
}

#[tokio::test]
async fn get_json_returns_unauthorized_on_401() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
            "errors": [{"id": "x", "status": "401", "title": "Unauthorized", "detail": "bad token"}]
        })))
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "expired".to_string());
    let err = client
        .get_json("/marketdata/v1/quotes", &Q { symbols: "AAPL".to_string() })
        .await
        .unwrap_err();

    assert!(matches!(err, schwab_api::SchwabApiError::Unauthorized));
}

#[tokio::test]
async fn post_json_location_returns_location_header_with_empty_body() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(
            ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/999"),
        )
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "test-token".to_string());
    let location = client
        .post_json_location("/trader/v1/accounts/HASH123/orders", &serde_json::json!({}))
        .await
        .unwrap();

    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/999".to_string()));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test client`
Expected: FAIL to compile — `SchwabClient::new`/`get_json`/`post_json_location` don't exist yet.

- [ ] **Step 3: Implement the error type**

Replace `crates/schwab-api/src/error.rs`:
```rust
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
```

- [ ] **Step 4: Implement the client**

Replace `crates/schwab-api/src/client.rs`:
```rust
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
```

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test client`
Expected: PASS (3 tests).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-api/src/client.rs crates/schwab-api/src/error.rs crates/schwab-api/tests/client.rs
git commit -m "Add generic Schwab HTTP client with 401 and Location-header handling"
```

---

## Task 3: Schwab OAuth token exchange/refresh

**Files:**
- Modify: `crates/schwab-api/src/token.rs`
- Modify: `crates/schwab-api/src/lib.rs`
- Test: `crates/schwab-api/tests/token.rs`

**Interfaces:**
- Produces: `TokenResponse { access_token: String, refresh_token: String, expires_in: i64, token_type: String }` (Deserialize), `async fn exchange_code(http: &reqwest::Client, oauth_base_url: &str, client_id: &str, client_secret: &str, code: &str, redirect_uri: &str) -> Result<TokenResponse, SchwabApiError>`, `async fn refresh_token(http: &reqwest::Client, oauth_base_url: &str, client_id: &str, client_secret: &str, refresh_token: &str) -> Result<TokenResponse, SchwabApiError>`.
- Consumes: `SchwabApiError` from Task 2.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/token.rs`:
```rust
use schwab_api::token::{exchange_code, refresh_token};
use wiremock::matchers::{body_string, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn basic_auth_header(id: &str, secret: &str) -> String {
    use base64::Engine;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{id}:{secret}")))
}

#[tokio::test]
async fn exchange_code_posts_form_body_with_basic_auth() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .and(header("Authorization", basic_auth_header("cid", "csecret").as_str()))
        .and(header("Content-Type", "application/x-www-form-urlencoded"))
        .and(body_string("grant_type=authorization_code&code=abc123&redirect_uri=https%3A%2F%2Fexample.com%2Fcallback"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let http = reqwest::Client::new();
    let tokens = exchange_code(&http, &server.uri(), "cid", "csecret", "abc123", "https://example.com/callback")
        .await
        .unwrap();

    assert_eq!(tokens.access_token, "at");
    assert_eq!(tokens.refresh_token, "rt");
    assert_eq!(tokens.expires_in, 1800);
}

#[tokio::test]
async fn refresh_token_posts_grant_type_refresh_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .and(body_string("grant_type=refresh_token&refresh_token=oldrt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "newat", "refresh_token": "newrt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let http = reqwest::Client::new();
    let tokens = refresh_token(&http, &server.uri(), "cid", "csecret", "oldrt").await.unwrap();

    assert_eq!(tokens.access_token, "newat");
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test token`
Expected: FAIL to compile — `schwab_api::token` module has no `exchange_code`/`refresh_token`.

- [ ] **Step 3: Add `base64` as a dev-dependency for the test**

Edit `crates/schwab-api/Cargo.toml`, under `[dev-dependencies]`, add:
```toml
base64 = "0.22"
```

- [ ] **Step 4: Implement `token.rs`**

Replace `crates/schwab-api/src/token.rs`:
```rust
use crate::error::SchwabApiError;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub token_type: String,
}

async fn post_token_form(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse, SchwabApiError> {
    let resp = http
        .post(format!("{oauth_base_url}/v1/oauth/token"))
        .basic_auth(client_id, Some(client_secret))
        .form(form)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        return Err(SchwabApiError::Api { status: status.as_u16(), detail });
    }
    Ok(resp.json::<TokenResponse>().await?)
}

pub async fn exchange_code(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<TokenResponse, SchwabApiError> {
    post_token_form(
        http,
        oauth_base_url,
        client_id,
        client_secret,
        &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)],
    )
    .await
}

pub async fn refresh_token(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<TokenResponse, SchwabApiError> {
    post_token_form(
        http,
        oauth_base_url,
        client_id,
        client_secret,
        &[("grant_type", "refresh_token"), ("refresh_token", refresh_token)],
    )
    .await
}
```

Note: `reqwest`'s `.form()` serializes in the field order of the slice, matching the exact body string asserted in the test above (`reqwest` uses `serde_urlencoded`, which preserves insertion order for a slice of tuples).

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test token`
Expected: PASS (2 tests).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-api/src/token.rs crates/schwab-api/Cargo.toml crates/schwab-api/tests/token.rs
git commit -m "Add Schwab OAuth token exchange and refresh"
```

---

## Task 4: Market data endpoints, batch 1 (quotes, search, instruments, market hours)

**Files:**
- Modify: `crates/schwab-api/src/market.rs`
- Test: `crates/schwab-api/tests/market_batch1.rs`

**Interfaces:**
- Produces (all `pub async fn(client: &SchwabClient, params: P) -> Result<Value, SchwabApiError>` unless noted):
  - `GetQuotesParams { symbols: String, fields: Option<String>, indicative: Option<bool> }` → `get_quotes`
  - `GetQuoteBySymbolIdParams { symbol_id: String, fields: Option<String> }` → `get_quote_by_symbol_id`
  - `SearchInstrumentsParams { symbol: String, projection: String }` → `search_instruments`
  - `GetInstrumentByCusipParams { cusip_id: String }` → `get_instrument_by_cusip`
  - `GetMarketHoursParams { markets: String, date: Option<String> }` → `get_market_hours`
  - `GetMarketHoursByMarketIdParams { market_id: String, date: Option<String> }` → `get_market_hours_by_market_id`
- Consumes: `SchwabClient::get_json` from Task 2.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/market_batch1.rs`:
```rust
use schwab_api::market::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_quotes_hits_quotes_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .and(query_param("symbols", "AAPL,MSFT"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}, "MSFT": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_quotes(&client, GetQuotesParams { symbols: "AAPL,MSFT".into(), fields: None, indicative: None })
        .await
        .unwrap();
    assert!(data.get("AAPL").is_some());
}

#[tokio::test]
async fn get_quote_by_symbol_id_hits_symbol_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/AAPL/quotes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_quote_by_symbol_id(&client, GetQuoteBySymbolIdParams { symbol_id: "AAPL".into(), fields: None })
        .await
        .unwrap();
    assert!(data.get("AAPL").is_some());
}

#[tokio::test]
async fn search_instruments_hits_instruments_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/instruments"))
        .and(query_param("symbol", "AAPL"))
        .and(query_param("projection", "symbol-search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = search_instruments(&client, SearchInstrumentsParams { symbol: "AAPL".into(), projection: "symbol-search".into() })
        .await
        .unwrap();
    assert!(data.get("instruments").is_some());
}

#[tokio::test]
async fn get_instrument_by_cusip_hits_cusip_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/instruments/037833100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_instrument_by_cusip(&client, GetInstrumentByCusipParams { cusip_id: "037833100".into() })
        .await
        .unwrap();
    assert!(data.get("instruments").is_some());
}

#[tokio::test]
async fn get_market_hours_hits_markets_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/markets"))
        .and(query_param("markets", "equity,option"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_market_hours(&client, GetMarketHoursParams { markets: "equity,option".into(), date: None })
        .await
        .unwrap();
}

#[tokio::test]
async fn get_market_hours_by_market_id_hits_scoped_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/markets/equity"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_market_hours_by_market_id(&client, GetMarketHoursByMarketIdParams { market_id: "equity".into(), date: None })
        .await
        .unwrap();
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test market_batch1`
Expected: FAIL to compile — none of these params/functions exist yet.

- [ ] **Step 3: Implement `market.rs` (batch 1 of 2 — appended to in Task 5)**

Create `crates/schwab-api/src/market.rs`:
```rust
use crate::client::SchwabClient;
use crate::error::SchwabApiError;
use serde::Serialize;
use serde_json::Value;

const BASE: &str = "/marketdata/v1";

#[derive(Debug, Serialize)]
pub struct GetQuotesParams {
    pub symbols: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indicative: Option<bool>,
}

pub async fn get_quotes(client: &SchwabClient, params: GetQuotesParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/quotes"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetQuoteBySymbolIdParams {
    #[serde(skip)]
    pub symbol_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_quote_by_symbol_id(
    client: &SchwabClient,
    params: GetQuoteBySymbolIdParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/{}/quotes", params.symbol_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
pub struct SearchInstrumentsParams {
    pub symbol: String,
    pub projection: String,
}

pub async fn search_instruments(client: &SchwabClient, params: SearchInstrumentsParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/instruments"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetInstrumentByCusipParams {
    #[serde(skip)]
    pub cusip_id: String,
}

pub async fn get_instrument_by_cusip(
    client: &SchwabClient,
    params: GetInstrumentByCusipParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/instruments/{}", params.cusip_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
pub struct GetMarketHoursParams {
    pub markets: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

pub async fn get_market_hours(client: &SchwabClient, params: GetMarketHoursParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/markets"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetMarketHoursByMarketIdParams {
    #[serde(skip)]
    pub market_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

pub async fn get_market_hours_by_market_id(
    client: &SchwabClient,
    params: GetMarketHoursByMarketIdParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/markets/{}", params.market_id);
    client.get_json(&path, &params).await
}
```

Note the `#[serde(skip)]` on path-embedded fields (`symbol_id`, `cusip_id`, `market_id`) — they're used to build the URL path, not sent as query params; skipping them keeps `get_json`'s `&params` query-serialization from emitting them a second time.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test market_batch1`
Expected: PASS (6 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-api/src/market.rs crates/schwab-api/tests/market_batch1.rs
git commit -m "Add market data endpoints: quotes, search, instruments, market hours"
```

---

## Task 5: Market data endpoints, batch 2 (movers, option chain, expiration chain, price history)

**Files:**
- Modify: `crates/schwab-api/src/market.rs`
- Test: `crates/schwab-api/tests/market_batch2.rs`

**Interfaces:**
- Produces:
  - `GetMoversParams { symbol_id: String, sort: String, frequency: Option<i32> }` → `get_movers`
  - `GetOptionChainParams { symbol: String, contract_type: Option<String>, strike_count: Option<i32>, include_underlying_quote: Option<bool>, strategy: Option<String>, interval: Option<f64>, strike: Option<f64>, range: Option<String>, from_date: Option<String>, to_date: Option<String>, volatility: Option<f64>, underlying_price: Option<f64>, interest_rate: Option<f64>, days_to_expiration: Option<i32>, exp_month: Option<String>, option_type: Option<String>, entitlement: Option<String> }` → `get_option_chain`
  - `GetOptionExpirationChainParams { symbol: String }` → `get_option_expiration_chain`
  - `GetPriceHistoryParams { symbol: String, period_type: Option<String>, period: Option<i32>, frequency_type: Option<String>, frequency: Option<i32>, start_date: Option<i64>, end_date: Option<i64>, need_extended_hours_data: Option<bool>, need_previous_close: Option<bool> }` → `get_price_history`
- Consumes: `SchwabClient::get_json` from Task 2; appends to `market.rs` from Task 4.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/market_batch2.rs`:
```rust
use schwab_api::market::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_movers_hits_scoped_movers_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/movers/$SPX"))
        .and(query_param("sort", "up"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"screeners": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_movers(&client, GetMoversParams { symbol_id: "$SPX".into(), sort: "up".into(), frequency: None })
        .await
        .unwrap();
    assert!(data.get("screeners").is_some());
}

#[tokio::test]
async fn get_option_chain_hits_chains_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/chains"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"symbol": "AAPL"})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_option_chain(
        &client,
        GetOptionChainParams {
            symbol: "AAPL".into(),
            contract_type: None,
            strike_count: None,
            include_underlying_quote: None,
            strategy: None,
            interval: None,
            strike: None,
            range: None,
            from_date: None,
            to_date: None,
            volatility: None,
            underlying_price: None,
            interest_rate: None,
            days_to_expiration: None,
            exp_month: None,
            option_type: None,
            entitlement: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(data["symbol"], "AAPL");
}

#[tokio::test]
async fn get_option_expiration_chain_hits_expirationchain_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/expirationchain"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"expirationList": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_option_expiration_chain(&client, GetOptionExpirationChainParams { symbol: "AAPL".into() })
        .await
        .unwrap();
    assert!(data.get("expirationList").is_some());
}

#[tokio::test]
async fn get_price_history_hits_pricehistory_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/pricehistory"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"candles": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_price_history(
        &client,
        GetPriceHistoryParams {
            symbol: "AAPL".into(),
            period_type: None,
            period: None,
            frequency_type: None,
            frequency: None,
            start_date: None,
            end_date: None,
            need_extended_hours_data: None,
            need_previous_close: None,
        },
    )
    .await
    .unwrap();
    assert!(data.get("candles").is_some());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test market_batch2`
Expected: FAIL to compile — these params/functions don't exist yet.

- [ ] **Step 3: Append batch 2 to `market.rs`**

Append to the end of `crates/schwab-api/src/market.rs`:
```rust
#[derive(Debug, Serialize)]
pub struct GetMoversParams {
    #[serde(skip)]
    pub symbol_id: String,
    pub sort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<i32>,
}

pub async fn get_movers(client: &SchwabClient, params: GetMoversParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/movers/{}", params.symbol_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOptionChainParams {
    pub symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike_count: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_underlying_quote: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volatility: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underlying_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interest_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_to_expiration: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exp_month: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entitlement: Option<String>,
}

pub async fn get_option_chain(client: &SchwabClient, params: GetOptionChainParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/chains"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetOptionExpirationChainParams {
    pub symbol: String,
}

pub async fn get_option_expiration_chain(
    client: &SchwabClient,
    params: GetOptionExpirationChainParams,
) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/expirationchain"), &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetPriceHistoryParams {
    pub symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_extended_hours_data: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_previous_close: Option<bool>,
}

pub async fn get_price_history(client: &SchwabClient, params: GetPriceHistoryParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/pricehistory"), &params).await
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test market_batch2`
Expected: PASS (4 tests).

- [ ] **Step 5: Run the full market test suite together**

Run: `cargo test -p schwab-api --test market_batch1 --test market_batch2`
Expected: PASS (10 tests total).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-api/src/market.rs crates/schwab-api/tests/market_batch2.rs
git commit -m "Add market data endpoints: movers, option chain, expiration chain, price history"
```

---

## Task 6: Trader endpoints — accounts

**Files:**
- Modify: `crates/schwab-api/src/trader.rs`
- Test: `crates/schwab-api/tests/trader_accounts.rs`

**Interfaces:**
- Produces:
  - `GetAccountsParams { fields: Option<String> }` → `get_accounts`
  - `get_account_numbers(client: &SchwabClient) -> Result<Vec<AccountNumberHash>, SchwabApiError>` where `AccountNumberHash { account_number: String, hash_value: String }` (Deserialize, `#[serde(rename_all = "camelCase")]`) — this is the one response type given a real struct, because Task 16's scrubbing logic needs it.
  - `GetAccountParams { account_number: String, fields: Option<String> }` → `get_account`
- Consumes: `SchwabClient::get_json` from Task 2.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/trader_accounts.rs`:
```rust
use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_accounts_hits_accounts_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{"securitiesAccount": {}}])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_accounts(&client, GetAccountsParams { fields: None }).await.unwrap();
    assert!(data.as_array().unwrap().len() == 1);
}

#[tokio::test]
async fn get_account_numbers_deserializes_hash_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/accountNumbers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"accountNumber": "12345678", "hashValue": "HASH123"}
        ])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_account_numbers(&client).await.unwrap();
    assert_eq!(data[0].account_number, "12345678");
    assert_eq!(data[0].hash_value, "HASH123");
}

#[tokio::test]
async fn get_account_hits_scoped_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"securitiesAccount": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_account(&client, GetAccountParams { account_number: "HASH123".into(), fields: None })
        .await
        .unwrap();
    assert!(data.get("securitiesAccount").is_some());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test trader_accounts`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `trader.rs` (part 1 of 3 — appended to in Tasks 7 and 8)**

Create `crates/schwab-api/src/trader.rs`:
```rust
use crate::client::SchwabClient;
use crate::error::SchwabApiError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const BASE: &str = "/trader/v1";

#[derive(Debug, Serialize)]
pub struct GetAccountsParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_accounts(client: &SchwabClient, params: GetAccountsParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/accounts"), &params).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountNumberHash {
    pub account_number: String,
    pub hash_value: String,
}

pub async fn get_account_numbers(client: &SchwabClient) -> Result<Vec<AccountNumberHash>, SchwabApiError> {
    let value = client.get_json(&format!("{BASE}/accounts/accountNumbers"), &()).await?;
    Ok(serde_json::from_value(value)?)
}

#[derive(Debug, Serialize)]
pub struct GetAccountParams {
    #[serde(skip)]
    pub account_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_account(client: &SchwabClient, params: GetAccountParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}", params.account_number);
    client.get_json(&path, &params).await
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test trader_accounts`
Expected: PASS (3 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-api/src/trader.rs crates/schwab-api/tests/trader_accounts.rs
git commit -m "Add trader account endpoints"
```

---

## Task 7: Trader endpoints — orders

**Files:**
- Modify: `crates/schwab-api/src/trader.rs`
- Test: `crates/schwab-api/tests/trader_orders.rs`

**Interfaces:**
- Produces:
  - `GetOrdersParams { max_results: Option<i32>, from_entered_time: String, to_entered_time: String, status: Option<String> }` → `get_orders`
  - `GetOrdersByAccountNumberParams { account_number: String, max_results: Option<i32>, from_entered_time: String, to_entered_time: String, status: Option<String> }` → `get_orders_by_account_number`
  - `PlaceOrderParams { account_number: String, order: Value }` → `place_order(client, params) -> Result<Option<String>, SchwabApiError>` (returns the `Location` header)
  - `GetOrderParams { account_number: String, order_id: i64 }` → `get_order`
  - `CancelOrderParams { account_number: String, order_id: i64 }` → `cancel_order(client, params) -> Result<(), SchwabApiError>`
  - `ReplaceOrderParams { account_number: String, order_id: i64, order: Value }` → `replace_order(client, params) -> Result<Option<String>, SchwabApiError>`
- Consumes: `SchwabClient` methods from Task 2 (`get_json`, `post_json_location`, `put_json_location`, `delete`).

`order: Value` is deliberate: `placeOrder`/`replaceOrder` request bodies are the same large discriminated-union shape (`orderLegCollection`, conditional `price`/`stopPrice` by `orderType`, optional `childOrderStrategies`, etc.) as the untyped responses — per the Global Constraints, this plan does not attempt to fully model that union. The MCP tool layer (Task 18) defines the user-facing JSON-Schema for order construction; this crate just forwards whatever well-formed JSON it's given.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/trader_orders.rs`:
```rust
use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_orders_hits_orders_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_orders(
        &client,
        GetOrdersParams { max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn get_orders_by_account_number_hits_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_orders_by_account_number(
        &client,
        GetOrdersByAccountNumberParams { account_number: "HASH123".into(), max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn place_order_returns_location_header() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/42"))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let location = place_order(&client, PlaceOrderParams { account_number: "HASH123".into(), order: serde_json::json!({}) })
        .await
        .unwrap();
    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/42".to_string()));
}

#[tokio::test]
async fn get_order_hits_order_id_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"orderId": 42})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_order(&client, GetOrderParams { account_number: "HASH123".into(), order_id: 42 }).await.unwrap();
    assert_eq!(data["orderId"], 42);
}

#[tokio::test]
async fn cancel_order_sends_delete() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    cancel_order(&client, CancelOrderParams { account_number: "HASH123".into(), order_id: 42 }).await.unwrap();
}

#[tokio::test]
async fn replace_order_sends_put_and_returns_location() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/43"))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let location = replace_order(
        &client,
        ReplaceOrderParams { account_number: "HASH123".into(), order_id: 42, order: serde_json::json!({}) },
    )
    .await
    .unwrap();
    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/43".to_string()));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test trader_orders`
Expected: FAIL to compile.

- [ ] **Step 3: Append order endpoints to `trader.rs`**

Append to the end of `crates/schwab-api/src/trader.rs`:
```rust
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOrdersParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn get_orders(client: &SchwabClient, params: GetOrdersParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/orders"), &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOrdersByAccountNumberParams {
    #[serde(skip)]
    pub account_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn get_orders_by_account_number(
    client: &SchwabClient,
    params: GetOrdersByAccountNumberParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders", params.account_number);
    client.get_json(&path, &params).await
}

pub struct PlaceOrderParams {
    pub account_number: String,
    pub order: Value,
}

pub async fn place_order(client: &SchwabClient, params: PlaceOrderParams) -> Result<Option<String>, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders", params.account_number);
    client.post_json_location(&path, &params.order).await
}

pub struct GetOrderParams {
    pub account_number: String,
    pub order_id: i64,
}

pub async fn get_order(client: &SchwabClient, params: GetOrderParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.get_json(&path, &()).await
}

pub struct CancelOrderParams {
    pub account_number: String,
    pub order_id: i64,
}

pub async fn cancel_order(client: &SchwabClient, params: CancelOrderParams) -> Result<(), SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.delete(&path).await
}

pub struct ReplaceOrderParams {
    pub account_number: String,
    pub order_id: i64,
    pub order: Value,
}

pub async fn replace_order(client: &SchwabClient, params: ReplaceOrderParams) -> Result<Option<String>, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.put_json_location(&path, &params.order).await
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test trader_orders`
Expected: PASS (6 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-api/src/trader.rs crates/schwab-api/tests/trader_orders.rs
git commit -m "Add trader order endpoints"
```

---

## Task 8: Trader endpoints — transactions and user preference

**Files:**
- Modify: `crates/schwab-api/src/trader.rs`
- Test: `crates/schwab-api/tests/trader_transactions.rs`

**Interfaces:**
- Produces:
  - `GetTransactionsParams { account_number: String, start_date: String, end_date: String, symbol: Option<String>, types: String }` → `get_transactions`
  - `GetTransactionParams { account_number: String, transaction_id: i64 }` → `get_transaction`
  - `get_user_preference(client: &SchwabClient) -> Result<Value, SchwabApiError>`
- Consumes: `SchwabClient::get_json` from Task 2.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-api/tests/trader_transactions.rs`:
```rust
use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_transactions_hits_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/transactions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_transactions(
        &client,
        GetTransactionsParams { account_number: "HASH123".into(), start_date: "2026-01-01T00:00:00Z".into(), end_date: "2026-02-01T00:00:00Z".into(), symbol: None, types: "TRADE".into() },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn get_transaction_hits_transaction_id_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/transactions/999"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"activityId": 999})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_transaction(&client, GetTransactionParams { account_number: "HASH123".into(), transaction_id: 999 })
        .await
        .unwrap();
    assert_eq!(data["activityId"], 999);
}

#[tokio::test]
async fn get_user_preference_hits_userpreference_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"accounts": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_user_preference(&client).await.unwrap();
    assert!(data.get("accounts").is_some());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-api --test trader_transactions`
Expected: FAIL to compile.

- [ ] **Step 3: Append transaction/preference endpoints to `trader.rs`**

Append to the end of `crates/schwab-api/src/trader.rs`:
```rust
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetTransactionsParams {
    #[serde(skip)]
    pub account_number: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    pub types: String,
}

pub async fn get_transactions(client: &SchwabClient, params: GetTransactionsParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/transactions", params.account_number);
    client.get_json(&path, &params).await
}

pub struct GetTransactionParams {
    pub account_number: String,
    pub transaction_id: i64,
}

pub async fn get_transaction(client: &SchwabClient, params: GetTransactionParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/transactions/{}", params.account_number, params.transaction_id);
    client.get_json(&path, &()).await
}

pub async fn get_user_preference(client: &SchwabClient) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/userPreference"), &()).await
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-api --test trader_transactions`
Expected: PASS (3 tests).

- [ ] **Step 5: Run the full `schwab-api` crate test suite**

Run: `cargo test -p schwab-api`
Expected: PASS (all tests across client, token, market_batch1, market_batch2, trader_accounts, trader_orders, trader_transactions — 27 tests total). This closes out the `schwab-api` crate; all 22 Schwab REST operations plus token exchange/refresh are implemented and tested.

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-api/src/trader.rs crates/schwab-api/tests/trader_transactions.rs
git commit -m "Add trader transaction and user preference endpoints"
```

---

## Task 9: Postgres storage layer

**Files:**
- Create: `crates/schwab-mcp/migrations/20260807000001_init.sql`
- Modify: `crates/schwab-mcp/src/storage.rs`
- Modify: `crates/schwab-mcp/Cargo.toml`
- Test: inline `#[cfg(test)] mod tests` in `storage.rs` (using `#[sqlx::test]`, which needs no separate `tests/` file since it manages its own ephemeral database per test)

**Interfaces:**
- Produces: `Storage::connect(database_url: &str) -> Result<Storage, sqlx::Error>`, `Storage::from_pool(pool: PgPool) -> Storage`, and per-table structs/methods:
  - `OAuthClient { client_id: String, client_secret: String, redirect_uris: Vec<String>, name: String }` + `insert_oauth_client`, `get_oauth_client`
  - `OAuthCode { code: String, client_id: String, redirect_uri: String, code_challenge: String, schwab_user_id: String, expires_at: DateTime<Utc> }` + `insert_oauth_code`, `take_oauth_code` (fetch-and-delete, atomic)
  - `McpToken { token: String, client_id: String, schwab_user_id: String, expires_at: DateTime<Utc> }` + `insert_mcp_token`, `get_valid_mcp_token`
  - `SchwabTokenRow { schwab_user_id: String, access_token: String, refresh_token: String, expires_at: DateTime<Utc> }` + `upsert_schwab_tokens`, `get_schwab_tokens`
- Consumes: nothing outside this crate.

**Prerequisite — a local Postgres instance is required from this task onward for tests:**
```bash
docker run --name schwab-mcp-pg -e POSTGRES_PASSWORD=postgres -p 5432:5432 -d postgres:16
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres
```
`sqlx::test` uses `DATABASE_URL` to connect to that server and provisions a fresh, migrated, throwaway database per test automatically — you don't create per-test databases by hand.

- [ ] **Step 1: Add sqlx test/migrate features**

Edit `crates/schwab-mcp/Cargo.toml`, change the `sqlx` line under `[dependencies]` to:
```toml
sqlx = { version = "0.8", features = ["runtime-tokio-rustls", "postgres", "chrono", "uuid", "macros", "migrate"] }
```

- [ ] **Step 2: Write the failing tests**

Replace `crates/schwab-mcp/src/storage.rs` with (tests first, `Storage` implementation is `todo!()`-free but the module won't compile until Step 4 — see note below):
```rust
use chrono::{DateTime, Utc};
use sqlx::PgPool;

#[derive(Debug, Clone)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uris: Vec<String>,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct OAuthCode {
    pub code: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub schwab_user_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct McpToken {
    pub token: String,
    pub client_id: String,
    pub schwab_user_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SchwabTokenRow {
    pub schwab_user_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct Storage {
    pool: PgPool,
}

impl Storage {
    pub async fn connect(database_url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPool::connect(database_url).await?;
        Ok(Self { pool })
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn insert_oauth_client(&self, client_id: &str, client_secret: &str, redirect_uris: &[String], name: &str) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO oauth_clients (client_id, client_secret, redirect_uris, name) VALUES ($1, $2, $3, $4)",
            client_id, client_secret, redirect_uris, name
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_oauth_client(&self, client_id: &str) -> Result<Option<OAuthClient>, sqlx::Error> {
        let row = sqlx::query!(
            "SELECT client_id, client_secret, redirect_uris, name FROM oauth_clients WHERE client_id = $1",
            client_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| OAuthClient {
            client_id: r.client_id,
            client_secret: r.client_secret,
            redirect_uris: r.redirect_uris,
            name: r.name,
        }))
    }

    pub async fn insert_oauth_code(&self, code: &OAuthCode) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO oauth_codes (code, client_id, redirect_uri, code_challenge, schwab_user_id, expires_at) VALUES ($1, $2, $3, $4, $5, $6)",
            code.code, code.client_id, code.redirect_uri, code.code_challenge, code.schwab_user_id, code.expires_at
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Fetches and deletes the code in one statement so it can only ever be exchanged once.
    pub async fn take_oauth_code(&self, code: &str) -> Result<Option<OAuthCode>, sqlx::Error> {
        let row = sqlx::query!(
            "DELETE FROM oauth_codes WHERE code = $1 AND expires_at > now() RETURNING client_id, redirect_uri, code_challenge, schwab_user_id, expires_at",
            code
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| OAuthCode {
            code: code.to_string(),
            client_id: r.client_id,
            redirect_uri: r.redirect_uri,
            code_challenge: r.code_challenge,
            schwab_user_id: r.schwab_user_id,
            expires_at: r.expires_at,
        }))
    }

    pub async fn insert_mcp_token(&self, token: &McpToken) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO mcp_tokens (token, client_id, schwab_user_id, expires_at) VALUES ($1, $2, $3, $4)",
            token.token, token.client_id, token.schwab_user_id, token.expires_at
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_valid_mcp_token(&self, token: &str) -> Result<Option<McpToken>, sqlx::Error> {
        let row = sqlx::query!(
            "SELECT token, client_id, schwab_user_id, expires_at FROM mcp_tokens WHERE token = $1 AND expires_at > now()",
            token
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| McpToken {
            token: r.token,
            client_id: r.client_id,
            schwab_user_id: r.schwab_user_id,
            expires_at: r.expires_at,
        }))
    }

    pub async fn upsert_schwab_tokens(&self, row: &SchwabTokenRow) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO schwab_tokens (schwab_user_id, access_token, refresh_token, expires_at, updated_at)
             VALUES ($1, $2, $3, $4, now())
             ON CONFLICT (schwab_user_id) DO UPDATE SET access_token = $2, refresh_token = $3, expires_at = $4, updated_at = now()",
            row.schwab_user_id, row.access_token, row.refresh_token, row.expires_at
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_schwab_tokens(&self, schwab_user_id: &str) -> Result<Option<SchwabTokenRow>, sqlx::Error> {
        let row = sqlx::query!(
            "SELECT schwab_user_id, access_token, refresh_token, expires_at FROM schwab_tokens WHERE schwab_user_id = $1",
            schwab_user_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| SchwabTokenRow {
            schwab_user_id: r.schwab_user_id,
            access_token: r.access_token,
            refresh_token: r.refresh_token,
            expires_at: r.expires_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_and_get_oauth_client(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test Client")
            .await
            .unwrap();
        let client = storage.get_oauth_client("cid").await.unwrap().unwrap();
        assert_eq!(client.client_secret, "secret");
        assert_eq!(client.redirect_uris, vec!["https://example.com/cb".to_string()]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_oauth_client_missing_returns_none(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        assert!(storage.get_oauth_client("nope").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn take_oauth_code_deletes_after_fetch(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test Client")
            .await
            .unwrap();
        storage
            .insert_oauth_code(&OAuthCode {
                code: "code123".into(),
                client_id: "cid".into(),
                redirect_uri: "https://example.com/cb".into(),
                code_challenge: "chal".into(),
                schwab_user_id: "user1".into(),
                expires_at: Utc::now() + Duration::minutes(10),
            })
            .await
            .unwrap();

        let taken = storage.take_oauth_code("code123").await.unwrap().unwrap();
        assert_eq!(taken.schwab_user_id, "user1");

        assert!(storage.take_oauth_code("code123").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn take_oauth_code_expired_returns_none(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test Client")
            .await
            .unwrap();
        storage
            .insert_oauth_code(&OAuthCode {
                code: "expired".into(),
                client_id: "cid".into(),
                redirect_uri: "https://example.com/cb".into(),
                code_challenge: "chal".into(),
                schwab_user_id: "user1".into(),
                expires_at: Utc::now() - Duration::minutes(1),
            })
            .await
            .unwrap();

        assert!(storage.take_oauth_code("expired").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mcp_token_roundtrip_respects_expiry(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test Client")
            .await
            .unwrap();
        storage
            .insert_mcp_token(&McpToken {
                token: "tok1".into(),
                client_id: "cid".into(),
                schwab_user_id: "user1".into(),
                expires_at: Utc::now() + Duration::days(1),
            })
            .await
            .unwrap();
        assert!(storage.get_valid_mcp_token("tok1").await.unwrap().is_some());

        storage
            .insert_mcp_token(&McpToken {
                token: "expired-tok".into(),
                client_id: "cid".into(),
                schwab_user_id: "user1".into(),
                expires_at: Utc::now() - Duration::days(1),
            })
            .await
            .unwrap();
        assert!(storage.get_valid_mcp_token("expired-tok").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_schwab_tokens_overwrites_existing(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let base = SchwabTokenRow {
            schwab_user_id: "user1".into(),
            access_token: "at1".into(),
            refresh_token: "rt1".into(),
            expires_at: Utc::now() + Duration::minutes(30),
        };
        storage.upsert_schwab_tokens(&base).await.unwrap();
        storage
            .upsert_schwab_tokens(&SchwabTokenRow { access_token: "at2".into(), refresh_token: "rt2".into(), ..base })
            .await
            .unwrap();

        let row = storage.get_schwab_tokens("user1").await.unwrap().unwrap();
        assert_eq!(row.access_token, "at2");
        assert_eq!(row.refresh_token, "rt2");
    }
}
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib storage`
Expected: FAIL — `oauth_clients`/`oauth_codes`/`mcp_tokens`/`schwab_tokens` tables don't exist yet (`sqlx::query!` macro compilation itself will fail without the tables present, since it validates queries against a live/offline schema at compile time — the migration in Step 4 must exist before this even compiles, not just before tests pass).

- [ ] **Step 4: Write the migration**

Create `crates/schwab-mcp/migrations/20260807000001_init.sql`:
```sql
CREATE TABLE oauth_clients (
    client_id TEXT PRIMARY KEY,
    client_secret TEXT NOT NULL,
    redirect_uris TEXT[] NOT NULL,
    name TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE oauth_codes (
    code TEXT PRIMARY KEY,
    client_id TEXT NOT NULL REFERENCES oauth_clients(client_id),
    redirect_uri TEXT NOT NULL,
    code_challenge TEXT NOT NULL,
    schwab_user_id TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE TABLE mcp_tokens (
    token TEXT PRIMARY KEY,
    client_id TEXT NOT NULL REFERENCES oauth_clients(client_id),
    schwab_user_id TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE schwab_tokens (
    schwab_user_id TEXT PRIMARY KEY,
    access_token TEXT NOT NULL,
    refresh_token TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX mcp_tokens_expires_at_idx ON mcp_tokens (expires_at);
CREATE INDEX oauth_codes_expires_at_idx ON oauth_codes (expires_at);
```

`sqlx::query!` needs a live database to check against at compile time by default. Since `DATABASE_URL` is already exported (from the Prerequisite above) and points at a real Postgres server, run the migration against it once so `cargo build`/`cargo test` can compile the `query!` macros:
```bash
cargo install sqlx-cli --no-default-features --features rustls,postgres
sqlx database create
sqlx migrate run --source crates/schwab-mcp/migrations
```

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib storage`
Expected: PASS (6 tests). Each `#[sqlx::test]` provisions and migrates its own scratch database automatically, independent of the one you just created by hand in Step 4 (that one exists solely so `query!` has a schema to type-check against at compile time).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-mcp/migrations crates/schwab-mcp/src/storage.rs crates/schwab-mcp/Cargo.toml
git commit -m "Add Postgres storage layer for OAuth clients, codes, MCP tokens, and Schwab tokens"
```

---

## Task 10: PKCE verification, random tokens, and signed/encrypted state

**Files:**
- Create: `crates/schwab-mcp/src/auth/mod.rs`
- Create: `crates/schwab-mcp/src/auth/util.rs`
- Create: `crates/schwab-mcp/src/auth/pkce.rs`
- Create: `crates/schwab-mcp/src/auth/state.rs`
- Modify: `crates/schwab-mcp/src/lib.rs`

**Interfaces:**
- Produces: `AuthError` enum (in `auth/mod.rs`); `generate_random_token(byte_len: usize) -> String` (base64url, no padding); `code_challenge_s256(verifier: &str) -> String`, `verify_pkce(verifier: &str, challenge: &str) -> bool` (in `auth/pkce.rs`); `OAuthState { client_id: String, redirect_uri: String, code_challenge: String, mcp_client_state: Option<String> }`, `encode_state(key: &[u8; 32], state: &OAuthState) -> Result<String, AuthError>`, `decode_and_verify_state(key: &[u8; 32], encoded: &str) -> Result<OAuthState, AuthError>` (in `auth/state.rs`).
- Consumes: nothing outside this crate (pure functions, no DB/network — matches the design doc's testing strategy for this layer).

- [ ] **Step 1: Write the failing tests**

Create `crates/schwab-mcp/src/auth/pkce.rs`:
```rust
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};

pub fn code_challenge_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

pub fn verify_pkce(verifier: &str, challenge: &str) -> bool {
    code_challenge_s256(verifier) == challenge
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_verifier_and_challenge_pass() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = code_challenge_s256(verifier);
        assert!(verify_pkce(verifier, &challenge));
    }

    #[test]
    fn mismatched_verifier_fails() {
        let challenge = code_challenge_s256("correct-verifier");
        assert!(!verify_pkce("wrong-verifier", &challenge));
    }

    #[test]
    fn known_test_vector_matches_rfc7636_appendix_b() {
        // RFC 7636 Appendix B worked example.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(code_challenge_s256(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
```

Create `crates/schwab-mcp/src/auth/util.rs`:
```rust
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;

pub fn generate_random_token(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_url_safe_tokens_of_expected_length() {
        let token = generate_random_token(32);
        assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        // 32 raw bytes -> ceil(32*8/6) = 43 base64url chars, no padding.
        assert_eq!(token.len(), 43);
    }

    #[test]
    fn generates_distinct_tokens() {
        assert_ne!(generate_random_token(32), generate_random_token(32));
    }
}
```

Create `crates/schwab-mcp/src/auth/state.rs`:
```rust
use crate::auth::AuthError;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthState {
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub mcp_client_state: Option<String>,
}

pub fn encode_state(key: &[u8; 32], state: &OAuthState) -> Result<String, AuthError> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let plaintext = serde_json::to_vec(state).map_err(|_| AuthError::InvalidState)?;
    let ciphertext = cipher.encrypt(nonce, plaintext.as_ref()).map_err(|_| AuthError::InvalidState)?;

    let mut payload = nonce_bytes.to_vec();
    payload.extend_from_slice(&ciphertext);
    Ok(URL_SAFE_NO_PAD.encode(payload))
}

pub fn decode_and_verify_state(key: &[u8; 32], encoded: &str) -> Result<OAuthState, AuthError> {
    let payload = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| AuthError::InvalidState)?;
    if payload.len() < 12 {
        return Err(AuthError::InvalidState);
    }
    let (nonce_bytes, ciphertext) = payload.split_at(12);

    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| AuthError::InvalidState)?;

    serde_json::from_slice(&plaintext).map_err(|_| AuthError::InvalidState)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> [u8; 32] {
        [7u8; 32]
    }

    fn sample_state() -> OAuthState {
        OAuthState {
            client_id: "cid".into(),
            redirect_uri: "https://example.com/cb".into(),
            code_challenge: "chal123".into(),
            mcp_client_state: Some("client-csrf-value".into()),
        }
    }

    #[test]
    fn roundtrip_preserves_state() {
        let encoded = encode_state(&key(), &sample_state()).unwrap();
        let decoded = decode_and_verify_state(&key(), &encoded).unwrap();
        assert_eq!(decoded, sample_state());
    }

    #[test]
    fn wrong_key_fails_to_decrypt() {
        let encoded = encode_state(&key(), &sample_state()).unwrap();
        let wrong_key = [9u8; 32];
        assert!(decode_and_verify_state(&wrong_key, &encoded).is_err());
    }

    #[test]
    fn tampered_ciphertext_fails_to_decrypt() {
        let mut encoded_bytes = URL_SAFE_NO_PAD.decode(encode_state(&key(), &sample_state()).unwrap()).unwrap();
        let last = encoded_bytes.len() - 1;
        encoded_bytes[last] ^= 0xFF;
        let tampered = URL_SAFE_NO_PAD.encode(encoded_bytes);
        assert!(decode_and_verify_state(&key(), &tampered).is_err());
    }

    #[test]
    fn garbage_input_fails_cleanly() {
        assert!(decode_and_verify_state(&key(), "not-valid-base64!!!").is_err());
    }
}
```

Create `crates/schwab-mcp/src/auth/mod.rs`:
```rust
pub mod pkce;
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
}
```

Update `crates/schwab-mcp/src/lib.rs` — it already has `pub mod auth;` from Task 1; no change needed there since `auth/mod.rs` now has real content instead of being empty.

- [ ] **Step 2: Run tests**

Run: `cargo test -p schwab-mcp --lib auth`
Expected: PASS (9 tests: 3 in `pkce`, 2 in `util`, 4 in `state`) — these are pure functions, so unlike Task 9 there's no separate "write failing test, watch it fail" gap here worth stepping through mechanically; write Step 1's files in the order shown (tests are already colocated with implementation in each file via `#[cfg(test)] mod tests`) and run this once everything above is in place.

- [ ] **Step 3: Commit**

```bash
git add crates/schwab-mcp/src/auth
git commit -m "Add PKCE verification, random token generation, and signed/encrypted OAuth state"
```

---

## Task 11: Schwab-facing OAuth client (authorize + callback)

**Files:**
- Create: `crates/schwab-mcp/src/auth/schwab.rs`
- Modify: `crates/schwab-mcp/src/auth/mod.rs`
- Modify: `crates/schwab-mcp/src/config.rs`
- Test: `crates/schwab-mcp/tests/schwab_callback.rs`

**Interfaces:**
- Produces: `SchwabAuthConfig { client_id: String, client_secret: String, redirect_uri: String, oauth_base_url: String, api_base_url: String, state_key: [u8; 32] }`, `build_schwab_authorize_url(config: &SchwabAuthConfig, encoded_state: &str) -> String`, `async fn handle_schwab_callback(config: &SchwabAuthConfig, storage: &Storage, http: &reqwest::Client, code: &str, state_param: &str) -> Result<SchwabCallbackResult, AuthError>` where `SchwabCallbackResult { oauth_code: String, redirect_uri: String, mcp_client_state: Option<String> }` — the caller (Task 13's `/oauth/authorize` sets up the redirect that lands here in the first place; the Axum route wiring itself happens in Task 20) redirects the user-agent to `{redirect_uri}?code={oauth_code}&state={mcp_client_state}`.
- Consumes: `OAuthState`/`encode_state`/`decode_and_verify_state` (Task 10), `Storage` + `OAuthCode` (Task 9), `schwab_api::token::exchange_code` (Task 3), `schwab_api::trader::get_user_preference` (Task 8).

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-mcp/tests/schwab_callback.rs`:
```rust
use schwab_mcp::auth::schwab::{build_schwab_authorize_url, handle_schwab_callback, SchwabAuthConfig};
use schwab_mcp::auth::state::{encode_state, OAuthState};
use schwab_mcp::storage::Storage;
use sqlx::PgPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config_for(server: &MockServer) -> SchwabAuthConfig {
    SchwabAuthConfig {
        client_id: "schwab-cid".into(),
        client_secret: "schwab-secret".into(),
        redirect_uri: "https://our-server.example.com/schwab/callback".into(),
        oauth_base_url: server.uri(),
        api_base_url: server.uri(),
        state_key: [3u8; 32],
    }
}

#[test]
fn authorize_url_includes_client_id_and_state() {
    let config = SchwabAuthConfig {
        client_id: "schwab-cid".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://our-server.example.com/schwab/callback".into(),
        oauth_base_url: "https://api.schwabapi.com".into(),
        api_base_url: "https://api.schwabapi.com".into(),
        state_key: [1u8; 32],
    };
    let url = build_schwab_authorize_url(&config, "encoded-state-value");
    assert!(url.starts_with("https://api.schwabapi.com/v1/oauth/authorize?"));
    assert!(url.contains("client_id=schwab-cid"));
    assert!(url.contains("response_type=code"));
    assert!(url.contains("state=encoded-state-value"));
    assert!(url.contains(&format!(
        "redirect_uri={}",
        urlencoding::encode("https://our-server.example.com/schwab/callback")
    )));
}

#[sqlx::test(migrations = "../../crates/schwab-mcp/migrations")]
async fn callback_exchanges_code_resolves_user_and_mints_oauth_code(pool: PgPool) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "accounts": [],
            "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}],
            "offers": []
        })))
        .mount(&server)
        .await;

    let storage = Storage::from_pool(pool);
    storage
        .insert_oauth_client("mcp-client-1", "mcp-secret", &["https://claude.example.com/cb".to_string()], "Claude")
        .await
        .unwrap();

    let config = config_for(&server);
    let state = OAuthState {
        client_id: "mcp-client-1".into(),
        redirect_uri: "https://claude.example.com/cb".into(),
        code_challenge: "challenge123".into(),
        mcp_client_state: Some("client-csrf".into()),
    };
    let encoded_state = encode_state(&config.state_key, &state).unwrap();

    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&config, &storage, &http, "schwab-auth-code", &encoded_state)
        .await
        .unwrap();

    assert_eq!(result.redirect_uri, "https://claude.example.com/cb");
    assert_eq!(result.mcp_client_state, Some("client-csrf".to_string()));

    let taken = storage.take_oauth_code(&result.oauth_code).await.unwrap().unwrap();
    assert_eq!(taken.client_id, "mcp-client-1");
    assert_eq!(taken.schwab_user_id, "SCHWAB-USER-1");
    assert_eq!(taken.code_challenge, "challenge123");

    let tokens = storage.get_schwab_tokens("SCHWAB-USER-1").await.unwrap().unwrap();
    assert_eq!(tokens.access_token, "at");
    assert_eq!(tokens.refresh_token, "rt");
}

#[sqlx::test(migrations = "../../crates/schwab-mcp/migrations")]
async fn callback_rejects_tampered_state(pool: PgPool) {
    let server = MockServer::start().await;
    let storage = Storage::from_pool(pool);
    let config = config_for(&server);

    let result = handle_schwab_callback(&config, &storage, &reqwest::Client::new(), "any-code", "not-a-valid-state")
        .await;

    assert!(result.is_err());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --test schwab_callback`
Expected: FAIL to compile — `auth::schwab` module doesn't exist yet; also add `urlencoding` as a dev-dependency (Step 3).

- [ ] **Step 3: Add dev-dependency**

Edit `crates/schwab-mcp/Cargo.toml`, under `[dev-dependencies]`, add:
```toml
urlencoding = "2"
```

- [ ] **Step 4: Implement `auth/schwab.rs`**

Create `crates/schwab-mcp/src/auth/schwab.rs`:
```rust
use crate::auth::state::{decode_and_verify_state, encode_state, OAuthState};
use crate::auth::util::generate_random_token;
use crate::auth::AuthError;
use crate::storage::{OAuthCode, Storage};
use chrono::{Duration, Utc};

#[derive(Debug, Clone)]
pub struct SchwabAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub oauth_base_url: String,
    pub api_base_url: String,
    pub state_key: [u8; 32],
}

pub struct SchwabCallbackResult {
    pub oauth_code: String,
    pub redirect_uri: String,
    pub mcp_client_state: Option<String>,
}

/// Called by the `/oauth/authorize` route (Task 13) once the user has approved
/// the MCP client; `encoded_state` carries that client's client_id/redirect_uri/
/// code_challenge/state through the Schwab round trip.
pub fn build_schwab_authorize_url(config: &SchwabAuthConfig, encoded_state: &str) -> String {
    let mut url = url::Url::parse(&format!("{}/v1/oauth/authorize", config.oauth_base_url)).expect("valid base url");
    url.query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &config.redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("state", encoded_state);
    url.to_string()
}

pub async fn handle_schwab_callback(
    config: &SchwabAuthConfig,
    storage: &Storage,
    http: &reqwest::Client,
    code: &str,
    state_param: &str,
) -> Result<SchwabCallbackResult, AuthError> {
    let state: OAuthState = decode_and_verify_state(&config.state_key, state_param)?;

    let tokens = schwab_api::token::exchange_code(
        http,
        &config.oauth_base_url,
        &config.client_id,
        &config.client_secret,
        code,
        &config.redirect_uri,
    )
    .await?;

    let schwab_client = schwab_api::SchwabClient::new(config.api_base_url.clone(), tokens.access_token.clone());
    let preference = schwab_api::trader::get_user_preference(&schwab_client).await?;
    let schwab_user_id = preference["streamerInfo"][0]["schwabClientCustomerId"]
        .as_str()
        .ok_or(AuthError::InvalidState)?
        .to_string();

    storage
        .upsert_schwab_tokens(&crate::storage::SchwabTokenRow {
            schwab_user_id: schwab_user_id.clone(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: Utc::now() + Duration::seconds(tokens.expires_in),
        })
        .await?;

    let oauth_code = generate_random_token(32);
    storage
        .insert_oauth_code(&OAuthCode {
            code: oauth_code.clone(),
            client_id: state.client_id,
            redirect_uri: state.redirect_uri.clone(),
            code_challenge: state.code_challenge,
            schwab_user_id,
            expires_at: Utc::now() + Duration::minutes(10),
        })
        .await?;

    Ok(SchwabCallbackResult { oauth_code, redirect_uri: state.redirect_uri, mcp_client_state: state.mcp_client_state })
}
```

Add `pub mod schwab;` to `crates/schwab-mcp/src/auth/mod.rs`, and add the `url` crate to `crates/schwab-mcp/Cargo.toml` under `[dependencies]`:
```toml
url = "2"
```

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --test schwab_callback`
Expected: PASS (3 tests).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-mcp/src/auth/schwab.rs crates/schwab-mcp/src/auth/mod.rs crates/schwab-mcp/Cargo.toml crates/schwab-mcp/tests/schwab_callback.rs
git commit -m "Add Schwab-facing OAuth authorize/callback flow"
```

---

## Task 12: Dynamic client registration (`POST /oauth/register`)

**Files:**
- Create: `crates/schwab-mcp/src/auth/provider.rs`
- Modify: `crates/schwab-mcp/src/auth/mod.rs`
- Modify: `crates/schwab-mcp/Cargo.toml`
- Test: inline in `provider.rs`

**Interfaces:**
- Produces: `AppState { storage: Storage, schwab_config: SchwabAuthConfig }` (`Clone`), `RegisterRequest { redirect_uris: Vec<String>, client_name: String }` (Deserialize), `RegisterResponse { client_id: String, client_secret: String, redirect_uris: Vec<String>, client_name: String }` (Serialize), `pub fn provider_router(state: AppState) -> axum::Router`.
- Consumes: `Storage::insert_oauth_client` (Task 9), `generate_random_token` (Task 10), `SchwabAuthConfig` (Task 11).

- [ ] **Step 1: Add axum test/tower dependencies**

Edit `crates/schwab-mcp/Cargo.toml`, under `[dev-dependencies]`, add:
```toml
tower = { version = "0.5", features = ["util"] }
http-body-util = "0.1"
```

- [ ] **Step 2: Write the failing test**

Create `crates/schwab-mcp/src/auth/provider.rs`:
```rust
use crate::auth::schwab::SchwabAuthConfig;
use crate::auth::util::generate_random_token;
use crate::storage::Storage;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
    pub schwab_config: SchwabAuthConfig,
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub redirect_uris: Vec<String>,
    pub client_name: String,
}

#[derive(Debug, Serialize)]
pub struct RegisterResponse {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uris: Vec<String>,
    pub client_name: String,
}

async fn register_client(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, axum::http::StatusCode> {
    let client_id = generate_random_token(16);
    let client_secret = generate_random_token(32);

    state
        .storage
        .insert_oauth_client(&client_id, &client_secret, &req.redirect_uris, &req.client_name)
        .await
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(RegisterResponse {
        client_id,
        client_secret,
        redirect_uris: req.redirect_uris,
        client_name: req.client_name,
    }))
}

pub fn provider_router(state: AppState) -> Router {
    Router::new().route("/oauth/register", post(register_client)).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[sqlx::test(migrations = "./migrations")]
    async fn register_creates_client_and_returns_credentials(pool: PgPool) {
        let state = AppState {
            storage: Storage::from_pool(pool),
            schwab_config: SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: "https://api.schwabapi.com".into(),
                api_base_url: "https://api.schwabapi.com".into(),
                state_key: [1u8; 32],
            },
        };
        let app = provider_router(state.clone());

        let body = serde_json::json!({
            "redirect_uris": ["https://claude.example.com/cb"],
            "client_name": "Claude Desktop"
        });
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/register")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let parsed: RegisterResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!parsed.client_id.is_empty());
        assert!(!parsed.client_secret.is_empty());
        assert_eq!(parsed.client_name, "Claude Desktop");

        let stored = state.storage.get_oauth_client(&parsed.client_id).await.unwrap().unwrap();
        assert_eq!(stored.client_secret, parsed.client_secret);
    }
}
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: FAIL to compile — `auth::provider` isn't declared in `auth/mod.rs` yet, and `axum`'s `Json`/`State`/routing aren't referenced anywhere else in the crate yet either, so this is the first real compile of that wiring.

- [ ] **Step 4: Register the module**

Add `pub mod provider;` to `crates/schwab-mcp/src/auth/mod.rs`.

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: PASS (1 test).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-mcp/src/auth/provider.rs crates/schwab-mcp/src/auth/mod.rs crates/schwab-mcp/Cargo.toml
git commit -m "Add OAuth dynamic client registration endpoint"
```

---

## Task 13: Provider authorize, Schwab callback, and token endpoints

**Files:**
- Modify: `crates/schwab-mcp/src/auth/provider.rs`

**Interfaces:**
- Produces: three more routes on `provider_router`: `GET /oauth/authorize`, `GET /schwab/callback`, `POST /oauth/token`. `TokenResponse { access_token: String, token_type: String, expires_in: i64 }` (Serialize, the response we hand back to the MCP client — distinct from `schwab_api::token::TokenResponse`, which is Schwab's own token response).
- Consumes: `build_schwab_authorize_url`/`handle_schwab_callback` (Task 11), `encode_state`/`decode_and_verify_state` (Task 10), `verify_pkce` (Task 10), `Storage::get_oauth_client`/`take_oauth_code`/`insert_mcp_token` (Task 9), `generate_random_token` (Task 10).

Scope simplification vs. the original: the original renders a custom HTML consent dialog naming the requesting client before redirecting to Schwab. This port skips that extra screen and redirects straight to Schwab's own authorization page — Schwab's login/consent screen is already the meaningful authorization step for a single Schwab account, and dynamic client registration means there's often no human-friendly client identity to show anyway. Revisit if this ever needs to serve multiple distinct Schwab accounts through one deployment.

- [ ] **Step 1: Write the failing tests**

Append to the `mod tests` block in `crates/schwab-mcp/src/auth/provider.rs` (keep the existing `register_creates_client_and_returns_credentials` test):
```rust
    use crate::auth::pkce::code_challenge_s256;
    use crate::auth::state::decode_and_verify_state;
    use wiremock::matchers::{method as wm_method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn seed_client(storage: &Storage) -> (String, String) {
        let client_id = "mcp-client-1".to_string();
        let client_secret = "mcp-secret".to_string();
        storage
            .insert_oauth_client(&client_id, &client_secret, &["https://claude.example.com/cb".to_string()], "Claude")
            .await
            .unwrap();
        (client_id, client_secret)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_redirects_to_schwab_with_encoded_state(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, _) = seed_client(&storage).await;
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config: schwab_config.clone() });

        let verifier = "test-verifier-value-that-is-long-enough";
        let challenge = code_challenge_s256(verifier);
        let uri = format!(
            "/oauth/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=client-csrf-1"
        );

        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::FOUND);
        let location = response.headers().get("Location").unwrap().to_str().unwrap();
        assert!(location.starts_with("https://api.schwabapi.com/v1/oauth/authorize?"));

        let encoded_state = url::Url::parse(location)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .to_string();
        let decoded = decode_and_verify_state(&schwab_config.state_key, &encoded_state).unwrap();
        assert_eq!(decoded.client_id, client_id);
        assert_eq!(decoded.code_challenge, challenge);
        assert_eq!(decoded.mcp_client_state, Some("client-csrf-1".to_string()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_rejects_unknown_client(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x&code_challenge_method=S256";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn full_flow_authorize_callback_token_issues_bearer_token(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(wm_method("POST"))
            .and(wm_path("/v1/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
            })))
            .mount(&schwab_server)
            .await;
        Mock::given(wm_method("GET"))
            .and(wm_path("/trader/v1/userPreference"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accounts": [], "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}], "offers": []
            })))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: schwab_server.uri(),
            api_base_url: schwab_server.uri(),
            state_key: [4u8; 32],
        };
        let app_state = AppState { storage: storage.clone(), schwab_config: schwab_config.clone() };

        let verifier = "test-verifier-value-that-is-long-enough";
        let challenge = code_challenge_s256(verifier);
        let authorize_uri = format!(
            "/oauth/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=client-csrf-1"
        );
        let authorize_resp = provider_router(app_state.clone())
            .oneshot(Request::builder().uri(authorize_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let schwab_redirect = authorize_resp.headers().get("Location").unwrap().to_str().unwrap().to_string();
        let encoded_state = url::Url::parse(&schwab_redirect).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();

        let callback_uri = format!("/schwab/callback?code=schwab-auth-code&state={encoded_state}");
        let callback_resp = provider_router(app_state.clone())
            .oneshot(Request::builder().uri(callback_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(callback_resp.status(), StatusCode::FOUND);
        let final_redirect = callback_resp.headers().get("Location").unwrap().to_str().unwrap().to_string();
        let final_url = url::Url::parse(&final_redirect).unwrap();
        assert_eq!(final_url.origin().unicode_serialization() + final_url.path(), "https://claude.example.com/cb");
        let oauth_code = final_url.query_pairs().find(|(k, _)| k == "code").unwrap().1.to_string();

        let token_body = format!(
            "grant_type=authorization_code&code={oauth_code}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier={verifier}"
        );
        let token_resp = provider_router(app_state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(token_resp.status(), StatusCode::OK);
        let bytes = token_resp.into_body().collect().await.unwrap().to_bytes();
        let parsed: super::TokenResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!parsed.access_token.is_empty());

        let valid = storage.get_valid_mcp_token(&parsed.access_token).await.unwrap().unwrap();
        assert_eq!(valid.schwab_user_id, "SCHWAB-USER-1");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn token_rejects_wrong_code_verifier(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        storage
            .insert_oauth_code(&crate::storage::OAuthCode {
                code: "code1".into(),
                client_id: client_id.clone(),
                redirect_uri: "https://claude.example.com/cb".into(),
                code_challenge: code_challenge_s256("correct-verifier"),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            })
            .await
            .unwrap();
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let token_body = format!(
            "grant_type=authorization_code&code=code1&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier=wrong-verifier"
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: FAIL to compile — `/oauth/authorize`, `/schwab/callback`, `/oauth/token` routes and `TokenResponse` don't exist yet; `Storage` needs `#[derive(Clone)]` (it already derives `Clone` from Task 9).

- [ ] **Step 3: Implement the three handlers**

Add to `crates/schwab-mcp/src/auth/provider.rs` (above the existing `provider_router` function, then update that function in Step 4):
```rust
use crate::auth::pkce::verify_pkce;
use crate::auth::schwab::{build_schwab_authorize_url, handle_schwab_callback};
use crate::auth::state::{encode_state, OAuthState};
use axum::extract::{Form, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect};
use axum::routing::get;

#[derive(Debug, Deserialize)]
pub struct AuthorizeQuery {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: Option<String>,
}

async fn authorize(State(state): State<AppState>, Query(q): Query<AuthorizeQuery>) -> Result<impl IntoResponse, StatusCode> {
    if q.response_type != "code" || q.code_challenge_method != "S256" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let client = state
        .storage
        .get_oauth_client(&q.client_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::BAD_REQUEST)?;
    if !client.redirect_uris.contains(&q.redirect_uri) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let oauth_state = OAuthState {
        client_id: q.client_id,
        redirect_uri: q.redirect_uri,
        code_challenge: q.code_challenge,
        mcp_client_state: q.state,
    };
    let encoded = encode_state(&state.schwab_config.state_key, &oauth_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let url = build_schwab_authorize_url(&state.schwab_config, &encoded);
    Ok(Redirect::to(&url))
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: String,
    pub state: String,
}

async fn schwab_callback(State(state): State<AppState>, Query(q): Query<CallbackQuery>) -> Result<impl IntoResponse, StatusCode> {
    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&state.schwab_config, &state.storage, &http, &q.code, &q.state)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;

    let mut redirect_url = url::Url::parse(&result.redirect_uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    redirect_url.query_pairs_mut().append_pair("code", &result.oauth_code);
    if let Some(mcp_state) = &result.mcp_client_state {
        redirect_url.query_pairs_mut().append_pair("state", mcp_state);
    }
    Ok(Redirect::to(redirect_url.as_str()))
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    pub code: String,
    pub redirect_uri: String,
    pub client_id: String,
    pub client_secret: String,
    pub code_verifier: String,
}

#[derive(Debug, Serialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
}

const MCP_TOKEN_LIFETIME_SECS: i64 = 60 * 60 * 24 * 365;

async fn token(State(state): State<AppState>, Form(req): Form<TokenRequest>) -> Result<Json<TokenResponse>, StatusCode> {
    if req.grant_type != "authorization_code" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let client = state
        .storage
        .get_oauth_client(&req.client_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::BAD_REQUEST)?;
    if client.client_secret != req.client_secret {
        return Err(StatusCode::BAD_REQUEST);
    }

    let code = state
        .storage
        .take_oauth_code(&req.code)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::BAD_REQUEST)?;

    if code.client_id != req.client_id || code.redirect_uri != req.redirect_uri {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !verify_pkce(&req.code_verifier, &code.code_challenge) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let token_value = generate_random_token(32);
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(MCP_TOKEN_LIFETIME_SECS);
    state
        .storage
        .insert_mcp_token(&crate::storage::McpToken {
            token: token_value.clone(),
            client_id: req.client_id,
            schwab_user_id: code.schwab_user_id,
            expires_at,
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(TokenResponse { access_token: token_value, token_type: "Bearer".to_string(), expires_in: MCP_TOKEN_LIFETIME_SECS }))
}
```

The `_headers: HeaderMap` import above is unused by this handler set as written — remove the `use axum::http::HeaderMap;` line if `cargo build` warns about it (Task 14's middleware is where headers actually get inspected).

- [ ] **Step 4: Wire the new routes into `provider_router`**

Replace the existing `provider_router` function in `crates/schwab-mcp/src/auth/provider.rs`:
```rust
pub fn provider_router(state: AppState) -> Router {
    Router::new()
        .route("/oauth/register", post(register_client))
        .route("/oauth/authorize", get(authorize))
        .route("/schwab/callback", get(schwab_callback))
        .route("/oauth/token", post(token))
        .with_state(state)
}
```

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: PASS (6 tests: registration + 4 new + the wrong-verifier rejection).

- [ ] **Step 6: Commit**

```bash
git add crates/schwab-mcp/src/auth/provider.rs
git commit -m "Add OAuth authorize, Schwab callback, and token endpoints"
```

---

## Task 14: Bearer-token auth middleware for `/mcp`

**Files:**
- Create: `crates/schwab-mcp/src/auth/middleware.rs`
- Modify: `crates/schwab-mcp/src/auth/mod.rs`

**Interfaces:**
- Produces: `AuthContext { schwab_user_id: String }` (`Clone`, defined in `auth/mod.rs` since Task 17-18's tool handlers depend on it too), a `CURRENT_AUTH: tokio::task_local!` holding `AuthContext` (also in `auth/mod.rs`), and `pub async fn bearer_auth(State(storage): State<Storage>, req: Request, next: Next) -> Result<Response, StatusCode>` — an Axum middleware (`axum::middleware::from_fn_with_state`) that validates the `Authorization: Bearer <token>` header against `mcp_tokens` and, on success, runs the rest of the request (including the nested `rmcp` Streamable HTTP service, wired in Task 20) inside `CURRENT_AUTH.scope(...)`.
- Consumes: `Storage::get_valid_mcp_token` (Task 9).

**How tool handlers see identity:** `rmcp`'s Streamable HTTP transport doesn't document a stable way to thread arbitrary per-request data from the surrounding Axum middleware stack into an individual `#[tool]` method — that gap is exactly what Tasks 17-18's `schwab_client_for_session()` needs to bridge. Rather than depend on an unconfirmed SDK extension point, this task establishes identity via a `tokio::task_local!`, which is a runtime guarantee independent of `rmcp`'s internals: everything awaited underneath `next.run(req).await` — including the nested MCP service handling that same HTTP request, and by extension any tool call it dispatches inline — executes on the same async task, so `CURRENT_AUTH.get()` inside a tool handler (Task 15) sees the value this middleware set. The one scenario where this breaks is if `rmcp` internally `tokio::spawn`s tool execution onto a *different* task (plausible for its long-running "tasks" feature, not expected for a plain synchronous tool call) — if Task 15's first end-to-end tool test can't read `CURRENT_AUTH` at all, that spawn is why, and the fallback is a session-ID-keyed `Arc<DashMap<String, AuthContext>>` shared between this middleware (keyed by the `Mcp-Session-Id` request header) and the tool layer, verified against whatever session-lifecycle hooks the installed `rmcp` version actually exposes.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-mcp/src/auth/middleware.rs`:
```rust
use crate::auth::{AuthContext, CURRENT_AUTH};
use crate::storage::Storage;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;

pub async fn bearer_auth(State(storage): State<Storage>, req: Request<Body>, next: Next) -> Result<Response, StatusCode> {
    let token = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_string();

    let mcp_token = storage
        .get_valid_mcp_token(&token)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let ctx = AuthContext { schwab_user_id: mcp_token.schwab_user_id };
    Ok(CURRENT_AUTH.scope(ctx, next.run(req)).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request as HttpRequest;
    use axum::middleware;
    use axum::routing::get;
    use axum::Router;
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use tower::ServiceExt;

    // Stands in for a `#[tool]` method: reads identity via the task-local, exactly
    // as Task 15's `schwab_client_for_session()` will, to prove the propagation works
    // through a `next.run(req)` boundary without relying on request extensions.
    async fn protected_handler() -> String {
        CURRENT_AUTH.with(|ctx| ctx.schwab_user_id.clone())
    }

    fn app(storage: Storage) -> Router {
        Router::new()
            .route("/mcp", get(protected_handler))
            .layer(middleware::from_fn_with_state(storage.clone(), bearer_auth))
            .with_state(storage)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn valid_token_reaches_handler_with_auth_context(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test")
            .await
            .unwrap();
        storage
            .insert_mcp_token(&crate::storage::McpToken {
                token: "valid-token".into(),
                client_id: "cid".into(),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: Utc::now() + Duration::days(1),
            })
            .await
            .unwrap();

        let response = app(storage)
            .oneshot(HttpRequest::builder().uri("/mcp").header("Authorization", "Bearer valid-token").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(bytes, "SCHWAB-USER-1".as_bytes());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn missing_header_is_rejected(pool: PgPool) {
        let response = app(Storage::from_pool(pool))
            .oneshot(HttpRequest::builder().uri("/mcp").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unknown_token_is_rejected(pool: PgPool) {
        let response = app(Storage::from_pool(pool))
            .oneshot(HttpRequest::builder().uri("/mcp").header("Authorization", "Bearer nope").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn expired_token_is_rejected(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        storage
            .insert_oauth_client("cid", "secret", &["https://example.com/cb".to_string()], "Test")
            .await
            .unwrap();
        storage
            .insert_mcp_token(&crate::storage::McpToken {
                token: "expired-token".into(),
                client_id: "cid".into(),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: Utc::now() - Duration::days(1),
            })
            .await
            .unwrap();

        let response = app(storage)
            .oneshot(HttpRequest::builder().uri("/mcp").header("Authorization", "Bearer expired-token").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib middleware`
Expected: FAIL to compile — `auth::middleware` isn't declared yet, and `AuthContext` doesn't exist in `auth/mod.rs` yet.

- [ ] **Step 3: Add `AuthContext`, the `CURRENT_AUTH` task-local, and register the module**

Edit `crates/schwab-mcp/src/auth/mod.rs`, add:
```rust
pub mod middleware;

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub schwab_user_id: String,
}

tokio::task_local! {
    pub static CURRENT_AUTH: AuthContext;
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib middleware`
Expected: PASS (4 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/auth/middleware.rs crates/schwab-mcp/src/auth/mod.rs
git commit -m "Add bearer-token auth middleware for /mcp"
```

---

## Task 15: `rmcp` server scaffold and first end-to-end tool (`get_quotes`)

**Files:**
- Create: `crates/schwab-mcp/src/server.rs` (replaces the empty file from Task 1)
- Create: `crates/schwab-mcp/src/tools/mod.rs` (replaces the empty file from Task 1)
- Create: `crates/schwab-mcp/src/tools/market.rs`
- Modify: `crates/schwab-mcp/src/lib.rs`
- Test: inline in `tools/market.rs`

**Interfaces:**
- Produces: `SchwabTools { .. }` (the `ServerHandler`), `SchwabTools::new(storage: Storage, schwab_config: SchwabAuthConfig) -> Self`, `SchwabTools::schwab_client_for_session(&self) -> Result<SchwabClient, McpError>`, `fn json_result(data: impl Serialize) -> Result<CallToolResult, McpError>`, `fn to_mcp_error(err: impl std::fmt::Display) -> McpError` (all in `server.rs`), and the first tool method `get_quotes` with its `GetQuotesToolParams { symbols: String, fields: Option<String>, indicative: Option<bool> }` (Deserialize + `schemars::JsonSchema` + Clone) in `tools/market.rs`.
- Consumes: `CURRENT_AUTH`/`AuthContext` (Task 14), `Storage::get_schwab_tokens`/`upsert_schwab_tokens` (Task 9), `schwab_api::token::refresh_token` (Task 3), `schwab_api::market::get_quotes` (Task 4), `SchwabAuthConfig` (Task 11).

Tool-facing param structs live in `tools/*.rs`, separate from `schwab-api`'s request-param structs — the former need `Deserialize`/`JsonSchema` (rmcp generates the tool's input JSON-Schema from them), the latter need `Serialize` (they get query/body-encoded). A handler constructs the `schwab-api` params struct directly from the tool params' fields; for `get_quotes` the fields happen to match 1:1, so this is a plain struct literal, not a trait impl.

**Router composition across files:** `#[tool_router]` only picks up `#[tool]` methods textually inside the *same* `impl` block it's attached to — it can't see methods in a different block or file. Since the 22 tools are split across `tools/market.rs` and `tools/trader.rs` for readability, each file gets its own single `impl SchwabTools { ... }` block carrying *all* of that file's tool methods, tagged `#[tool_router(router = market_tool_router)]` / `#[tool_router(router = trader_tool_router)]` respectively (the `router = ` argument names the generated associated function so the two don't collide). `SchwabTools::new` then combines them: `tool_router: Self::market_tool_router() + Self::trader_tool_router()`. Task 17 adds its 9 methods *into* this task's `market.rs` block rather than opening a second one; Task 18 does the same in `trader.rs`, and also updates `SchwabTools::new` once `trader_tool_router` exists (this task only wires `market_tool_router` alone, since `trader.rs` doesn't exist yet).

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-mcp/src/tools/market.rs`:
```rust
use crate::server::{json_result, to_mcp_error, SchwabTools};
use rmcp::handler::server::tool::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetQuotesToolParams {
    pub symbols: String,
    pub fields: Option<String>,
    pub indicative: Option<bool>,
}

#[tool_router(router = market_tool_router)]
impl SchwabTools {
    #[tool(description = "Real-time quotes for multiple symbols")]
    pub async fn get_quotes(&self, Parameters(p): Parameters<GetQuotesToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_quotes(
            &client,
            schwab_api::market::GetQuotesParams { symbols: p.symbols, fields: p.fields, indicative: p.indicative },
        )
        .await
        .map_err(to_mcp_error)?;
        json_result(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AuthContext, CURRENT_AUTH};
    use crate::storage::{SchwabTokenRow, Storage};
    use crate::auth::schwab::SchwabAuthConfig;
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quotes_returns_schwab_data_for_the_current_session(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/marketdata/v1/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {"quote": {}}})))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "valid-at".into(),
                refresh_token: "valid-rt".into(),
                expires_at: Utc::now() + Duration::minutes(20),
            })
            .await
            .unwrap();

        let tools = SchwabTools::new(
            storage,
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );

        let ctx = AuthContext { schwab_user_id: "SCHWAB-USER-1".into() };
        let params = Parameters(GetQuotesToolParams { symbols: "AAPL".into(), fields: None, indicative: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_quotes(params)).await.unwrap();

        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quotes_refreshes_a_token_expiring_soon(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "fresh-at", "refresh_token": "fresh-rt", "expires_in": 1800, "token_type": "Bearer"
            })))
            .mount(&schwab_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/marketdata/v1/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "stale-at".into(),
                refresh_token: "stale-rt".into(),
                expires_at: Utc::now() + Duration::minutes(2),
            })
            .await
            .unwrap();

        let tools = SchwabTools::new(
            storage.clone(),
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );

        let ctx = AuthContext { schwab_user_id: "SCHWAB-USER-1".into() };
        let params = Parameters(GetQuotesToolParams { symbols: "AAPL".into(), fields: None, indicative: None });
        CURRENT_AUTH.scope(ctx, tools.get_quotes(params)).await.unwrap();

        let updated = storage.get_schwab_tokens("SCHWAB-USER-1").await.unwrap().unwrap();
        assert_eq!(updated.access_token, "fresh-at");
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib market`
Expected: FAIL to compile — `server::SchwabTools`/`json_result`/`to_mcp_error` don't exist yet.

- [ ] **Step 3: Add the `rmcp`/`schemars` pieces and implement `server.rs`**

Create `crates/schwab-mcp/src/server.rs`:
```rust
use crate::auth::schwab::SchwabAuthConfig;
use crate::auth::CURRENT_AUTH;
use crate::storage::{SchwabTokenRow, Storage};
use rmcp::model::{CallToolResult, Content, ServerInfo};
use rmcp::{tool_handler, ErrorData as McpError, ServerHandler};
use schwab_api::SchwabClient;
use serde::Serialize;

#[derive(Clone)]
pub struct SchwabTools {
    storage: Storage,
    schwab_config: SchwabAuthConfig,
    http: reqwest::Client,
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
}

impl SchwabTools {
    pub fn new(storage: Storage, schwab_config: SchwabAuthConfig) -> Self {
        Self {
            storage,
            schwab_config,
            http: reqwest::Client::new(),
            // `#[tool_router(router = market_tool_router)]` lives on the impl block in
            // tools/market.rs, which actually carries the `#[tool]` methods — this block
            // only has `new`/`schwab_client_for_session`, so it stays unannotated. Task 18
            // adds `+ Self::trader_tool_router()` here once tools/trader.rs exists.
            tool_router: Self::market_tool_router(),
        }
    }

    /// Resolves the calling MCP session's Schwab identity (via the `CURRENT_AUTH`
    /// task-local set by the bearer-auth middleware, Task 14) to a ready-to-use
    /// `SchwabClient`, refreshing the stored access token first if it expires
    /// within 5 minutes.
    pub(crate) async fn schwab_client_for_session(&self) -> Result<SchwabClient, McpError> {
        let schwab_user_id = CURRENT_AUTH.with(|ctx| ctx.schwab_user_id.clone());
        let mut tokens = self
            .storage
            .get_schwab_tokens(&schwab_user_id)
            .await
            .map_err(to_mcp_error)?
            .ok_or_else(|| McpError::internal_error("no Schwab tokens for this session".to_string(), None))?;

        if tokens.expires_at - chrono::Utc::now() < chrono::Duration::minutes(5) {
            let refreshed = schwab_api::token::refresh_token(
                &self.http,
                &self.schwab_config.oauth_base_url,
                &self.schwab_config.client_id,
                &self.schwab_config.client_secret,
                &tokens.refresh_token,
            )
            .await
            .map_err(to_mcp_error)?;

            tokens = SchwabTokenRow {
                schwab_user_id: schwab_user_id.clone(),
                access_token: refreshed.access_token,
                refresh_token: refreshed.refresh_token,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(refreshed.expires_in),
            };
            self.storage.upsert_schwab_tokens(&tokens).await.map_err(to_mcp_error)?;
        }

        Ok(SchwabClient::new(self.schwab_config.api_base_url.clone(), tokens.access_token))
    }
}

#[tool_handler]
impl ServerHandler for SchwabTools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            instructions: Some(
                "Access Charles Schwab brokerage account data (quotes, accounts, orders, transactions) for the \
                 account connected to this session."
                    .to_string(),
            ),
            ..Default::default()
        }
    }
}

pub(crate) fn json_result(data: impl Serialize) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string(&data).map_err(to_mcp_error)?;
    Ok(CallToolResult::success(vec![Content::text(text)]))
}

pub(crate) fn to_mcp_error(err: impl std::fmt::Display) -> McpError {
    McpError::internal_error(err.to_string(), None)
}
```

Create `crates/schwab-mcp/src/tools/mod.rs`:
```rust
pub mod market;
```

Update `crates/schwab-mcp/src/lib.rs` — it already declares `pub mod server;` and `pub mod tools;` from Task 1; no change needed.

Edit `crates/schwab-mcp/Cargo.toml` — `rmcp` already has the `schemars` feature enabled (Task 1), and `schemars` is already a direct dependency (Task 1); no change needed there. `SchwabClient` from `schwab-api` needs to derive nothing extra for this to work since `server.rs` only constructs it via the existing `SchwabClient::new`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib market`
Expected: PASS (2 tests). If `CURRENT_AUTH.with(...)` panics instead ("task-local not set"), that means `rmcp` spawned the tool call onto a different task than the one `CURRENT_AUTH.scope` was established on inside this test — re-read the caveat in Task 14 and switch to the session-ID-keyed fallback described there before continuing to Tasks 17-18 (every remaining tool follows the exact same `schwab_client_for_session()` call, so this is the one place to catch it).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/server.rs crates/schwab-mcp/src/tools
git commit -m "Add rmcp server scaffold and first end-to-end tool (get_quotes)"
```

---

## Task 16: Account-identifier scrubbing

**Files:**
- Create: `crates/schwab-mcp/src/tools/scrub.rs`
- Modify: `crates/schwab-mcp/src/tools/mod.rs`

**Interfaces:**
- Produces: `mask_account_number(account_number: &str) -> String`, `build_account_display_map(accounts: &[schwab_api::trader::AccountNumberHash]) -> HashMap<String, String>`, `scrub_account_identifiers(value: &mut serde_json::Value, display_map: &HashMap<String, String>)`.
- Consumes: `schwab_api::trader::AccountNumberHash` (Task 6).

Replicates the original's privacy behavior: real Schwab account numbers are masked to `****1234` (all but the last 4 digits) before any tool result reaches the MCP client, regardless of where in the response JSON they appear.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-mcp/src/tools/scrub.rs`:
```rust
use schwab_api::trader::AccountNumberHash;
use serde_json::Value;
use std::collections::HashMap;

pub fn mask_account_number(account_number: &str) -> String {
    let len = account_number.chars().count();
    if len <= 4 {
        return "*".repeat(len);
    }
    let visible: String = account_number.chars().skip(len - 4).collect();
    format!("{}{}", "*".repeat(len - 4), visible)
}

pub fn build_account_display_map(accounts: &[AccountNumberHash]) -> HashMap<String, String> {
    accounts.iter().map(|a| (a.account_number.clone(), mask_account_number(&a.account_number))).collect()
}

pub fn scrub_account_identifiers(value: &mut Value, display_map: &HashMap<String, String>) {
    match value {
        Value::String(s) => {
            if let Some(masked) = display_map.get(s.as_str()) {
                *s = masked.clone();
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_account_identifiers(item, display_map);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                scrub_account_identifiers(v, display_map);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_all_but_last_four_digits() {
        assert_eq!(mask_account_number("12345678"), "****5678");
    }

    #[test]
    fn masks_short_numbers_entirely() {
        assert_eq!(mask_account_number("123"), "***");
    }

    #[test]
    fn build_display_map_keys_by_real_account_number() {
        let accounts = vec![AccountNumberHash { account_number: "12345678".into(), hash_value: "HASH1".into() }];
        let map = build_account_display_map(&accounts);
        assert_eq!(map.get("12345678"), Some(&"****5678".to_string()));
    }

    #[test]
    fn scrub_replaces_matching_strings_anywhere_in_the_tree() {
        let mut map = HashMap::new();
        map.insert("12345678".to_string(), "****5678".to_string());

        let mut value = json!({
            "securitiesAccount": {
                "accountNumber": "12345678",
                "positions": [{"instrument": {"symbol": "AAPL"}}]
            },
            "transferItems": [{"note": "transfer from 12345678"}]
        });
        scrub_account_identifiers(&mut value, &map);

        assert_eq!(value["securitiesAccount"]["accountNumber"], "****5678");
        assert_eq!(value["securitiesAccount"]["positions"][0]["instrument"]["symbol"], "AAPL");
        // Substring occurrences inside a larger string are intentionally left as-is —
        // only exact-match leaf values are scrubbed, matching how account numbers
        // actually appear in Schwab's structured JSON fields (never embedded in prose).
        assert_eq!(value["transferItems"][0]["note"], "transfer from 12345678");
    }

    #[test]
    fn scrub_leaves_non_matching_values_untouched() {
        let map = HashMap::new();
        let mut value = json!({"symbol": "AAPL", "count": 5});
        scrub_account_identifiers(&mut value, &map);
        assert_eq!(value["symbol"], "AAPL");
        assert_eq!(value["count"], 5);
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib scrub`
Expected: FAIL to compile — `tools::scrub` isn't declared in `tools/mod.rs` yet.

- [ ] **Step 3: Register the module**

Edit `crates/schwab-mcp/src/tools/mod.rs`:
```rust
pub mod market;
pub mod scrub;
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib scrub`
Expected: PASS (5 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/tools/scrub.rs crates/schwab-mcp/src/tools/mod.rs
git commit -m "Add account-identifier scrubbing"
```

---

## Task 17: Remaining market-data tools (9)

**Files:**
- Modify: `crates/schwab-mcp/src/tools/market.rs`

**Interfaces:**
- Produces 9 more tool methods on `SchwabTools` (all `pub async fn(&self, Parameters<P>) -> Result<CallToolResult, McpError>`), each with its own `*ToolParams` struct: `get_quote_by_symbol_id`/`GetQuoteBySymbolIdToolParams`, `search_instruments`/`SearchInstrumentsToolParams`, `get_instrument_by_cusip`/`GetInstrumentByCusipToolParams`, `get_market_hours`/`GetMarketHoursToolParams`, `get_market_hours_by_market_id`/`GetMarketHoursByMarketIdToolParams`, `get_movers`/`GetMoversToolParams`, `get_option_chain`/`GetOptionChainToolParams`, `get_option_expiration_chain`/`GetOptionExpirationChainToolParams`, `get_price_history`/`GetPriceHistoryToolParams`.
- Consumes: the corresponding `schwab_api::market::*` functions/params (Tasks 4-5), `schwab_client_for_session`/`json_result`/`to_mcp_error` (Task 15).

- [ ] **Step 1: Write the failing tests**

Append to the `mod tests` block in `crates/schwab-mcp/src/tools/market.rs` (add this helper once, then the 9 tests below it):
```rust
    async fn tools_with_valid_session(pool: PgPool, schwab_server: &MockServer) -> (SchwabTools, AuthContext) {
        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "valid-at".into(),
                refresh_token: "valid-rt".into(),
                expires_at: Utc::now() + Duration::minutes(20),
            })
            .await
            .unwrap();
        let tools = SchwabTools::new(
            storage,
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );
        (tools, AuthContext { schwab_user_id: "SCHWAB-USER-1".into() })
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quote_by_symbol_id_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/AAPL/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetQuoteBySymbolIdToolParams { symbol_id: "AAPL".into(), fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_quote_by_symbol_id(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_instruments_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/instruments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(SearchInstrumentsToolParams { symbol: "AAPL".into(), projection: "symbol-search".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.search_instruments(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_instrument_by_cusip_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/instruments/037833100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetInstrumentByCusipToolParams { cusip_id: "037833100".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_instrument_by_cusip(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_market_hours_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/markets"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMarketHoursToolParams { markets: "equity".into(), date: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_market_hours(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_market_hours_by_market_id_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/markets/equity"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMarketHoursByMarketIdToolParams { market_id: "equity".into(), date: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_market_hours_by_market_id(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_movers_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/movers/$SPX"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"screeners": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMoversToolParams { symbol_id: "$SPX".into(), sort: "up".into(), frequency: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_movers(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_option_chain_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/chains"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"symbol": "AAPL"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOptionChainToolParams {
            symbol: "AAPL".into(), contract_type: None, strike_count: None, include_underlying_quote: None,
            strategy: None, interval: None, strike: None, range: None, from_date: None, to_date: None,
            volatility: None, underlying_price: None, interest_rate: None, days_to_expiration: None,
            exp_month: None, option_type: None, entitlement: None,
        });
        let result = CURRENT_AUTH.scope(ctx, tools.get_option_chain(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_option_expiration_chain_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/expirationchain"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"expirationList": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOptionExpirationChainToolParams { symbol: "AAPL".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_option_expiration_chain(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_price_history_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/pricehistory"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"candles": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetPriceHistoryToolParams {
            symbol: "AAPL".into(), period_type: None, period: None, frequency_type: None, frequency: None,
            start_date: None, end_date: None, need_extended_hours_data: None, need_previous_close: None,
        });
        let result = CURRENT_AUTH.scope(ctx, tools.get_price_history(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib market`
Expected: FAIL to compile — none of the 9 tool params/methods exist yet.

- [ ] **Step 3: Implement the 9 tool params structs, and add the 9 methods to the existing `impl SchwabTools` block**

Insert the 9 param structs below into `crates/schwab-mcp/src/tools/market.rs`, above the `#[cfg(test)]` block, alongside the existing `GetQuotesToolParams`. Then insert the 9 tool *methods* **inside the existing `#[tool_router(router = market_tool_router)]` `impl SchwabTools { ... }` block from Task 15** — right after `get_quotes`'s closing `}`, before that block's own closing `}` — rather than opening a second `impl SchwabTools` block. `#[tool_router]` only sees `#[tool]` methods textually inside the one block it's attached to, so every market tool method has to live in that single block for `market_tool_router()` to register all 10 of them.

```rust
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetQuoteBySymbolIdToolParams {
    pub symbol_id: String,
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SearchInstrumentsToolParams {
    pub symbol: String,
    pub projection: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetInstrumentByCusipToolParams {
    pub cusip_id: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMarketHoursToolParams {
    pub markets: String,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMarketHoursByMarketIdToolParams {
    pub market_id: String,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMoversToolParams {
    pub symbol_id: String,
    pub sort: String,
    pub frequency: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOptionChainToolParams {
    pub symbol: String,
    pub contract_type: Option<String>,
    pub strike_count: Option<i32>,
    pub include_underlying_quote: Option<bool>,
    pub strategy: Option<String>,
    pub interval: Option<f64>,
    pub strike: Option<f64>,
    pub range: Option<String>,
    pub from_date: Option<String>,
    pub to_date: Option<String>,
    pub volatility: Option<f64>,
    pub underlying_price: Option<f64>,
    pub interest_rate: Option<f64>,
    pub days_to_expiration: Option<i32>,
    pub exp_month: Option<String>,
    pub option_type: Option<String>,
    pub entitlement: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOptionExpirationChainToolParams {
    pub symbol: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetPriceHistoryToolParams {
    pub symbol: String,
    pub period_type: Option<String>,
    pub period: Option<i32>,
    pub frequency_type: Option<String>,
    pub frequency: Option<i32>,
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
    pub need_extended_hours_data: Option<bool>,
    pub need_previous_close: Option<bool>,
}

// The methods below go inside Task 15's existing `impl SchwabTools` block in this
// file (the one tagged `#[tool_router(router = market_tool_router)]`), not a new block.
    #[tool(description = "Detailed quote for a single symbol")]
    pub async fn get_quote_by_symbol_id(&self, Parameters(p): Parameters<GetQuoteBySymbolIdToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_quote_by_symbol_id(&client, schwab_api::market::GetQuoteBySymbolIdParams { symbol_id: p.symbol_id, fields: p.fields })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Search securities by symbol with fundamental data or projections")]
    pub async fn search_instruments(&self, Parameters(p): Parameters<SearchInstrumentsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::search_instruments(&client, schwab_api::market::SearchInstrumentsParams { symbol: p.symbol, projection: p.projection })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Get instrument details by CUSIP")]
    pub async fn get_instrument_by_cusip(&self, Parameters(p): Parameters<GetInstrumentByCusipToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_instrument_by_cusip(&client, schwab_api::market::GetInstrumentByCusipParams { cusip_id: p.cusip_id })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Market operating hours across markets")]
    pub async fn get_market_hours(&self, Parameters(p): Parameters<GetMarketHoursToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_market_hours(&client, schwab_api::market::GetMarketHoursParams { markets: p.markets, date: p.date })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Market hours for one specific market")]
    pub async fn get_market_hours_by_market_id(&self, Parameters(p): Parameters<GetMarketHoursByMarketIdToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_market_hours_by_market_id(&client, schwab_api::market::GetMarketHoursByMarketIdParams { market_id: p.market_id, date: p.date })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Top movers for an index ($SPX, $COMPX, $DJI, etc.)")]
    pub async fn get_movers(&self, Parameters(p): Parameters<GetMoversToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_movers(&client, schwab_api::market::GetMoversParams { symbol_id: p.symbol_id, sort: p.sort, frequency: p.frequency })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Full options chain with Greeks")]
    pub async fn get_option_chain(&self, Parameters(p): Parameters<GetOptionChainToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_option_chain(&client, schwab_api::market::GetOptionChainParams {
            symbol: p.symbol, contract_type: p.contract_type, strike_count: p.strike_count,
            include_underlying_quote: p.include_underlying_quote, strategy: p.strategy, interval: p.interval,
            strike: p.strike, range: p.range, from_date: p.from_date, to_date: p.to_date, volatility: p.volatility,
            underlying_price: p.underlying_price, interest_rate: p.interest_rate, days_to_expiration: p.days_to_expiration,
            exp_month: p.exp_month, option_type: p.option_type, entitlement: p.entitlement,
        }).await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Option expiration dates for a symbol")]
    pub async fn get_option_expiration_chain(&self, Parameters(p): Parameters<GetOptionExpirationChainToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_option_expiration_chain(&client, schwab_api::market::GetOptionExpirationChainParams { symbol: p.symbol })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Historical price data with period/frequency parameters")]
    pub async fn get_price_history(&self, Parameters(p): Parameters<GetPriceHistoryToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_price_history(&client, schwab_api::market::GetPriceHistoryParams {
            symbol: p.symbol, period_type: p.period_type, period: p.period, frequency_type: p.frequency_type,
            frequency: p.frequency, start_date: p.start_date, end_date: p.end_date,
            need_extended_hours_data: p.need_extended_hours_data, need_previous_close: p.need_previous_close,
        }).await.map_err(to_mcp_error)?;
        json_result(data)
    }
    // (closing `}` for this method is the last of the 9 — the block's own closing
    // `}` is the one already at the end of Task 15's impl block; don't add another.)
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib market`
Expected: PASS (11 tests: the 2 from Task 15 plus these 9).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/tools/market.rs
git commit -m "Add remaining 9 market data tools"
```

---

## Task 18: All 12 trader/account tools, with account-identifier scrubbing applied

**Files:**
- Create: `crates/schwab-mcp/src/tools/trader.rs`
- Modify: `crates/schwab-mcp/src/tools/mod.rs`

**Interfaces:**
- Produces 12 tool methods on `SchwabTools`: `get_accounts`, `get_account_numbers`, `get_account`, `get_orders`, `get_orders_by_account_number`, `place_order`, `get_order`, `cancel_order`, `replace_order`, `get_transactions`, `get_transaction`, `get_user_preference`, each with a matching `*ToolParams` struct; plus `SchwabTools::account_display_map(&self, client: &SchwabClient) -> Result<HashMap<String, String>, McpError>`.
- Consumes: `schwab_api::trader::*` (Tasks 6-8), `tools::scrub::{build_account_display_map, scrub_account_identifiers}` (Task 16), `schwab_client_for_session`/`json_result`/`to_mcp_error` (Task 15).

9 of the 12 tools carry a real account number somewhere in their response and get scrubbed: `get_accounts`, `get_account_numbers` (yes, even the tool whose entire job is mapping real numbers to hashes — its `hashValue` field is left alone since that's the non-sensitive operational handle other tools' `account_number` parameter expects; only the real `accountNumber` value gets masked), `get_account`, `get_orders`, `get_orders_by_account_number`, `get_order`, `get_transactions`, `get_transaction`, `get_user_preference`. The 3 order-mutation tools (`place_order`, `cancel_order`, `replace_order`) return only an order ID/location or an acknowledgement — no account number in their response bodies — so they skip scrubbing. `place_order`/`replace_order` are marked experimental in their tool descriptions, matching the original.

- [ ] **Step 1: Write the failing tests**

Create `crates/schwab-mcp/src/tools/trader.rs`:
```rust
use crate::server::{json_result, to_mcp_error, SchwabTools};
use crate::tools::scrub::{build_account_display_map, scrub_account_identifiers};
use rmcp::handler::server::tool::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use schwab_api::SchwabClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// Untagged — `account_display_map` is a plain helper, not a `#[tool]`, so it doesn't
// need to live inside the `#[tool_router]`-annotated block below.
impl SchwabTools {
    pub(crate) async fn account_display_map(&self, client: &SchwabClient) -> Result<HashMap<String, String>, McpError> {
        let accounts = schwab_api::trader::get_account_numbers(client).await.map_err(to_mcp_error)?;
        Ok(build_account_display_map(&accounts))
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountsToolParams {
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountNumbersToolParams {}

// All 12 trader `#[tool]` methods must live in this one block (Step 8 adds the
// remaining 10 here too, not in a separate `impl SchwabTools`) — same reason as
// Task 17's market tools: `#[tool_router]` only sees what's textually inside it.
#[tool_router(router = trader_tool_router)]
impl SchwabTools {
    #[tool(description = "Get all accounts, with optional position fields")]
    pub async fn get_accounts(&self, Parameters(p): Parameters<GetAccountsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_accounts(&client, schwab_api::trader::GetAccountsParams { fields: p.fields })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get the account number to display-handle mapping")]
    pub async fn get_account_numbers(&self, Parameters(_p): Parameters<GetAccountNumbersToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let accounts = schwab_api::trader::get_account_numbers(&client).await.map_err(to_mcp_error)?;
        let map = build_account_display_map(&accounts);
        let mut data = serde_json::to_value(&accounts).map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::schwab::SchwabAuthConfig;
    use crate::auth::{AuthContext, CURRENT_AUTH};
    use crate::storage::{SchwabTokenRow, Storage};
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn tools_with_valid_session(pool: PgPool, schwab_server: &MockServer) -> (SchwabTools, AuthContext) {
        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "valid-at".into(),
                refresh_token: "valid-rt".into(),
                expires_at: Utc::now() + Duration::minutes(20),
            })
            .await
            .unwrap();
        let tools = SchwabTools::new(
            storage,
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );
        (tools, AuthContext { schwab_user_id: "SCHWAB-USER-1".into() })
    }

    fn mount_account_numbers(server: &MockServer) -> impl std::future::Future<Output = ()> + '_ {
        Mock::given(method("GET"))
            .and(path("/trader/v1/accounts/accountNumbers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"accountNumber": "12345678", "hashValue": "HASH123"}
            ])))
            .mount(server)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_accounts_scrubs_real_account_number(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET"))
            .and(path("/trader/v1/accounts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"securitiesAccount": {"accountNumber": "12345678", "type": "MARGIN"}}
            ])))
            .mount(&server)
            .await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;

        let params = Parameters(GetAccountsToolParams { fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_accounts(params)).await.unwrap();

        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
        assert!(!text.text.contains("12345678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_account_numbers_scrubs_real_number_but_keeps_hash(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;

        let params = Parameters(GetAccountNumbersToolParams {});
        let result = CURRENT_AUTH.scope(ctx, tools.get_account_numbers(params)).await.unwrap();

        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
        assert!(!text.text.contains("12345678"));
        assert!(text.text.contains("HASH123"));
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib trader`
Expected: FAIL to compile — `tools::trader` isn't declared in `tools/mod.rs` yet.

- [ ] **Step 3: Register the module**

Edit `crates/schwab-mcp/src/tools/mod.rs`:
```rust
pub mod market;
pub mod scrub;
pub mod trader;
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib trader`
Expected: PASS (2 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/tools/trader.rs crates/schwab-mcp/src/tools/mod.rs
git commit -m "Add get_accounts/get_account_numbers tools with scrubbing"
```

- [ ] **Step 6: Write the failing tests for the remaining 10 trader tools**

Append to the `mod tests` block in `crates/schwab-mcp/src/tools/trader.rs`:
```rust
    #[sqlx::test(migrations = "./migrations")]
    async fn get_account_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"securitiesAccount": {"accountNumber": "12345678"}})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetAccountToolParams { account_number: "HASH123".into(), fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_account(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_orders_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrdersToolParams { max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_orders(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_orders_by_account_number_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrdersByAccountNumberToolParams { account_number: "HASH123".into(), max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_orders_by_account_number(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn place_order_tool_returns_location(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/trader/v1/accounts/HASH123/orders"))
            .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/42"))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(PlaceOrderToolParams { account_number: "HASH123".into(), order: serde_json::json!({"orderType": "MARKET"}) });
        let result = CURRENT_AUTH.scope(ctx, tools.place_order(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("orders/42"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_order_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"orderId": 42, "accountNumber": "12345678"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrderToolParams { account_number: "HASH123".into(), order_id: 42 });
        let result = CURRENT_AUTH.scope(ctx, tools.get_order(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cancel_order_tool_acknowledges(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("DELETE")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(CancelOrderToolParams { account_number: "HASH123".into(), order_id: 42 });
        let result = CURRENT_AUTH.scope(ctx, tools.cancel_order(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn replace_order_tool_returns_location(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("PUT")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/43"))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(ReplaceOrderToolParams { account_number: "HASH123".into(), order_id: 42, order: serde_json::json!({"orderType": "LIMIT"}) });
        let result = CURRENT_AUTH.scope(ctx, tools.replace_order(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("orders/43"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_transactions_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/transactions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{"accountNumber": "12345678"}])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetTransactionsToolParams { account_number: "HASH123".into(), start_date: "2026-01-01T00:00:00Z".into(), end_date: "2026-02-01T00:00:00Z".into(), symbol: None, types: "TRADE".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_transactions(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_transaction_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/transactions/999"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"activityId": 999, "accountNumber": "12345678"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetTransactionToolParams { account_number: "HASH123".into(), transaction_id: 999 });
        let result = CURRENT_AUTH.scope(ctx, tools.get_transaction(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_user_preference_tool_scrubs_streamer_info(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/userPreference"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accounts": [{"accountNumber": "12345678"}], "streamerInfo": [], "offers": []
            })))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetUserPreferenceToolParams {});
        let result = CURRENT_AUTH.scope(ctx, tools.get_user_preference(params)).await.unwrap();
        let rmcp::model::Content::Text(text) = &result.content[0] else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }
```

- [ ] **Step 7: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib trader`
Expected: FAIL to compile — the remaining 10 tool params/methods don't exist yet.

- [ ] **Step 8: Implement the remaining 10 tool params structs, and add the methods to the existing `impl SchwabTools` block**

Insert the param structs and `OrderActionResult` below into `crates/schwab-mcp/src/tools/trader.rs`, above the `#[cfg(test)]` block. Then insert the 10 tool *methods* **inside the existing `#[tool_router(router = trader_tool_router)]` block from Step 3** — right after `get_account_numbers`'s closing `}`, before that block's own closing `}` — not a new `impl SchwabTools` block; same reasoning as Task 17.
```rust
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountToolParams {
    pub account_number: String,
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrdersToolParams {
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrdersByAccountNumberToolParams {
    pub account_number: String,
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct PlaceOrderToolParams {
    pub account_number: String,
    pub order: Value,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrderToolParams {
    pub account_number: String,
    pub order_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CancelOrderToolParams {
    pub account_number: String,
    pub order_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ReplaceOrderToolParams {
    pub account_number: String,
    pub order_id: i64,
    pub order: Value,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetTransactionsToolParams {
    pub account_number: String,
    pub start_date: String,
    pub end_date: String,
    pub symbol: Option<String>,
    pub types: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetTransactionToolParams {
    pub account_number: String,
    pub transaction_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetUserPreferenceToolParams {}

#[derive(Debug, Serialize)]
struct OrderActionResult {
    location: Option<String>,
}

// These 10 methods go inside the existing `#[tool_router(router = trader_tool_router)]`
// block from Step 3, not a new one.
    #[tool(description = "Get a single account by account number")]
    pub async fn get_account(&self, Parameters(p): Parameters<GetAccountToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_account(&client, schwab_api::trader::GetAccountParams { account_number: p.account_number, fields: p.fields })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get orders across all accounts with date filtering")]
    pub async fn get_orders(&self, Parameters(p): Parameters<GetOrdersToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_orders(&client, schwab_api::trader::GetOrdersParams {
            max_results: p.max_results, from_entered_time: p.from_entered_time, to_entered_time: p.to_entered_time, status: p.status,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get orders scoped to one account")]
    pub async fn get_orders_by_account_number(&self, Parameters(p): Parameters<GetOrdersByAccountNumberToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_orders_by_account_number(&client, schwab_api::trader::GetOrdersByAccountNumberParams {
            account_number: p.account_number, max_results: p.max_results, from_entered_time: p.from_entered_time, to_entered_time: p.to_entered_time, status: p.status,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Place a new order (experimental)")]
    pub async fn place_order(&self, Parameters(p): Parameters<PlaceOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let location = schwab_api::trader::place_order(&client, schwab_api::trader::PlaceOrderParams { account_number: p.account_number, order: p.order })
            .await.map_err(to_mcp_error)?;
        json_result(OrderActionResult { location })
    }

    #[tool(description = "Get an order by ID and account")]
    pub async fn get_order(&self, Parameters(p): Parameters<GetOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_order(&client, schwab_api::trader::GetOrderParams { account_number: p.account_number, order_id: p.order_id })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Cancel an order (experimental)")]
    pub async fn cancel_order(&self, Parameters(p): Parameters<CancelOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        schwab_api::trader::cancel_order(&client, schwab_api::trader::CancelOrderParams { account_number: p.account_number, order_id: p.order_id })
            .await.map_err(to_mcp_error)?;
        json_result(serde_json::json!({"cancelled": true}))
    }

    #[tool(description = "Modify an existing order (experimental)")]
    pub async fn replace_order(&self, Parameters(p): Parameters<ReplaceOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let location = schwab_api::trader::replace_order(&client, schwab_api::trader::ReplaceOrderParams { account_number: p.account_number, order_id: p.order_id, order: p.order })
            .await.map_err(to_mcp_error)?;
        json_result(OrderActionResult { location })
    }

    #[tool(description = "Get transaction history, filterable by date/symbol/type")]
    pub async fn get_transactions(&self, Parameters(p): Parameters<GetTransactionsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_transactions(&client, schwab_api::trader::GetTransactionsParams {
            account_number: p.account_number, start_date: p.start_date, end_date: p.end_date, symbol: p.symbol, types: p.types,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get a single transaction")]
    pub async fn get_transaction(&self, Parameters(p): Parameters<GetTransactionToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_transaction(&client, schwab_api::trader::GetTransactionParams { account_number: p.account_number, transaction_id: p.transaction_id })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get user preferences and streamer connection info")]
    pub async fn get_user_preference(&self, Parameters(_p): Parameters<GetUserPreferenceToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_user_preference(&client).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }
    // (this method's closing `}` is the last of the 10 — the block's own closing `}`
    // is already at the end of the Step 3 block; don't add another.)
```

- [ ] **Step 9: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib trader`
Expected: PASS (12 tests: the 2 from Step 5 plus these 10).

- [ ] **Step 10: Wire `trader_tool_router` into `SchwabTools::new` alongside `market_tool_router`**

Trader tools now exist and generate `Self::trader_tool_router()`, but `server.rs`'s `SchwabTools::new` (Task 15) still only combines `market_tool_router()` — without this step the server would compile fine but silently expose only the 10 market tools over MCP, never the 12 trader tools. Edit `crates/schwab-mcp/src/server.rs`:
```rust
            tool_router: Self::market_tool_router() + Self::trader_tool_router(),
```
replacing the `tool_router: Self::market_tool_router(),` line (and its now-stale comment) from Task 15.

- [ ] **Step 11: Run the entire crate's test suite**

Run: `cargo test -p schwab-mcp`
Expected: PASS. This is the first point all 22 tools exist, are individually tested, and are actually reachable through the combined `ToolRouter` — the server compiles as a complete `ServerHandler` with every tool registered via the two `#[tool_router]`-annotated blocks in `tools/market.rs` and `tools/trader.rs`.

- [ ] **Step 12: Commit**

```bash
git add crates/schwab-mcp/src/tools/trader.rs crates/schwab-mcp/src/server.rs
git commit -m "Add remaining 10 trader tools, completing all 22, and wire both tool routers"
```

---

## Task 19: Environment configuration

**Files:**
- Modify: `crates/schwab-mcp/src/config.rs`
- Modify: `crates/schwab-mcp/Cargo.toml`

**Interfaces:**
- Produces: `AppConfig { schwab_client_id: String, schwab_client_secret: String, schwab_redirect_uri: String, cookie_encryption_key: [u8; 32], database_url: String, bind_address: String, log_level: String, environment: String, schwab_oauth_base_url: String, schwab_api_base_url: String }`, `AppConfig::from_env() -> Result<Self, ConfigError>`, `AppConfig::from_map(vars: &HashMap<String, String>) -> Result<Self, ConfigError>`, `AppConfig::schwab_auth_config(&self) -> SchwabAuthConfig`, `ConfigError` enum.
- Consumes: `SchwabAuthConfig` (Task 11).

`from_env` delegates to `from_map` over a snapshot of `std::env::vars()` specifically so tests never touch real process environment variables (which are global, mutable, and shared across parallel test threads — a well-known source of flaky tests).

- [ ] **Step 1: Add the `hex` dependency**

Edit `crates/schwab-mcp/Cargo.toml`, under `[dependencies]`, add:
```toml
hex = "0.4"
```

- [ ] **Step 2: Write the failing tests**

Replace `crates/schwab-mcp/src/config.rs`:
```rust
use crate::auth::schwab::SchwabAuthConfig;
use std::collections::HashMap;
use std::env;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub schwab_client_id: String,
    pub schwab_client_secret: String,
    pub schwab_redirect_uri: String,
    pub cookie_encryption_key: [u8; 32],
    pub database_url: String,
    pub bind_address: String,
    pub log_level: String,
    pub environment: String,
    pub schwab_oauth_base_url: String,
    pub schwab_api_base_url: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("missing required env var: {0}")]
    Missing(String),
    #[error("invalid value for {0}: {1}")]
    Invalid(String, String),
}

const DEFAULT_SCHWAB_BASE_URL: &str = "https://api.schwabapi.com";

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let vars: HashMap<String, String> = env::vars().collect();
        Self::from_map(&vars)
    }

    pub fn from_map(vars: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let get = |k: &str| vars.get(k).cloned().ok_or_else(|| ConfigError::Missing(k.to_string()));

        let cookie_key_hex = get("COOKIE_ENCRYPTION_KEY")?;
        let cookie_key_bytes = hex::decode(&cookie_key_hex)
            .map_err(|_| ConfigError::Invalid("COOKIE_ENCRYPTION_KEY".into(), "must be valid hex".into()))?;
        let cookie_encryption_key: [u8; 32] = cookie_key_bytes
            .try_into()
            .map_err(|_| ConfigError::Invalid("COOKIE_ENCRYPTION_KEY".into(), "must decode to exactly 32 bytes (openssl rand -hex 32)".into()))?;

        Ok(Self {
            schwab_client_id: get("SCHWAB_CLIENT_ID")?,
            schwab_client_secret: get("SCHWAB_CLIENT_SECRET")?,
            schwab_redirect_uri: get("SCHWAB_REDIRECT_URI")?,
            cookie_encryption_key,
            database_url: get("DATABASE_URL")?,
            bind_address: vars.get("BIND_ADDRESS").cloned().unwrap_or_else(|| "0.0.0.0:8788".to_string()),
            log_level: vars.get("LOG_LEVEL").cloned().unwrap_or_else(|| "info".to_string()),
            environment: vars.get("ENVIRONMENT").cloned().unwrap_or_else(|| "production".to_string()),
            schwab_oauth_base_url: vars.get("SCHWAB_OAUTH_BASE_URL").cloned().unwrap_or_else(|| DEFAULT_SCHWAB_BASE_URL.to_string()),
            schwab_api_base_url: vars.get("SCHWAB_API_BASE_URL").cloned().unwrap_or_else(|| DEFAULT_SCHWAB_BASE_URL.to_string()),
        })
    }

    pub fn schwab_auth_config(&self) -> SchwabAuthConfig {
        SchwabAuthConfig {
            client_id: self.schwab_client_id.clone(),
            client_secret: self.schwab_client_secret.clone(),
            redirect_uri: self.schwab_redirect_uri.clone(),
            oauth_base_url: self.schwab_oauth_base_url.clone(),
            api_base_url: self.schwab_api_base_url.clone(),
            state_key: self.cookie_encryption_key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_vars() -> HashMap<String, String> {
        let mut vars = HashMap::new();
        vars.insert("SCHWAB_CLIENT_ID".to_string(), "cid".to_string());
        vars.insert("SCHWAB_CLIENT_SECRET".to_string(), "secret".to_string());
        vars.insert("SCHWAB_REDIRECT_URI".to_string(), "https://example.com/schwab/callback".to_string());
        vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "0".repeat(64));
        vars.insert("DATABASE_URL".to_string(), "postgres://localhost/schwab_mcp".to_string());
        vars
    }

    #[test]
    fn parses_all_required_fields() {
        let config = AppConfig::from_map(&valid_vars()).unwrap();
        assert_eq!(config.schwab_client_id, "cid");
        assert_eq!(config.cookie_encryption_key, [0u8; 32]);
    }

    #[test]
    fn defaults_optional_fields() {
        let config = AppConfig::from_map(&valid_vars()).unwrap();
        assert_eq!(config.bind_address, "0.0.0.0:8788");
        assert_eq!(config.log_level, "info");
        assert_eq!(config.environment, "production");
        assert_eq!(config.schwab_oauth_base_url, "https://api.schwabapi.com");
        assert_eq!(config.schwab_api_base_url, "https://api.schwabapi.com");
    }

    #[test]
    fn schwab_base_urls_can_be_overridden_for_sandbox_or_tests() {
        let mut vars = valid_vars();
        vars.insert("SCHWAB_OAUTH_BASE_URL".to_string(), "http://localhost:1234".to_string());
        vars.insert("SCHWAB_API_BASE_URL".to_string(), "http://localhost:1234".to_string());
        let config = AppConfig::from_map(&vars).unwrap();
        assert_eq!(config.schwab_oauth_base_url, "http://localhost:1234");
        assert_eq!(config.schwab_api_base_url, "http://localhost:1234");
    }

    #[test]
    fn optional_fields_can_be_overridden() {
        let mut vars = valid_vars();
        vars.insert("BIND_ADDRESS".to_string(), "127.0.0.1:9000".to_string());
        vars.insert("LOG_LEVEL".to_string(), "debug".to_string());
        let config = AppConfig::from_map(&vars).unwrap();
        assert_eq!(config.bind_address, "127.0.0.1:9000");
        assert_eq!(config.log_level, "debug");
    }

    #[test]
    fn missing_required_field_errors() {
        let mut vars = valid_vars();
        vars.remove("SCHWAB_CLIENT_ID");
        let err = AppConfig::from_map(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::Missing(field) if field == "SCHWAB_CLIENT_ID"));
    }

    #[test]
    fn wrong_length_cookie_key_errors() {
        let mut vars = valid_vars();
        vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "ab".to_string());
        let err = AppConfig::from_map(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(field, _) if field == "COOKIE_ENCRYPTION_KEY"));
    }

    #[test]
    fn non_hex_cookie_key_errors() {
        let mut vars = valid_vars();
        vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "not-hex-at-all-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".to_string());
        assert!(AppConfig::from_map(&vars).is_err());
    }
}
```

- [ ] **Step 3: Run tests to verify they fail, then pass**

Run: `cargo test -p schwab-mcp --lib config`
Expected: since `config.rs` was empty before this step (from Task 1), this is a straight implement-then-test cycle rather than a red/green one — run once everything above is in place. Expected: PASS (8 tests).

- [ ] **Step 4: Commit**

```bash
git add crates/schwab-mcp/src/config.rs crates/schwab-mcp/Cargo.toml
git commit -m "Add environment configuration loading and validation"
```

---

## Task 20: Wire the full application (`build_router`, `main.rs`)

**Files:**
- Modify: `crates/schwab-mcp/src/storage.rs`
- Modify: `crates/schwab-mcp/src/lib.rs`
- Modify: `crates/schwab-mcp/src/main.rs`
- Test: `crates/schwab-mcp/tests/app_wiring.rs`

**Interfaces:**
- Produces: `Storage::migrate(&self) -> Result<(), sqlx::migrate::MigrateError>`, `pub async fn build_router(config: &AppConfig) -> anyhow::Result<axum::Router>` (in `lib.rs`).
- Consumes: everything from Tasks 9-19.

- [ ] **Step 1: Write the failing test**

Create `crates/schwab-mcp/tests/app_wiring.rs`:
```rust
use schwab_mcp::config::AppConfig;
use std::collections::HashMap;

fn config_vars(database_url: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    vars.insert("SCHWAB_CLIENT_ID".to_string(), "cid".to_string());
    vars.insert("SCHWAB_CLIENT_SECRET".to_string(), "secret".to_string());
    vars.insert("SCHWAB_REDIRECT_URI".to_string(), "https://example.com/schwab/callback".to_string());
    vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "0".repeat(64));
    vars.insert("DATABASE_URL".to_string(), database_url.to_string());
    vars
}

#[tokio::test]
async fn build_router_runs_migrations_and_serves_oauth_register() {
    let database_url = std::env::var("DATABASE_URL").expect("set DATABASE_URL to a running Postgres instance for this test");
    let config = AppConfig::from_map(&config_vars(&database_url)).unwrap();

    let router = schwab_mcp::build_router(&config).await.unwrap();

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let body = serde_json::json!({"redirect_uris": ["https://claude.example.com/cb"], "client_name": "Test"});
    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/oauth/register")
                .header("Content-Type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --test app_wiring`
Expected: FAIL to compile — `build_router` and `Storage::migrate` don't exist yet.

- [ ] **Step 3: Add `Storage::migrate`**

Edit `crates/schwab-mcp/src/storage.rs`, add to the `impl Storage` block:
```rust
    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        sqlx::migrate!("./migrations").run(&self.pool).await
    }
```

- [ ] **Step 4: Implement `build_router` in `lib.rs`**

Replace `crates/schwab-mcp/src/lib.rs`:
```rust
pub mod auth;
pub mod config;
pub mod server;
pub mod storage;
pub mod tools;

use auth::middleware::bearer_auth;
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
    let app_state = AppState { storage: storage.clone(), schwab_config: schwab_config.clone() };
    let oauth_routes = provider_router(app_state);

    let mcp_storage = storage.clone();
    let mcp_schwab_config = schwab_config.clone();
    let mcp_service = StreamableHttpService::new(
        move || Ok(SchwabTools::new(mcp_storage.clone(), mcp_schwab_config.clone())),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );
    let mcp_router = axum::Router::new()
        .nest_service("/mcp", mcp_service)
        .layer(axum::middleware::from_fn_with_state(storage, bearer_auth));

    Ok(oauth_routes.merge(mcp_router))
}
```

- [ ] **Step 5: Implement `main.rs`**

Replace `crates/schwab-mcp/src/main.rs`:
```rust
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
```

(Task 21 replaces the bare `tracing_subscriber::fmt().init()` line with the redaction-aware setup.)

- [ ] **Step 6: Run tests to verify they pass**

Run: `DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test -p schwab-mcp --test app_wiring`
Expected: PASS (1 test). Note this test runs real migrations against whatever database `DATABASE_URL` points at (not an ephemeral `sqlx::test` database, since `build_router` calls `Storage::connect`/`migrate` directly) — safe against the same scratch Postgres instance from Task 9's prerequisite, since migrations are idempotent (`CREATE TABLE` without `IF NOT EXISTS` will fail on a second run against the *same* database only if it already has these tables from manual `sqlx migrate run` in Task 9; if that's a problem locally, point this test's `DATABASE_URL` at a dedicated `schwab_mcp_dev` database instead of `postgres`).

- [ ] **Step 7: Run the full workspace test suite**

Run: `cargo test --workspace`
Expected: PASS — every test from Tasks 2-20.

- [ ] **Step 8: Commit**

```bash
git add crates/schwab-mcp/src/storage.rs crates/schwab-mcp/src/lib.rs crates/schwab-mcp/src/main.rs crates/schwab-mcp/tests/app_wiring.rs
git commit -m "Wire the full application: storage, OAuth routes, and MCP endpoint"
```

---

## Task 21: Log redaction

**Files:**
- Create: `crates/schwab-mcp/src/log_redaction.rs`
- Modify: `crates/schwab-mcp/src/lib.rs`
- Modify: `crates/schwab-mcp/src/main.rs`
- Modify: `crates/schwab-mcp/Cargo.toml`

**Interfaces:**
- Produces: `pub fn redact_line(line: &str) -> String` (pure, independently testable — this is the real logic), `pub fn init_tracing(log_level: &str)` (wires `redact_line` into a `tracing_subscriber::fmt` writer and installs it as the global subscriber).
- Consumes: nothing outside this crate.

Rather than a custom `tracing_subscriber::Layer`/`Visit` implementation (a notoriously fiddly trait surface to hand-write correctly without a compiler in the loop), this wraps the *output* of the standard `fmt` layer: `tracing_subscriber::fmt`'s default format renders fields as `field_name=value` (quoted for strings), so a regex over that rendered line, matching known-sensitive field names, redacts their values regardless of which log statement produced them — a single mechanism covers every current and future call site, rather than requiring every log call to remember to wrap its secrets.

- [ ] **Step 1: Add the `regex` dependency**

Edit `crates/schwab-mcp/Cargo.toml`, under `[dependencies]`, add:
```toml
regex = "1"
```

- [ ] **Step 2: Write the failing tests**

Create `crates/schwab-mcp/src/log_redaction.rs`:
```rust
use regex::Regex;
use std::sync::LazyLock;

static SENSITIVE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(access_token|refresh_token|client_secret|code_verifier|cookie_encryption_key|authorization)=("(?:[^"\\]|\\.)*"|\S+)"#)
        .expect("valid regex")
});

pub fn redact_line(line: &str) -> String {
    SENSITIVE_PATTERN.replace_all(line, "$1=[REDACTED]").to_string()
}

pub fn init_tracing(log_level: &str) {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(log_level))
        .map_writer(|_| RedactingMakeWriter)
        .init();
}

struct RedactingMakeWriter;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for RedactingMakeWriter {
    type Writer = RedactingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter
    }
}

struct RedactingWriter;

impl std::io::Write for RedactingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        print!("{}", redact_line(&text));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        use std::io::Write as _;
        std::io::stdout().flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_access_token_field() {
        let line = r#"level=INFO msg="refreshed" access_token="at-abc123" other=1"#;
        let redacted = redact_line(line);
        assert!(redacted.contains("access_token=[REDACTED]"));
        assert!(!redacted.contains("at-abc123"));
        assert!(redacted.contains("other=1"));
    }

    #[test]
    fn redacts_multiple_secrets_in_one_line() {
        let line = r#"access_token="at1" refresh_token="rt1" client_secret="cs1""#;
        let redacted = redact_line(line);
        assert!(!redacted.contains("at1"));
        assert!(!redacted.contains("rt1"));
        assert!(!redacted.contains("cs1"));
        assert_eq!(redacted.matches("[REDACTED]").count(), 3);
    }

    #[test]
    fn redaction_is_case_insensitive_on_field_name() {
        let line = r#"Access_Token="secret-value""#;
        assert!(!redact_line(line).contains("secret-value"));
    }

    #[test]
    fn leaves_non_sensitive_fields_untouched() {
        let line = r#"symbol="AAPL" quantity=10 account_hash="HASH123""#;
        assert_eq!(redact_line(line), line);
    }

    #[test]
    fn redacts_unquoted_values_too() {
        let line = "client_secret=cs-unquoted-123 next=field";
        let redacted = redact_line(line);
        assert!(!redacted.contains("cs-unquoted-123"));
        assert!(redacted.contains("next=field"));
    }
}
```

- [ ] **Step 3: Run tests to verify they fail, then pass**

Run: `cargo test -p schwab-mcp --lib log_redaction`
Expected: since this file didn't exist before this task, this is implement-then-test rather than red/green — run once everything above is in place. Expected: PASS (5 tests). If `map_writer`/`MakeWriter` signatures differ from the installed `tracing-subscriber` version, check `cargo doc -p tracing-subscriber --open` — the `redact_line` function itself (the part these tests actually cover) doesn't depend on that API surface at all and needs no changes either way.

- [ ] **Step 4: Register the module and wire it into `main.rs`**

Add `pub mod log_redaction;` to `crates/schwab-mcp/src/lib.rs`.

Edit `crates/schwab-mcp/src/main.rs`, replace the `tracing_subscriber::fmt().init();` line:
```rust
schwab_mcp::log_redaction::init_tracing(&AppConfig::from_env().map(|c| c.log_level).unwrap_or_else(|_| "info".to_string()));
```

Actually, simpler — `main` already calls `AppConfig::from_env()` right after; reorder so the config is loaded once and its `log_level` feeds tracing setup:
```rust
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
```

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/src/log_redaction.rs crates/schwab-mcp/src/lib.rs crates/schwab-mcp/src/main.rs crates/schwab-mcp/Cargo.toml
git commit -m "Add log redaction for tokens and secrets"
```

---

## Task 22: Structured OAuth error responses

**Files:**
- Modify: `crates/schwab-mcp/src/auth/mod.rs`
- Modify: `crates/schwab-mcp/src/auth/provider.rs`

**Interfaces:**
- Produces: `AuthError::InvalidRequest(String)` (new variant), `OAuthErrorBody { error: String, error_description: String }` (Serialize), `impl IntoResponse for AuthError` — mapping each variant to an RFC 6749 `{"error": "...", "error_description": "..."}` body with the matching status code (`invalid_request`/`invalid_client`/`invalid_grant` → 400 or 401, `server_error` → 500/502).
- Consumes: `AuthError` (Task 10), the `authorize`/`schwab_callback`/`token` handlers (Task 13).

Before this task, `provider.rs`'s handlers collapse every failure to a bare `StatusCode`, discarding the reason. This retrofits them to return `Result<_, AuthError>`, so a rejected token exchange tells the MCP client *why* (`"invalid_grant"`, `"PKCE verification failed"`) instead of just `400`, matching the original's `errorMapping.ts` intent of preserving diagnosable detail instead of a bare status code.

- [ ] **Step 1: Write the failing tests**

Append to the `mod tests` block in `crates/schwab-mcp/src/auth/provider.rs`:
```rust
    #[sqlx::test(migrations = "./migrations")]
    async fn token_error_body_reports_invalid_grant_for_wrong_verifier(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        storage
            .insert_oauth_code(&crate::storage::OAuthCode {
                code: "code1".into(),
                client_id: client_id.clone(),
                redirect_uri: "https://claude.example.com/cb".into(),
                code_challenge: code_challenge_s256("correct-verifier"),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            })
            .await
            .unwrap();
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let token_body = format!(
            "grant_type=authorization_code&code=code1&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier=wrong-verifier"
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_grant");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_error_body_reports_invalid_client_for_unknown_client(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x&code_challenge_method=S256";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_client");
    }
```

Note this changes `authorize_rejects_unknown_client`'s expected status from `StatusCode::BAD_REQUEST` (Task 13) to `StatusCode::UNAUTHORIZED` here, since an unregistered `client_id` is properly an `invalid_client` (401) condition, not a malformed-request (400) one — update that earlier assertion in Task 13's test to `StatusCode::UNAUTHORIZED` too, so the two tests agree.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: FAIL — `AuthError::InvalidRequest`/`OAuthErrorBody`/`IntoResponse for AuthError` don't exist yet, and the status codes returned today don't match the corrected expectations.

- [ ] **Step 3: Add `InvalidRequest`, `OAuthErrorBody`, and `IntoResponse for AuthError`**

Edit `crates/schwab-mcp/src/auth/mod.rs`:
```rust
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

pub mod middleware;
pub mod pkce;
pub mod provider;
pub mod schwab;
pub mod state;
pub mod util;

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub schwab_user_id: String,
}

tokio::task_local! {
    pub static CURRENT_AUTH: AuthContext;
}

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
    #[error("PKCE verification failed")]
    InvalidPkce,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

#[derive(Debug, Serialize)]
pub struct OAuthErrorBody {
    pub error: String,
    pub error_description: String,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (status, error) = match &self {
            AuthError::InvalidRequest(_) | AuthError::InvalidState => (StatusCode::BAD_REQUEST, "invalid_request"),
            AuthError::InvalidClient => (StatusCode::UNAUTHORIZED, "invalid_client"),
            AuthError::InvalidCode | AuthError::InvalidPkce => (StatusCode::BAD_REQUEST, "invalid_grant"),
            AuthError::Storage(_) => (StatusCode::INTERNAL_SERVER_ERROR, "server_error"),
            AuthError::Schwab(_) => (StatusCode::BAD_GATEWAY, "server_error"),
        };
        (status, Json(OAuthErrorBody { error: error.to_string(), error_description: self.to_string() })).into_response()
    }
}
```

- [ ] **Step 4: Retrofit the `authorize` and `token` handlers to return `Result<_, AuthError>`**

In `crates/schwab-mcp/src/auth/provider.rs`, replace the `authorize` function:
```rust
async fn authorize(State(state): State<AppState>, Query(q): Query<AuthorizeQuery>) -> Result<impl IntoResponse, AuthError> {
    if q.response_type != "code" {
        return Err(AuthError::InvalidRequest("response_type must be \"code\"".to_string()));
    }
    if q.code_challenge_method != "S256" {
        return Err(AuthError::InvalidRequest("code_challenge_method must be \"S256\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&q.client_id).await?.ok_or(AuthError::InvalidClient)?;
    if !client.redirect_uris.contains(&q.redirect_uri) {
        return Err(AuthError::InvalidClient);
    }

    let oauth_state = OAuthState {
        client_id: q.client_id,
        redirect_uri: q.redirect_uri,
        code_challenge: q.code_challenge,
        mcp_client_state: q.state,
    };
    let encoded = encode_state(&state.schwab_config.state_key, &oauth_state)?;
    let url = build_schwab_authorize_url(&state.schwab_config, &encoded);
    Ok(Redirect::to(&url))
}
```

Replace the `schwab_callback` function:
```rust
async fn schwab_callback(State(state): State<AppState>, Query(q): Query<CallbackQuery>) -> Result<impl IntoResponse, AuthError> {
    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&state.schwab_config, &state.storage, &http, &q.code, &q.state).await?;

    let mut redirect_url = url::Url::parse(&result.redirect_uri).map_err(|e| AuthError::InvalidRequest(e.to_string()))?;
    redirect_url.query_pairs_mut().append_pair("code", &result.oauth_code);
    if let Some(mcp_state) = &result.mcp_client_state {
        redirect_url.query_pairs_mut().append_pair("state", mcp_state);
    }
    Ok(Redirect::to(redirect_url.as_str()))
}
```

Replace the `token` function:
```rust
async fn token(State(state): State<AppState>, Form(req): Form<TokenRequest>) -> Result<Json<TokenResponse>, AuthError> {
    if req.grant_type != "authorization_code" {
        return Err(AuthError::InvalidRequest("grant_type must be \"authorization_code\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&req.client_id).await?.ok_or(AuthError::InvalidClient)?;
    if client.client_secret != req.client_secret {
        return Err(AuthError::InvalidClient);
    }

    let code = state.storage.take_oauth_code(&req.code).await?.ok_or(AuthError::InvalidCode)?;
    if code.client_id != req.client_id || code.redirect_uri != req.redirect_uri {
        return Err(AuthError::InvalidCode);
    }
    if !verify_pkce(&req.code_verifier, &code.code_challenge) {
        return Err(AuthError::InvalidPkce);
    }

    let token_value = generate_random_token(32);
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(MCP_TOKEN_LIFETIME_SECS);
    state
        .storage
        .insert_mcp_token(&crate::storage::McpToken {
            token: token_value.clone(),
            client_id: req.client_id,
            schwab_user_id: code.schwab_user_id,
            expires_at,
        })
        .await?;

    Ok(Json(TokenResponse { access_token: token_value, token_type: "Bearer".to_string(), expires_in: MCP_TOKEN_LIFETIME_SECS }))
}
```

Add `use crate::auth::AuthError;` to the top of `provider.rs` alongside the other `crate::auth::*` imports.

- [ ] **Step 5: Fix the status-code expectation in Task 13's `authorize_rejects_unknown_client` test**

In `crates/schwab-mcp/src/auth/provider.rs`, find that test (from Task 13) and change:
```rust
assert_eq!(response.status(), StatusCode::BAD_REQUEST);
```
to:
```rust
assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
```

- [ ] **Step 6: Run tests to verify they pass**

Run: `cargo test -p schwab-mcp --lib provider`
Expected: PASS (8 tests: the 6 from Task 13 plus these 2, with Step 5's fix applied).

- [ ] **Step 7: Run the full workspace test suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 8: Commit**

```bash
git add crates/schwab-mcp/src/auth/mod.rs crates/schwab-mcp/src/auth/provider.rs
git commit -m "Return structured OAuth error bodies instead of bare status codes"
```

---

## Task 23: End-to-end integration test

**Files:**
- Create: `crates/schwab-mcp/tests/end_to_end.rs`
- Modify: `crates/schwab-mcp/Cargo.toml`

**Interfaces:**
- Produces: no new production code — this closes the loop by driving the full stack (`build_router`, real Postgres, a mocked Schwab backend) through the entire auth flow and one real MCP tool call over a live HTTP connection, using `rmcp`'s own Streamable HTTP client.
- Consumes: everything from Tasks 1-22.

- [ ] **Step 1: Add `rmcp`'s client feature and a couple of client-side dev-dependencies**

Edit `crates/schwab-mcp/Cargo.toml`: change the `rmcp` line under `[dependencies]` to also enable the client transport (needed only by this test, but Cargo features are additive per-crate, not per-target, so it's a normal dependency edit, not a dev-dependency one):
```toml
rmcp = { version = "0", features = ["server", "client", "schemars", "transport-streamable-http-server", "transport-streamable-http-client"] }
```

- [ ] **Step 2: Write the test**

Create `crates/schwab-mcp/tests/end_to_end.rs`:
```rust
use schwab_mcp::config::AppConfig;
use std::collections::HashMap;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config_vars(database_url: &str, schwab_base: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    vars.insert("SCHWAB_CLIENT_ID".to_string(), "schwab-cid".to_string());
    vars.insert("SCHWAB_CLIENT_SECRET".to_string(), "schwab-secret".to_string());
    vars.insert("SCHWAB_REDIRECT_URI".to_string(), "http://127.0.0.1:0/schwab/callback".to_string());
    vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "1".repeat(64));
    vars.insert("DATABASE_URL".to_string(), database_url.to_string());
    vars.insert("SCHWAB_OAUTH_BASE_URL".to_string(), schwab_base.to_string());
    vars.insert("SCHWAB_API_BASE_URL".to_string(), schwab_base.to_string());
    vars
}

#[tokio::test]
async fn full_stack_oauth_then_tool_call() {
    let database_url = std::env::var("DATABASE_URL").expect("set DATABASE_URL to a running Postgres instance for this test");

    let schwab_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&schwab_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "accounts": [], "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}], "offers": []
        })))
        .mount(&schwab_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {"quote": {"lastPrice": 150}}})))
        .mount(&schwab_server)
        .await;

    let config = AppConfig::from_map(&config_vars(&database_url, &schwab_server.uri())).unwrap();
    let router = schwab_mcp::build_router(&config).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let our_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let our_base = format!("http://{our_addr}");

    let http = reqwest::Client::new();

    // 1. Dynamic client registration.
    let register: serde_json::Value = http
        .post(format!("{our_base}/oauth/register"))
        .json(&serde_json::json!({"redirect_uris": ["http://127.0.0.1:0/mcp-client-cb"], "client_name": "Integration Test Client"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let client_id = register["client_id"].as_str().unwrap();
    let client_secret = register["client_secret"].as_str().unwrap();

    // 2. Kick off /oauth/authorize, capture the `state` it embeds in the redirect to Schwab
    //    (we don't follow that redirect — Schwab's own login/consent page is out of scope here).
    let verifier = "integration-test-verifier-value-long-enough";
    use base64::Engine;
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let authorize_resp = http
        .get(format!(
            "{our_base}/oauth/authorize?client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A0%2Fmcp-client-cb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=csrf-1"
        ))
        .send()
        .await
        .unwrap();
    let schwab_redirect = authorize_resp.headers().get("location").unwrap().to_str().unwrap().to_string();
    let encoded_state = url::Url::parse(&schwab_redirect).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();

    // 3. Simulate Schwab's redirect back to our /schwab/callback.
    let callback_resp = http
        .get(format!("{our_base}/schwab/callback?code=schwab-auth-code&state={encoded_state}"))
        .send()
        .await
        .unwrap();
    let final_redirect = callback_resp.headers().get("location").unwrap().to_str().unwrap().to_string();
    let oauth_code = url::Url::parse(&final_redirect).unwrap().query_pairs().find(|(k, _)| k == "code").unwrap().1.to_string();

    // 4. Exchange the code for an MCP bearer token.
    let token_resp: serde_json::Value = http
        .post(format!("{our_base}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &oauth_code),
            ("redirect_uri", "http://127.0.0.1:0/mcp-client-cb"),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bearer_token = token_resp["access_token"].as_str().unwrap().to_string();

    // 5. Connect an actual MCP Streamable HTTP client using that bearer token and call a tool.
    use rmcp::model::CallToolRequestParam;
    use rmcp::transport::StreamableHttpClientTransport;
    use rmcp::ServiceExt;

    let transport = StreamableHttpClientTransport::with_client(
        reqwest::Client::builder()
            .default_headers({
                let mut headers = reqwest::header::HeaderMap::new();
                headers.insert("Authorization", format!("Bearer {bearer_token}").parse().unwrap());
                headers
            })
            .build()
            .unwrap(),
        format!("{our_base}/mcp"),
    );
    let client = ().serve(transport).await.unwrap();

    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "get_quotes"));

    let result = client
        .call_tool(CallToolRequestParam {
            name: "get_quotes".into(),
            arguments: Some(serde_json::json!({"symbols": "AAPL"}).as_object().unwrap().clone()),
        })
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(false));

    client.cancel().await.unwrap();
}
```

This is the one test in the plan most likely to need hands-on adjustment against the installed `rmcp` version — the exact client construction API (`StreamableHttpClientTransport::with_client`, `().serve(transport)`, `list_all_tools`/`call_tool` signatures) reflects the researched examples (`examples/clients/src/streamable_http.rs`) but wasn't verified against a compiler. If it doesn't compile as written, check `cargo doc -p rmcp --open` for the client module's actual API and adjust step 5 only — steps 1-4 (the OAuth dance over plain `reqwest`) don't depend on `rmcp` at all and should need no changes.

- [ ] **Step 3: Run the test**

Run: `DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test -p schwab-mcp --test end_to_end`
Expected: PASS (1 test) — dynamic client registration, the full dual-OAuth handshake, and a real `get_quotes` tool call all succeed end-to-end over a live HTTP connection.

- [ ] **Step 4: Run the entire workspace test suite one final time**

Run: `cargo test --workspace`
Expected: PASS — every test across both crates, from Task 2 through Task 23.

- [ ] **Step 5: Commit**

```bash
git add crates/schwab-mcp/tests/end_to_end.rs crates/schwab-mcp/Cargo.toml
git commit -m "Add end-to-end integration test covering full OAuth flow and a live tool call"
```
