//! Compare canonical and older Keeper write scopes.
use crate::review_split::valid_diff_path;
use std::borrow::Cow;

/// Use the worker's repository path rules and collapse aliases in slash-delimited scopes.
pub fn normalized(path: &str) -> Option<Cow<'_, str>> {
    if !valid_diff_path(path) {
        return None;
    }
    let relative = repo_relative(path);
    let normalized = if relative
        .split('/')
        .any(|part| part.is_empty() || part == ".")
    {
        Cow::Owned(
            relative
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".")
                .collect::<Vec<_>>()
                .join("/"),
        )
    } else {
        Cow::Borrowed(relative)
    };
    (!normalized.trim().is_empty() && (normalized == path || valid_diff_path(&normalized)))
        .then_some(normalized)
}

/// Old keeper notes and run records can carry noncanonical or invalid paths.
pub fn overlaps(a: &str, b: &str) -> bool {
    match (normalized(a), normalized(b)) {
        (Some(a), Some(b)) => paths_overlap(&a, &b),
        _ => true, // A scope we cannot interpret is unsafe to share with another writer.
    }
}
pub fn repo_relative(path: &str) -> &str {
    path.trim_start_matches("./").trim_end_matches('/')
}

/// Compare files and module directories on slash-delimited repository path boundaries.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (repo_relative(a), repo_relative(b));
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}
