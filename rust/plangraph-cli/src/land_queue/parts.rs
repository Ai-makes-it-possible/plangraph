//! The parts of a joined pull request: the heads it merges and adds nothing to.
use super::git;
use std::path::Path;

/// The heads `head` joins onto `tip`. Empty unless every commit of its first-parent line is a
/// merge of one more head that Git would make by itself: work of its own leaves no part.
pub(super) fn heads(repo: &Path, tip: &str, head: &str) -> Result<Vec<String>, String> {
    let range = format!("{tip}..{head}");
    let line = git::text(repo, &["rev-list", "--first-parent", "--parents", &range])?;
    let mut parts = Vec::new();
    for commit in line.lines() {
        let [commit, first, second] = commit.split_whitespace().collect::<Vec<_>>()[..] else {
            return Ok(Vec::new());
        };
        if !git::merges_to(repo, first, second, commit)? {
            return Ok(Vec::new());
        }
        // A merge of main brings no part.
        if !git::is_ancestor(repo, second, tip)? {
            parts.push(second.to_owned());
        }
    }
    Ok(parts)
}
