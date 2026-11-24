//! PKCE (RFC 7636) and the random values a login needs, ported from omp
//! `registry/oauth/pkce.ts` and the state generator in `callback-server.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// A code verifier and its S256 challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    /// 96 random bytes, base64url: a 128-character verifier, the longest RFC
    /// 7636 allows.
    pub fn generate() -> Pkce {
        let verifier = URL_SAFE_NO_PAD.encode(random_bytes::<96>());
        Pkce {
            challenge: challenge(&verifier),
            verifier,
        }
    }
}

/// `BASE64URL(SHA256(verifier))`.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// 16 random bytes as 32 hex digits: the CSRF `state` omp sends.
pub fn hex_state() -> String {
    random_bytes::<16>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the operating system's random source works");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7636_appendix_b() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn generated_values_have_the_expected_shape() {
        let pkce = Pkce::generate();
        assert_eq!(pkce.verifier.len(), 128);
        assert_eq!(pkce.challenge, challenge(&pkce.verifier));
        let state = hex_state();
        assert_eq!(state.len(), 32);
        assert!(state.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(state, hex_state());
    }
}
