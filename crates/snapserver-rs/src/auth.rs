//! Authentication — JWT token generation and validation.

use anyhow::Result;
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

/// JWT claims.
#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    /// Subject (client ID or username).
    sub: String,
    /// Expiration (Unix timestamp).
    exp: u64,
}

/// Auth configuration.
///
/// `Default` is disabled with an **empty** secret. A real secret must be
/// supplied explicitly (config/CLI) before authentication is enabled — there
/// is deliberately no built-in default secret, since a shipped constant would
/// be public and forgeable by anyone.
#[derive(Debug, Clone, Default)]
pub struct AuthConfig {
    /// Whether authentication is required.
    pub enabled: bool,
    /// Secret key for JWT signing/validation.
    pub secret: String,
}

impl AuthConfig {
    /// Reject an inconsistent configuration (enabled without a secret).
    ///
    /// Call this at startup and refuse to run on error — an enabled-but-
    /// secretless config would otherwise sign tokens with an empty key.
    pub fn validate(&self) -> Result<()> {
        if self.enabled && is_secret_missing(&self.secret) {
            anyhow::bail!(
                "authentication is enabled but no secret is configured \
                 (set [auth] secret in the config file or pass --auth-secret)"
            );
        }
        Ok(())
    }
}

/// Validate an HTTP Authorization header. Returns Ok(subject) or Err.
pub fn validate_bearer(config: &AuthConfig, header: Option<&str>) -> Result<String> {
    if !config.enabled {
        return Ok("anonymous".into());
    }
    let header = header.ok_or_else(|| anyhow::anyhow!("missing Authorization header"))?;
    let token = parse_bearer_token(header)?;
    validate_token(config, token)
}

/// Generate a JWT token for the given subject.
pub fn generate_token(config: &AuthConfig, subject: &str) -> Result<String> {
    if is_secret_missing(&config.secret) {
        anyhow::bail!("cannot issue token: auth secret is not configured");
    }
    let exp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        + 86400; // 24 hours

    let claims = Claims {
        sub: subject.into(),
        exp,
    };

    let encoding_key = EncodingKey::from_secret(config.secret.as_bytes())?;
    let token = encode(&Header::default(), &claims, &encoding_key)?;
    tracing::info!(subject, "auth token generated");
    Ok(token)
}

/// Validate a JWT token. Returns the subject if valid.
pub fn validate_token(config: &AuthConfig, token: &str) -> Result<String> {
    if is_secret_missing(&config.secret) {
        anyhow::bail!("cannot validate token: auth secret is not configured");
    }
    let decoding_key = DecodingKey::from_secret(config.secret.as_bytes())?;
    let data = decode::<Claims>(token, &decoding_key, &Validation::default()).map_err(|e| {
        tracing::warn!(error = %e, "auth token validation failed");
        e
    })?;
    Ok(data.claims.sub)
}

fn is_secret_missing(secret: &str) -> bool {
    secret.trim().is_empty()
}

fn parse_bearer_token(header: &str) -> Result<&str> {
    let mut parts = header.split_whitespace();
    let scheme = parts.next().ok_or_else(|| {
        anyhow::anyhow!("invalid Authorization header: expected 'Bearer <token>'")
    })?;
    let token = parts.next().ok_or_else(|| {
        anyhow::anyhow!("invalid Authorization header: expected 'Bearer <token>'")
    })?;
    if !scheme.eq_ignore_ascii_case("bearer") || parts.next().is_some() {
        anyhow::bail!("invalid Authorization header: expected 'Bearer <token>'");
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_roundtrip() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let token = generate_token(&config, "user1").unwrap();
        let subject = validate_token(&config, &token).unwrap();
        assert_eq!(subject, "user1");
    }

    #[test]
    fn invalid_token() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        assert!(validate_token(&config, "garbage").is_err());
    }

    #[test]
    fn wrong_secret() {
        let config1 = AuthConfig {
            enabled: true,
            secret: "secret1-must-be-at-least-32bytes!".into(),
        };
        let config2 = AuthConfig {
            enabled: true,
            secret: "secret2-must-be-at-least-32bytes!".into(),
        };
        let token = generate_token(&config1, "user1").unwrap();
        assert!(validate_token(&config2, &token).is_err());
    }

    #[test]
    fn default_is_disabled_with_empty_secret() {
        let config = AuthConfig::default();
        assert!(!config.enabled);
        assert!(config.secret.is_empty(), "must not ship a built-in secret");
        // A disabled config is internally consistent.
        assert!(config.validate().is_ok());
    }

    #[test]
    fn validate_rejects_enabled_without_secret() {
        let config = AuthConfig {
            enabled: true,
            secret: "   ".into(),
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn token_ops_refuse_empty_secret() {
        let config = AuthConfig {
            enabled: true,
            secret: String::new(),
        };
        assert!(generate_token(&config, "user1").is_err());
        assert!(validate_token(&config, "any.token.value").is_err());
    }

    #[test]
    fn token_ops_refuse_whitespace_secret() {
        let config = AuthConfig {
            enabled: true,
            secret: "   ".into(),
        };
        assert!(generate_token(&config, "user1").is_err());
        assert!(validate_token(&config, "any.token.value").is_err());
    }

    #[test]
    fn validate_bearer_disabled_auth_allows_anonymous() {
        let config = AuthConfig {
            enabled: false,
            secret: String::new(),
        };
        let subject = validate_bearer(&config, None).unwrap();
        assert_eq!(subject, "anonymous");
    }

    #[test]
    fn validate_bearer_rejects_missing_header_when_enabled() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let err = validate_bearer(&config, None).unwrap_err();
        assert!(err.to_string().contains("missing Authorization header"));
    }

    #[test]
    fn validate_bearer_rejects_wrong_scheme() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let err = validate_bearer(&config, Some("Basic abc")).unwrap_err();
        assert!(
            err.to_string()
                .contains("invalid Authorization header: expected 'Bearer <token>'")
        );
    }

    #[test]
    fn validate_bearer_accepts_valid_bearer_token() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let token = generate_token(&config, "user1").unwrap();
        let subject = validate_bearer(&config, Some(&format!("Bearer {token}"))).unwrap();
        assert_eq!(subject, "user1");
    }

    #[test]
    fn validate_bearer_accepts_case_insensitive_scheme_and_extra_spaces() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let token = generate_token(&config, "user1").unwrap();
        let subject = validate_bearer(&config, Some(&format!("bearer   {token}"))).unwrap();
        assert_eq!(subject, "user1");
    }

    #[test]
    fn validate_bearer_rejects_missing_or_extra_parts() {
        let config = AuthConfig {
            enabled: true,
            secret: "test-secret-must-be-32-bytes-long".into(),
        };
        let err = validate_bearer(&config, Some("Bearer")).unwrap_err();
        assert!(
            err.to_string()
                .contains("invalid Authorization header: expected 'Bearer <token>'")
        );

        let err = validate_bearer(&config, Some("Bearer one two")).unwrap_err();
        assert!(
            err.to_string()
                .contains("invalid Authorization header: expected 'Bearer <token>'")
        );
    }
}
