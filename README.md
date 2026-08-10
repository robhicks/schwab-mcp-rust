# schwab-mcp (Rust)

A Rust port of [sudowealth/schwab-mcp](https://github.com/sudowealth/schwab-mcp), an MCP
(Model Context Protocol) server that exposes the Charles Schwab brokerage API — quotes,
accounts, orders, transactions — as MCP tools. This port is built on the official
[`rmcp`](https://docs.rs/rmcp) Rust SDK instead of the TypeScript SDK the original project
uses, and runs as a standalone `axum`-based HTTP server rather than a Cloudflare Worker.

The server acts as its own OAuth 2.0 authorization server (with PKCE and dynamic client
registration) for MCP clients, while itself being an OAuth client of Schwab's API. An MCP
client (e.g. Claude Desktop or claude.ai) completes an OAuth flow against this server; this
server in turn holds each user's Schwab tokens and uses them to call Schwab on the MCP
client's behalf.

## Workspace layout

This is a two-crate Cargo workspace:

- **`crates/schwab-api`** — a generic, standalone Rust client for the Schwab Trader and
  Market Data APIs (OAuth token exchange/refresh, accounts, orders, transactions, quotes,
  price history, option chains, etc). No MCP or web-framework dependencies; usable on its
  own.
- **`crates/schwab-mcp`** — the MCP server binary. Wires together:
  - an `axum` router implementing the OAuth 2.0 authorization-server endpoints
    (`/oauth/register`, `/oauth/authorize`, `/schwab/callback`, `/oauth/token`, plus RFC
    8414/9728 discovery metadata under `/.well-known/`),
  - bearer-token auth middleware protecting the MCP endpoint,
  - an `rmcp` `StreamableHttpService` exposing all 22 Schwab tools (10 market-data tools,
    12 trader tools) at `/mcp`,
  - a Postgres-backed storage layer for OAuth clients/codes/tokens and each user's Schwab
    tokens.

## Required environment variables

All of these are read by `AppConfig::from_env()` (`crates/schwab-mcp/src/config.rs`) at
startup; the process will refuse to start if any required variable is missing or invalid.

| Variable | Required | Description |
| --- | --- | --- |
| `SCHWAB_CLIENT_ID` | yes | Your Schwab developer app's client ID. |
| `SCHWAB_CLIENT_SECRET` | yes | Your Schwab developer app's client secret. |
| `SCHWAB_REDIRECT_URI` | yes | Must exactly match the redirect URI registered in the Schwab developer app — see below. |
| `COOKIE_ENCRYPTION_KEY` | yes | 32 bytes of hex (64 hex characters), used to encrypt the OAuth `state` parameter round-tripped through Schwab's authorize flow. Generate with `openssl rand -hex 32`. |
| `DATABASE_URL` | yes | Postgres connection string, e.g. `postgres://user:pass@host:5432/schwab_mcp`. |
| `PUBLIC_BASE_URL` | yes | This server's own externally-reachable base URL, e.g. `https://schwab-mcp.example.com` or `http://127.0.0.1:8788` for local dev. Used as the OAuth `issuer` in the `/.well-known/oauth-authorization-server` and `/.well-known/oauth-protected-resource` discovery documents, and in the `WWW-Authenticate` header returned on unauthenticated `/mcp` requests. There is deliberately no default — a wrong guess here would silently produce broken discovery metadata pointing clients at the wrong host. |
| `BIND_ADDRESS` | no (default `0.0.0.0:8788`) | Address/port the HTTP server listens on. |
| `LOG_LEVEL` | no (default `info`) | `tracing`/`tracing-subscriber` env-filter string. |
| `ENVIRONMENT` | no (default `production`) | Free-form environment label. |
| `SCHWAB_OAUTH_BASE_URL` | no (default `https://api.schwabapi.com`) | Override for Schwab's OAuth base URL — mainly useful for pointing tests at a mock server. |
| `SCHWAB_API_BASE_URL` | no (default `https://api.schwabapi.com`) | Override for Schwab's API base URL — same use case as above. |

### Generating `COOKIE_ENCRYPTION_KEY`

```sh
openssl rand -hex 32
```

### `SCHWAB_REDIRECT_URI`

This must be the URL Schwab redirects back to after the user approves access on Schwab's
own consent page — i.e. this server's `/schwab/callback` endpoint (e.g.
`https://schwab-mcp.example.com/schwab/callback`). It must be entered **exactly** as-is in
the "Redirect URI" field of your app registration in the
[Schwab Developer Portal](https://developer.schwab.com/); a mismatch causes Schwab to reject
the authorization request.

## Database migrations

Postgres migrations (`crates/schwab-mcp/migrations/`) run automatically at startup via
`Storage::migrate()`, called from `build_router()` before the server starts accepting
requests. There is no separate migration step to run by hand — just point `DATABASE_URL` at
a reachable, empty-or-already-migrated Postgres database and start the server.

## Running locally

```sh
export SCHWAB_CLIENT_ID=...
export SCHWAB_CLIENT_SECRET=...
export SCHWAB_REDIRECT_URI=http://127.0.0.1:8788/schwab/callback
export COOKIE_ENCRYPTION_KEY=$(openssl rand -hex 32)
export DATABASE_URL=postgres://postgres@127.0.0.1:5432/schwab_mcp
export PUBLIC_BASE_URL=http://127.0.0.1:8788

cargo run -p schwab-mcp
```

The server listens on `BIND_ADDRESS` (default `0.0.0.0:8788`) and serves both the OAuth
endpoints and the MCP endpoint (`/mcp`) from the same router.

## Running tests

```sh
export DATABASE_URL=postgres://postgres@127.0.0.1:5432/schwab_mcp
cargo test --workspace
```

Most tests need a real, reachable Postgres instance — `sqlx::test` spins up a fresh
migrated database per test using `DATABASE_URL` as the connection template. A handful of
lower-level tests (e.g. `schwab-api`'s HTTP client tests) mock Schwab itself with
`wiremock` and don't need a network connection to Schwab.

## Pointing an MCP client at the running server

1. Start the server (see above) with a `PUBLIC_BASE_URL` that matches how the MCP client
   will reach it.
2. In the MCP client (e.g. Claude Desktop, claude.ai), add a remote MCP server pointing at
   `${PUBLIC_BASE_URL}/mcp`.
3. The client should discover this server's OAuth endpoints automatically via
   `GET ${PUBLIC_BASE_URL}/.well-known/oauth-protected-resource` and
   `GET ${PUBLIC_BASE_URL}/.well-known/oauth-authorization-server` (RFC 9728 / RFC 8414),
   register itself via `POST /oauth/register`, and walk the client through the standard
   PKCE authorization-code flow — which itself triggers a Schwab login/consent redirect via
   `/schwab/callback` — before minting a bearer token for `/mcp`.
4. Once connected, the client can call any of the 22 registered tools (10 market-data, 12
   trader) against the Schwab account the user authorized.

## Notes for maintainers

### `http`-crate version unification

`server.rs`'s `SchwabTools::call_tool` recovers the per-request `AuthContext` (stamped by
the bearer-auth middleware) by downcasting `rmcp`'s re-injected `http::request::Parts` out
of the request context's extensions. That downcast only succeeds if axum and `rmcp` resolve
to the **same major version** of the `http` crate — currently unified at `http` 1.5.0, per
`Cargo.lock`. If a future independent version bump of either dependency de-unifies that,
every tool call starts failing with a clean `McpError` ("missing auth context for tool
call") rather than a panic or silently wrong auth — but it's still a regression worth
catching before it ships. Check `Cargo.lock`'s `http` package entries first if tool calls
start failing after a dependency bump.

### `rmcp` version pin

`crates/schwab-mcp/Cargo.toml` pins `rmcp = "0.17"` rather than a loose `"0"`. This crate
hand-expands `#[tool_handler]`-equivalent code in `server.rs` (see the long comment on
`SchwabTools::call_tool`) and depends on specific `rmcp` internals — its `Parts`-injection
behavior for per-request state, and the `http`-crate unification above. Bumping this pin,
even a minor version, needs re-verification against `rmcp`'s actual source (read the
relevant `rmcp` code, don't just `cargo update` and trust the test suite), since a behavior
change in either of those areas could pass existing tests while being subtly wrong in
production request-handling.
