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
