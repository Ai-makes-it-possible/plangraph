//! Public scrub of the exact fast-check head with the host's vocabulary.
use super::{step, Result, Step};

/// Build the committed-diff scrub command without reading or displaying the vocabulary.
pub(super) fn step_for_head(base: &str) -> Result<Step> {
    let mut scrub = step(
        "scrub",
        &[
            "python3",
            "tools/split/scrub_check.py",
            "--base",
            base,
            "--head",
            "HEAD",
            ".",
            "--rules",
            "tools/split/manifest.toml",
            "--rules",
            "tools/split/scrub_ci.toml",
        ],
    );
    if let Some(words) = pg_worker_core::private_word_list::configured() {
        scrub.args.push("--words".into());
        scrub.args.push(
            words
                .into_os_string()
                .into_string()
                .map_err(|_| "invalid private-word path")?,
        );
    }
    Ok(scrub)
}
