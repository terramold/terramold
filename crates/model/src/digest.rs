//! Content digests in the `sha256:<hex>` format of the specification.

use sha2::{Digest, Sha256};

/// Computes the digest of `bytes`.
pub fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Whether `bytes` match `expected`.
pub fn matches(bytes: &[u8], expected: &str) -> bool {
    sha256(bytes) == expected
}
