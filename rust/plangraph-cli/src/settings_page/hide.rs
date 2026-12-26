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
    PRIVATE.is_match(text) || crate::ci_watch::logs::scrub(text) != text
}
