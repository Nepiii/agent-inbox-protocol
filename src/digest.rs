//! One digest, used for approval records and for fact identity: SHA-256 over the RFC 8785
//! canonical form of a JSON value, as lower-case hex. Both steps come from libraries.

use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn canonical_sha256(value: &Value) -> Result<String, String> {
    let canonical = serde_json_canonicalizer::to_vec(value).map_err(|e| e.to_string())?;
    Ok(Sha256::digest(&canonical)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
