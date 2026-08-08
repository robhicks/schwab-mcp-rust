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
