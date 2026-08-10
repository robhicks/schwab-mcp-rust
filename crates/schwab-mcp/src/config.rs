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
    /// This server's own externally-reachable base URL (e.g.
    /// `https://schwab-mcp.example.com` or `http://127.0.0.1:8788` for local dev), used as
    /// the OAuth `issuer` when building RFC 8414/9728 discovery metadata. No default: a
    /// wrong guess here would silently produce broken discovery metadata pointing clients
    /// at the wrong host.
    pub public_base_url: String,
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
            public_base_url: get("PUBLIC_BASE_URL")?,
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
        vars.insert("PUBLIC_BASE_URL".to_string(), "http://127.0.0.1:8788".to_string());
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
    fn public_base_url_is_required_with_no_default() {
        let mut vars = valid_vars();
        vars.remove("PUBLIC_BASE_URL");
        let err = AppConfig::from_map(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::Missing(field) if field == "PUBLIC_BASE_URL"));
    }

    #[test]
    fn public_base_url_is_parsed() {
        let mut vars = valid_vars();
        vars.insert("PUBLIC_BASE_URL".to_string(), "https://schwab-mcp.example.com".to_string());
        let config = AppConfig::from_map(&vars).unwrap();
        assert_eq!(config.public_base_url, "https://schwab-mcp.example.com");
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
