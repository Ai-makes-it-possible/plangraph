//! The lines of an item description under `Decision parts:`. The owner page reads the same
//! block (`ui/src/model/decisionParts.ts`).

const HEADING: &str = "Decision parts:";

/// The trimmed lines of the block. It ends at the first blank line; with no heading or a
/// second one no line counts.
pub(crate) fn lines(description: &str) -> Vec<&str> {
    let lines: Vec<&str> = description.lines().map(str::trim).collect();
    let mut headings = (0..lines.len()).filter(|at| lines[*at] == HEADING);
    let (Some(at), None) = (headings.next(), headings.next()) else {
        return Vec::new();
    };
    lines[at + 1..]
        .iter()
        .copied()
        .take_while(|line| !line.is_empty())
        .collect()
}

/// The text after `start` on the one line that begins so; `None` for no or several lines.
pub(crate) fn only<'a>(lines: &[&'a str], start: &str) -> Option<&'a str> {
    let mut found = lines.iter().filter_map(|line| line.strip_prefix(start));
    let first = found.next()?;
    found.next().is_none().then_some(first.trim())
}
