//! The generated block in plangraph.env next to the operator's own lines.
use std::{collections::BTreeSet, io};

const START: &str = "# BEGIN plangraph host profile";
const END: &str = "# END plangraph host profile";

/// Every line of the file with whether it belongs to the generated block.
fn lines(text: &str) -> io::Result<Vec<(&str, bool)>> {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in text.split_inclusive('\n') {
        let block = match (line.trim_end_matches(['\n', '\r']), inside) {
            (START, false) => {
                inside = true;
                true
            }
            (END, true) => {
                inside = false;
                true
            }
            (START | END, _) => {
                return Err(io::Error::other("invalid host profile environment block"))
            }
            _ => inside,
        };
        lines.push((line, block));
    }
    if inside {
        return Err(io::Error::other(
            "unterminated host profile environment block",
        ));
    }
    Ok(lines)
}

/// The keys the lines of an environment file assign.
pub(super) fn assigned_keys(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with(['#', ';']))
        .filter_map(|line| line.split_once('='))
        .map(|(key, _)| key.trim().to_owned())
        .collect()
}

/// Replace the generated block and keep the operator's lines. An operator line wins: the block
/// leaves out its key, so no key stands twice.
pub(super) fn projected_env(original: &str, generated: &str) -> io::Result<String> {
    let operator: String = lines(original)?
        .into_iter()
        .filter_map(|(line, block)| (!block).then_some(line))
        .collect();
    let taken = assigned_keys(&operator);
    let defaults: String = generated
        .split_inclusive('\n')
        .filter(|line| assigned_keys(line).is_disjoint(&taken))
        .collect();
    Ok(format!("{START}\n{defaults}{END}\n{operator}"))
}

/// Refuse a new text that the program's reader refuses. The line number is that of the present
/// file where the fault is in an operator line; no value is named.
pub(super) fn readable(original: &str, projected: &str) -> io::Result<()> {
    let Err(error) = crate::env::parse(projected) else {
        return Ok(());
    };
    let present: String = lines(original)?
        .into_iter()
        .map(|(line, block)| if block { "\n" } else { line })
        .collect();
    let error = crate::env::parse(&present).err().unwrap_or(error);
    Err(io::Error::other(format!(
        "plangraph.env stays as it is, the reader refuses the new text: {error}"
    )))
}
