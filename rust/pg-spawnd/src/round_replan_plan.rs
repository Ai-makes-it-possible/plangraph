//! Select the planning leg and group the counted files into bounded slices.
use super::{FileChange, Leg};
use crate::{errors::ToolError, placement::parameter};

/// The strongest available planning leg; the name decides a tie so the choice is stable.
pub(crate) fn strongest_leg(legs: &[Leg]) -> Option<&Leg> {
    legs.iter()
        .filter(|l| l.planning && l.available)
        .max_by(|a, b| {
            a.intelligence
                .total_cmp(&b.intelligence)
                .then_with(|| b.name.cmp(&a.name))
        })
}

fn generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "Cargo.lock"
        || name.ends_with(".lock")
        || name.contains(".generated.")
        || name.contains("_generated.")
        || path.split('/').any(|part| part == "generated")
}

/// Changed files that count toward the slice size.
pub(crate) fn counted(files: &[FileChange]) -> Vec<FileChange> {
    let mut kept: Vec<_> = files
        .iter()
        .filter(|f| !generated(&f.path))
        .cloned()
        .collect();
    kept.sort_by(|a, b| a.path.cmp(&b.path));
    kept
}

/// Greedy grouping by path order: a group closes before it would pass `target` lines; a file
/// above the target stands alone.
#[cfg(test)]
pub(crate) fn group_files(files: &[FileChange], target: u64) -> Vec<Vec<String>> {
    let (mut groups, mut current, mut lines) = (vec![], vec![], 0u64);
    for file in files {
        if !current.is_empty() && lines + file.lines > target {
            groups.push(std::mem::take(&mut current));
            lines = 0;
        }
        current.push(file.path.clone());
        lines += file.lines;
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// The Keeper folds a slice's unknown fields into its note and refuses a note over this cap.
const KEEPER_NOTE_CAP: usize = 2000;

/// Characters of the note the Keeper builds from the `files` and `slice_parent` fields: one
/// `name: value` line per field in name order, lists rendered as JSON with `", "` separators.
fn folded_note_len(files: &[String], parent: &str) -> usize {
    let list: usize = files
        .iter()
        .map(|f| serde_json::to_string(f).map_or(0, |s| s.chars().count()))
        .sum::<usize>()
        + 2 * files.len().saturating_sub(1)
        + 2;
    "files: ".len() + list + "\nslice_parent: ".len() + parent.chars().count()
}

/// Split each planned group, in order, into slices whose folded note fits the Keeper cap, so no
/// slice is refused at define time. A single path that cannot fit refuses the plan.
pub(crate) fn fit_keeper_note(
    groups: Vec<Vec<String>>,
    parent: &str,
) -> Result<Vec<Vec<String>>, ToolError> {
    let mut fitted = Vec::new();
    for group in groups {
        let mut current: Vec<String> = Vec::new();
        for path in group {
            current.push(path);
            if folded_note_len(&current, parent) > KEEPER_NOTE_CAP {
                let last = current.pop().unwrap();
                if current.is_empty() {
                    return Err(parameter(format!(
                        "replan_plan_invalid: path {last} exceeds the keeper note cap of {KEEPER_NOTE_CAP} characters"
                    )));
                }
                fitted.push(std::mem::replace(&mut current, vec![last]));
                if folded_note_len(&current, parent) > KEEPER_NOTE_CAP {
                    return Err(parameter(format!(
                        "replan_plan_invalid: path {} exceeds the keeper note cap of {KEEPER_NOTE_CAP} characters",
                        current[0]
                    )));
                }
            }
        }
        fitted.push(current);
    }
    Ok(fitted)
}

/// Identify shared test entry points whose changes must land in their own slices.
pub(crate) fn shared_test_runner(path: &str) -> bool {
    matches!(
        path,
        ".github/workflows/tests.yml"
            | "pyproject.toml"
            | "rust/.config/nextest.toml"
            | "tests/conftest.py"
            | "tools/affected_tests.py"
            | "rust/plangraph-cli/src/ci_select/mod.rs"
            | "tools/pgtest.py"
            | "tools/preflight.py"
    )
}
