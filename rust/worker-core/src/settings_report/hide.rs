//! What may not be published: secrets, private paths and host addresses.
use regex::Regex;
use std::sync::LazyLock;

pub const HIDDEN: &str = "hidden";

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        // A path from a root, a home or a variable, or a drive letter.
        r#"(?i)(?:^|[\s="'(,:])(?:~|\$\{?\w+\}?|%\w+%)?/[^\s/]"#,
        r#"|(?:^|[\s="'(,])(?:~|\$\{?[a-z_]|%\w+%)"#,
        r"|\b[a-z]:[\\/]|\\\\|/(?:home|users|mnt|root)/",
        // An address: a URL, a login at a computer, a numeric or a local name, a port.
        r"|://|[\w.-]+@[\w.-]+|\b(?:\d{1,3}\.){3}\d{1,3}\b|\blocalhost\b",
        r"|(?:[0-9a-f]{1,4}:){4,}|\b[a-f0-9]*::[a-f0-9]+\b",
        r"|\b[a-z0-9-]+(?:\.[a-z0-9-]+)*\.(?:com|net|org|io|de|dev|local|lan|internal|invalid|arpa)\b",
        r"|\b[a-z][a-z0-9.-]*:\d{4,5}\b",
    ))
    .expect("the pattern is valid")
});

/// Whether a text holds a secret, a path or an address.
pub fn private(text: &str) -> bool {
    PRIVATE.is_match(text) || scrub(text) != text
}

static SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)\b[a-z][a-z0-9+.-]*://[^\s/]*@[^\s]+",
        r"(?:gh[pousr]_[A-Za-z0-9_]+|github_pat_[A-Za-z0-9_]+|sk-[A-Za-z0-9_-]+|xox[baprs]-[A-Za-z0-9-]+|AKIA[A-Z0-9]{16})",
        r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
        r"(?s)-----BEGIN (?:[A-Z]+ )?PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END (?:[A-Z]+ )?PRIVATE KEY(?: BLOCK)?-----|$)",
        r"(?i)(?:bearer\s+|authorization\s*[:=]\s*(?:basic|token)\s+)[^\s,;]+",
        r#"(?i)[A-Za-z0-9_]*(?:token|password|secret|api[_-]?key|access[_-]?key|[_-]key)[A-Za-z0-9_]*[\"']?\s*[=:]\s*[\"']?[^\s,;\"':][^\s,;\"']*"#,
        r"(?i)[?&](?:access_token|token|key|signature)=[^\s&#]+",
    ].into_iter().map(|pattern| Regex::new(pattern).expect("valid secret pattern")).collect()
});

/// Apply the shared secret patterns used in published settings and CI logs.
pub fn scrub(text: &str) -> String {
    let mut text = text.to_owned();
    for pattern in SECRET_PATTERNS.iter() {
        text = pattern.replace_all(&text, "[REDACTED]").into_owned();
    }
    text
}
