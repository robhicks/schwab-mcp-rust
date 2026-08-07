# schwab-mcp Rust Port — Design

Date: 2026-08-07

## Summary

Port [sudowealth/schwab-mcp](https://github.com/sudowealth/schwab-mcp) — a TypeScript MCP server exposing the Charles Schwab brokerage API as MCP tools — to Rust, using the official [modelcontextprotocol/rust-sdk](https://github.com/modelcontextprotocol/rust-sdk) (`rmcp` crate) to the maximum extent possible.

The original is built entirely around Cloudflare Workers (Durable Objects for session state, KV for OAuth token storage, legacy SSE transport). None of that has a direct equivalent in a platform-agnostic Rust SDK, so this port targets a standalone server instead of trying to replicate the Workers deployment model. This is a straight port; behavioral changes are explicitly deferred to follow-up work.

## Goals

- Preserve all 22 MCP tools (10 market-data, 12 trading/account) with equivalent behavior, including the account-identifier scrubbing privacy feature.
- Preserve the dual OAuth architecture: the server acts as an OAuth *provider* to MCP clients and an OAuth *client* to Schwab.
- Run as a standalone Rust binary (no Cloudflare dependency), using rust-sdk's Streamable HTTP transport.
- Use PostgreSQL for everything the original stored in Cloudflare KV/Durable Objects (OAuth client registrations, issued tokens, Schwab tokens, sessions).
- Add real automated test coverage (the original has none).

## Non-goals (deferred)

- MCP resources/prompts (the original exposes none).
- Any transport besides Streamable HTTP (no stdio, no legacy SSE).
- Cloudflare/WASM deployment (`workers-rs`) — standalone only.
- Multi-region/HA, horizontal scaling concerns.
- Any behavioral changes beyond the original's feature set — those come after this port lands.

## Architecture Overview

One Tokio binary, Axum HTTP server, exposing:

- `/mcp` — Streamable HTTP MCP endpoint (rust-sdk's `StreamableHttpService`), protected by bearer tokens issued by the MCP-client-facing OAuth provider.
- `/oauth/authorize`, `/oauth/token`, `/oauth/register`, `/.well-known/oauth-authorization-server` — the MCP-client-facing OAuth provider (dynamic client registration included), modeled on rust-sdk's `examples/servers/src/complex_auth_streamhttp.rs`, extended so its middleware threads the authenticated session into each tool call via request extensions (a gap in the stock example).
- `/schwab/authorize`, `/schwab/callback` — the Schwab-facing OAuth client flow (equivalent of the original's `src/auth/handler.ts`).

No Durable Objects, no KV, no Workers runtime constraints — a normal long-lived process deployable anywhere (bare metal, container, systemd, etc.).

## Workspace Layout

Two-crate Cargo workspace:

```
schwab-mcp-rust/
  Cargo.toml                 # workspace root
  crates/
    schwab-api/               # Schwab REST client — no MCP/auth knowledge
      src/
        client.rs             # HTTP client (reqwest), auth header injection
        token.rs               # SchwabTokens, refresh logic
        market/                # 10 market-data endpoint bindings
        trader/                # 12 trading/account endpoint bindings
        error.rs
    schwab-mcp/                # the server
      src/
        lib.rs
        main.rs                # thin: loads config, builds axum app, calls lib
        config.rs              # env var loading/validation
        auth/
          provider/             # MCP-client-facing OAuth authorization server
          schwab/                # Schwab-facing OAuth client (uses schwab-api::token)
          middleware.rs          # bearer-token validation for /mcp
        storage/                # Postgres (sqlx), migrations/
        tools/
          market.rs              # 10 #[tool] methods
          trader.rs               # 12 #[tool] methods
          scrub.rs                 # account-identifier scrubbing
        server.rs                # ServerHandler impl, tool_router wiring
```

`schwab-api` is separated out because it's logically the equivalent of the original's `@sudowealth/schwab-api` package — a reusable, MCP-agnostic Schwab client. The `schwab-mcp` crate splits `lib.rs`/`main.rs` so integration tests can drive the real server code directly.

## Auth Architecture

Two OAuth roles, same division of responsibility as the original:

1. **MCP-client-facing provider** (`auth/provider/`): implements RFC 6749 + dynamic client registration (RFC 7591) so MCP clients (Claude Desktop, `mcp-remote`, etc.) can register, obtain authorization codes, and exchange them for bearer tokens protecting `/mcp`. Middleware resolves each bearer token to a session and injects it into request extensions so tool handlers can resolve the right Schwab tokens.
2. **Schwab-facing OAuth client** (`auth/schwab/`): Authorization Code + PKCE against Schwab's OAuth server. State parameter is signed (HMAC-SHA256) and encrypted (AES-256), matching the original. A background task refreshes Schwab tokens ~5 minutes before expiry, matching the original's `EnhancedTokenManager` policy.

### PostgreSQL schema

Managed via `sqlx` migrations in `crates/schwab-mcp/migrations/`:

```sql
oauth_clients   (client_id PK, client_secret, redirect_uris, name, created_at)
oauth_codes     (code PK, client_id FK, redirect_uri, code_challenge, expires_at)
mcp_tokens      (token PK, client_id FK, schwab_user_id, expires_at, created_at)
schwab_tokens   (schwab_user_id PK, access_token, refresh_token, expires_at, updated_at)
```

`mcp_tokens` is the join point: an MCP client's bearer token maps to a `schwab_user_id`, which maps to that user's Schwab tokens. This replaces the original's clientId→schwabUserId KV-record migration with a plain foreign key. Expiry is enforced via `WHERE expires_at > now()` checks plus a periodic sweep task, replacing the KV 31-day TTL.

## Schwab API Client

`schwab-api` is a thin, typed `reqwest` + `serde` wrapper over Schwab's REST API, one module per domain (`market::quotes`, `market::price_history`, `trader::accounts`, `trader::orders`, etc.). Each module exposes an async function taking a `&SchwabClient` and a params struct, returning a deserialized response type. `SchwabClient` holds the current access token and calls back into `auth::schwab`'s refresh logic on a 401.

## Tool Porting Pattern

Tools use rust-sdk's `#[tool_router]`/`#[tool(description = "...")]` macros with `Parameters<T>` structs (`serde::Deserialize` + `schemars::JsonSchema`) in place of the original's `createToolSpec`/zod pattern:

```rust
#[derive(Deserialize, JsonSchema)]
struct GetPriceHistoryParams {
    symbol: String,
    period_type: Option<String>,
    // ...
}

#[tool_router]
impl SchwabTools {
    #[tool(description = "Get price history for a specific symbol and date range")]
    async fn get_price_history(
        &self,
        Parameters(p): Parameters<GetPriceHistoryParams>,
    ) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::price_history::get(&client, p.into()).await
            .map_err(to_mcp_error)?;
        Ok(CallToolResult::success(json!(data)))
    }
}
```

All 22 tools follow this shape:
- `tools/market.rs` — the 10 read-only market-data tools (`get_quotes`, `get_quote_by_symbol_id`, `search_instruments`, `get_instrument_by_cusip`, `get_market_hours`, `get_market_hours_by_market_id`, `get_movers`, `get_option_chain`, `get_option_expiration_chain`, `get_price_history`).
- `tools/trader.rs` — the 12 account/trading tools (`get_accounts`, `get_account_numbers`, `get_account`, `get_orders`, `get_orders_by_account_number`, `place_order`, `get_order`, `cancel_order`, `replace_order`, `get_transactions`, `get_transaction`, `get_user_preference`), including the three experimental order-management tools, carried over with the same "experimental" note in their descriptions as the original.

`self.schwab_client_for_session()` resolves the per-request auth context (threaded from the OAuth-provider middleware) to the calling user's live Schwab tokens. Account-bearing tool results are passed through `scrub::scrub_account_identifiers()` before being returned, matching the original's privacy behavior.

`CallToolResult` (rust-sdk) replaces the original's `{ok, data}` / `{ok, error}` discriminated union; errors become `McpError` via a `to_mcp_error` mapping from `schwab-api`'s error type.

## Cross-Cutting Concerns

**Logging:** `tracing` + `tracing-subscriber`, with a redaction layer (equivalent of `secureLogger.ts`) that scrubs access/refresh tokens, client secrets, and raw account numbers from log fields before emission. `LOG_LEVEL` maps to the standard `tracing` filter.

**Error handling:** each layer gets its own error enum via `thiserror` (`schwab_api::Error`, `auth::Error`, `storage::Error`), converted to `McpError` at the tool-handler boundary. HTTP-facing errors (OAuth endpoints) map to proper HTTP status codes; Schwab API errors preserve the upstream request-ID, matching the original's `errorMapping.ts`.

## Testing Strategy

- `schwab-api`: unit tests against a mocked HTTP layer (`wiremock` or `mockito`) — request shaping, response parsing, token-refresh-on-401 behavior.
- `auth`: unit tests for PKCE code generation/verification, state signing/verification, token expiry logic; Postgres-backed tests via `sqlx::test` (scoped test transaction/DB).
- `tools`: unit tests for `scrub_account_identifiers`, and handler tests that inject a fake `SchwabClient` to verify each tool maps params → correct API call → correct `CallToolResult` shape, without hitting the network.
- Integration tests: spin up the full Axum app against a test Postgres instance, drive it as an MCP Streamable HTTP client (using rust-sdk's own client support) through a mocked-Schwab-backend end-to-end auth + tool-call flow.

## Configuration

Env-driven, validated at startup:

| Var | Notes |
|---|---|
| `SCHWAB_CLIENT_ID` / `SCHWAB_CLIENT_SECRET` | Schwab app credentials |
| `SCHWAB_REDIRECT_URI` | Schwab callback URL |
| `COOKIE_ENCRYPTION_KEY` | AES-256 key for state encryption |
| `DATABASE_URL` | Postgres connection string (replaces `OAUTH_KV` binding) |
| `BIND_ADDRESS` | e.g. `0.0.0.0:8788` |
| `LOG_LEVEL`, `ENVIRONMENT` | optional, same semantics as original |

## Open Questions / Risks

- rust-sdk's `complex_auth_streamhttp.rs` example doesn't thread per-user auth context into tool handlers out of the box — this port adds that plumbing; it's new code, not a port of existing TS code, so it needs its own design scrutiny during implementation.
- The Schwab REST API surface (endpoints, request/response shapes) is only known via the original's usage through `@sudowealth/schwab-api`; the Rust client will need to be built against Schwab's actual API docs/behavior, not just inferred from the TS call sites.
