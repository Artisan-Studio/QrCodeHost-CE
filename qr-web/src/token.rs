//! Opaque tokens: CSPRNG generation, SHA-256 at-rest hashing, and
//! constant-time comparison. Used for session ids, CSRF tokens and
//! remember-me tokens.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// 256 bits from the OS CSPRNG, base64url (43 chars, alphabet `A-Za-z0-9-_`
/// so it is safe in cookies and never contains `.`).
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// The value stored server-side for a client-held token (hex SHA-256).
/// Tokens are 256-bit random, so a fast hash is appropriate (no
/// brute-force surface, unlike passwords).
pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Constant-time string equality. Different lengths compare unequal
/// (length is not secret for our fixed-size tokens).
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_long() {
        let (a, b) = (random_token(), random_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(!a.contains('.'));
    }

    #[test]
    fn hash_is_sha256_hex() {
        // sha256("abc")
        assert_eq!(
            hash_token("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(hash_token("abc"), hash_token("abd"));
    }

    #[test]
    fn ct_eq_semantics() {
        assert!(ct_eq("same", "same"));
        assert!(!ct_eq("same", "samx"));
        assert!(!ct_eq("same", "sam"));
        assert!(ct_eq("", ""));
    }
}
