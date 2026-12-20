use super::{redact, redact_source, REDACTED};
use std::cell::Cell;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

/// Count the input consumed by the production scanners on this test thread.
pub(crate) fn scanned(bytes: usize) {
    BYTES.with(|work| work.set(work.get() + bytes));
}

/// Each workload has a positive scan count within a fixed multiple of its size.
fn bounded(input: &str, mask: fn(&str) -> String) -> String {
    BYTES.with(|work| work.set(0));
    let output = mask(input);
    let work = BYTES.with(Cell::get);
    assert!(
        (input.len()..=input.len() * 32).contains(&work),
        "{work} bytes scanned for {} input bytes",
        input.len()
    );
    output
}

/// The ordinary output masker bounds work on long runs of near matches.
#[test]
fn scans_stay_linear_on_hostile_lines() {
    for near_match in [
        "a",
        "key",
        "key=",
        "a://u:",
        "--t a ",
        "a=",
        "Bearer ",
        "\\\"key\\\": \\\"",
    ] {
        bounded(&near_match.repeat(16_384), redact);
    }
    for start in ["http://u:", "\""] {
        bounded(&format!("{start}{}", "x".repeat(100_000)), redact);
    }
    let wrapped = ["s", "k-A\n", &"A".repeat(4096), "!\n"].concat();
    bounded(&wrapped.repeat(32), redact);
}

/// Repeated opening markers are one unfinished block in both masking modes.
#[test]
fn unterminated_pem_scan_is_linear() {
    let line = format!(
        "-----BEGIN {}-----\n{}\n",
        "X PRIVATE KEY",
        "filler ".repeat(17)
    );
    let input = line.repeat(2000);
    for mask in [redact, redact_source] {
        assert_eq!(bounded(&input, mask), REDACTED);
    }
}
