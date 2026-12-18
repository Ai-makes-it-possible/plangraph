//! Temporal deployment and build identities shared by the worker and pilot preflight.

/// Check the Temporal identity length, initial character, and allowed alphabet.
pub fn validate(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 63
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}
