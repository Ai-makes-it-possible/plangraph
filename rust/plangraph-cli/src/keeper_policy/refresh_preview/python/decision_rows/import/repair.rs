//! Rebase a malformed import while keeping its saved decision rows and their provenance.
use crate::decision_ledger::DecisionLog;
use pg_worker_core::review_split::{
    decision_delimiters, decision_repair_lines, decision_segments, legacy_decision_projection,
};

/// Change only base fence delimiters and keep the exact saved row block at the table boundary.
pub(super) fn base<'a>(
    old_base: &str,
    old_prefix: &str,
    candidate: &str,
    rows_newest_first: impl Iterator<Item = &'a str>,
) -> Result<String, String> {
    let cut = base_cut(candidate).ok_or("decision fence repair requires a table separator")?;
    let (prefix, mut suffix) = candidate.split_at(cut);
    for row in rows_newest_first {
        suffix = suffix
            .strip_prefix(row)
            .and_then(|tail| tail.strip_prefix('\n'))
            .ok_or(
                "decision fence repair must retain the exact saved row order at the table boundary",
            )?;
    }
    let repaired = format!("{prefix}{suffix}");
    if !non_delimiters(old_base).eq(non_delimiters(&repaired)) {
        return Err(
            "decision fence repair changes stored base bytes outside fence delimiters".into(),
        );
    }
    if !repaired.starts_with(old_prefix) {
        return Err("decision fence repair changes bytes preceding the unclosed fence".into());
    }
    DecisionLog::parse(&repaired)?;
    let mut offset = 0;
    let saved_end = candidate.len() - suffix.len();
    for (line, visible) in DecisionLog::parse(candidate)?.shared_physical_lines() {
        if offset >= saved_end {
            break;
        }
        if offset >= cut && !visible {
            return Err("decision fence repair must keep the saved decision rows visible".into());
        }
        offset += line.len();
    }
    if !authority_occurrences(old_base).eq(authority_occurrences(&repaired)) {
        return Err("decision fence repair changes base table visibility; operator disposition is required before importing changed decision effects".into());
    }
    Ok(repaired)
}

/// Compare both visibility bits in the original order of the retained table occurrences.
fn authority_occurrences(text: &str) -> impl Iterator<Item = (&str, bool, bool)> {
    let lines = || decision_segments(text).map(|(line, _)| line);
    lines()
        .zip(decision_repair_lines(text))
        .zip(legacy_decision_projection(lines()))
        .filter_map(|((line, strict), legacy)| {
            line.contains('|')
                .then_some((line, strict.is_some(), legacy.is_some()))
        })
}

/// The first physical table separator defines the insertion point in the stored base.
fn base_cut(text: &str) -> Option<usize> {
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        end += line.len();
        if line.starts_with("|---") {
            return line.ends_with('\n').then_some(end);
        }
    }
    None
}

/// Exempt only whole physical lines that the decision parser used as delimiters.
fn non_delimiters(text: &str) -> impl Iterator<Item = &str> {
    let mut delimiters = decision_delimiters(text).peekable();
    text.split_inclusive('\n').filter(move |line| {
        while delimiters
            .peek()
            .is_some_and(|delimiter| delimiter.as_ptr() < line.as_ptr())
        {
            delimiters.next();
        }
        !delimiters
            .peek()
            .is_some_and(|delimiter| std::ptr::eq(*delimiter, *line))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marker-shaped samples inside the broken fence are literal stored bytes.
    #[test]
    fn repair_keeps_marker_shaped_literal_lines() {
        let header = "| id | project | decision |\n|---|---|---|\n";
        let literal = "```fixture\n```\n~~\n";
        let old = format!("{header}~~~\n{literal}");
        let repaired = format!("{old}~~~\n");
        assert_eq!(
            base(&old, header, &repaired, std::iter::empty()).unwrap(),
            repaired
        );
        let omitted = repaired.replace("```fixture\n", "");
        assert!(base(&old, header, &omitted, std::iter::empty()).is_err());
    }

    /// Recovery may remove a broken delimiter and must keep every other byte and saved row.
    #[test]
    fn repair_only_accepts_fence_delimiters_and_the_exact_saved_block() {
        let header = "| id | project | decision |\n|---|---|---|\n";
        let older = "| D-41 | demo | Historical bytes. |";
        let saved = "| D-42 | demo | Native row. |";
        let broken = format!("{header}~~~\n{older}\n");
        let candidate = format!("{header}{saved}\n~~~\n{older}\n~~~\n");
        let repair = |candidate: &str| base(&broken, header, candidate, [saved].into_iter());
        assert_eq!(repair(&candidate).unwrap(), format!("{broken}~~~\n"));
        assert!(repair(&candidate.replace("Historical", "Edited")).is_err());
        assert!(repair(&candidate.replace("Native", "Edited")).is_err());
        let injected = candidate.replace("~~~\n", &format!("~~~\u{2028}{older}\n"));
        assert!(repair(&injected).is_err());
        let activated = format!("{header}{saved}\n{older}\n");
        assert!(repair(&activated)
            .unwrap_err()
            .contains("operator disposition"));
        let hidden = format!("~~~\n{header}{saved}\n{older}\n~~~\n");
        let bad = base(&broken, "", &hidden, [saved].into_iter()).unwrap_err();
        assert!(
            bad.contains("must keep the saved decision rows visible"),
            "{bad}"
        );
    }
}
