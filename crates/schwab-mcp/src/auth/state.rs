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
