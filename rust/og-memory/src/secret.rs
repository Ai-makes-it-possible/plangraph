//! Memory accepts operational prose while refusing credentials before publication.

/// Check all credential forms before applying the heuristic for unlabeled tokens.
pub(crate) fn contains(text: &str) -> bool {
    pg_worker_core::redact::contains_structured_secret(text, credential_assignment)
        || text
            .split(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '+' | '_' | '-' | '/' | '.'))
            })
            .any(|span| {
                span.split(['_', '-', '/', '.']).any(high_entropy_token) || segmented_token(span)
            })
}

/// Accept credential-related configuration values and prose. A literal value
/// assigned to a credential name still counts even if it has low entropy.
fn credential_assignment(name: &str, separator: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let value = value.trim_start();
    let first = value.split_ascii_whitespace().next().unwrap_or_default();
    let tail = value[first.len()..].trim();
    let explanation = explanatory_tail(tail);
    let simple = !first.is_empty()
        && first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let setting = [
        "_BUDGET", "_COUNT", "_LIMIT", "_MODE", "_TYPE", "_LENGTH", "_FILE", "_PATH",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix));
    let prose = separator == ":"
        && matches!(
            first,
            "configured" | "provided" | "required" | "stored" | "loaded"
        )
        && explanation;
    !(prose || (setting && simple && (tail.is_empty() || explanation)))
}

/// A prose suffix names what a setting applies to or how a credential is handled.
fn explanatory_tail(tail: &str) -> bool {
    let Some((preposition, description)) = tail.split_once(" the ") else {
        return false;
    };
    matches!(
        preposition,
        "by" | "for" | "from" | "in" | "through" | "via" | "with"
    ) && !description.is_empty()
        && description
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b' ')
}

/// Check complete token spans while excluding date-suffixed paths and identifiers.
fn segmented_token(span: &str) -> bool {
    if span.len() < 40 || !span.contains(['_', '-', '/', '.']) {
        return false;
    }
    let mixed_case = span.bytes().any(|b| b.is_ascii_uppercase())
        && span.bytes().any(|b| b.is_ascii_lowercase());
    let scattered_digits = span
        .split(|c: char| c.is_ascii_alphabetic())
        .filter(|part| part.bytes().any(|b| b.is_ascii_digit()))
        .nth(1)
        .is_some();
    (mixed_case || scattered_digits) && high_entropy_token(span)
}

/// Require mixed character classes and at least four bits of entropy per byte.
fn high_entropy_token(word: &str) -> bool {
    if word.len() < 40 {
        return false;
    }
    let mut frequencies = [0u32; 128];
    for byte in word.bytes() {
        frequencies[usize::from(byte)] += 1;
    }
    let mixed =
        word.bytes().any(|b| b.is_ascii_alphabetic()) && word.bytes().any(|b| b.is_ascii_digit());
    mixed
        && frequencies
            .iter()
            .filter(|&&n| n > 0)
            .map(|&n| {
                let p = f64::from(n) / word.len() as f64;
                -p * p.log2()
            })
            .sum::<f64>()
            >= 4.0
}
