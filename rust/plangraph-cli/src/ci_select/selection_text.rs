//! The workflow output lines of one selection.
use super::selection;

/// Record workflow selection in the same order as the job outputs.
pub(super) fn write_selection(
    selected: [bool; 8],
    affected: bool,
    archive_gap: bool,
    packages: &[String],
    proof: Option<&str>,
    duplicate: Option<&str>,
) -> String {
    let mut output = String::new();
    for (job, enabled) in selection::KEYS.into_iter().zip(selected) {
        output.push_str(&format!("{job}={enabled}\n"));
    }
    if affected {
        output.push_str("affected=true\n");
    }
    if archive_gap {
        output.push_str("archive-gap=true\n");
    }
    if !packages.is_empty() {
        output.push_str(&format!("rust-packages={}\n", packages.join(" ")));
    }
    if let Some(proof) = proof {
        output.push_str(&format!("tested=true\nevidence={proof}\n"));
    }
    if let Some(result) = duplicate {
        output.push_str(&format!("duplicate={result}\n"));
    }
    output
}
