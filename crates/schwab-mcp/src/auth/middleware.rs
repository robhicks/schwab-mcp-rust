use crate::auth::{AuthContext, CURRENT_AUTH};
use crate::storage::Storage;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;

pub async fn bearer_auth(State(storage): State<Storage>, mut req: Request<Body>, next: Next) -> Result<Response, StatusCode> {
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

    // Also stamp the `AuthContext` onto the request's own `http::Extensions`.
    //
    // `CURRENT_AUTH.scope` below only propagates through the `.await` tree of
    // `next.run(req)` — i.e. the axum task handling *this* HTTP request. That
    // works for ordinary handlers, but `rmcp`'s `StreamableHttpService` handles
    // the MCP session on a separate, long-lived task spawned once at
    // `initialize` time (see `LocalSessionManager::create_session`), which
    // outlives any single HTTP request and therefore never observes this
    // task-local. `rmcp` re-injects each individual HTTP request's
    // `http::request::Parts` (including its extensions) into the corresponding
    // JSON-RPC message before handing it to that session task, so stashing the
    // context here lets `SchwabTools::call_tool` (in `server.rs`) recover it
    // per-request and re-scope `CURRENT_AUTH` from inside the session task.
    req.extensions_mut().insert(ctx.clone());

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
