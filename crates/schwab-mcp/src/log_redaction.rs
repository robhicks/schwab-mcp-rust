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
