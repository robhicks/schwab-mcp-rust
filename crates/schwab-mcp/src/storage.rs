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

    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        sqlx::migrate!("./migrations").run(&self.pool).await
    }

    /// Used by the `/health` route (see `lib.rs`) so Fly's deploy health check actually
    /// verifies DB connectivity, not just "the process is running".
    pub async fn health_check(&self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT 1").execute(&self.pool).await.map(|_| ())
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
