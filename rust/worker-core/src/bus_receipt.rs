//! The receipt line `fleet-msg send` prints for a message the receiver took.

/// The message id of `sent <id> seq=<digits>`. A queued line, or one the receiver gave no
/// numeric sequence ("seq=None"), is no receipt, although the client exits 0.
pub fn receipt_id(out: &str) -> Option<&str> {
    let mut words = out.split_whitespace();
    let (Some("sent"), Some(id), Some(seq), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return None;
    };
    let seq = seq.strip_prefix("seq=")?;
    (!seq.is_empty() && seq.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}
