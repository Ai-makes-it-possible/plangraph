//! Supersede open computed GO attempts once a fresh snapshot is pinned.
use super::*;

/// Close old row PRs only when their committed decision names this train and repository.
pub(super) fn close(
    f: &Finish,
    host: &mut dyn Host,
    slug: &str,
    current: &str,
    tip: &str,
    evidence: &Evidence,
) -> Result<(), String> {
    let pr = evidence.pr;
    let git_repo = &f.data_repo;
    let listing = git::out(
        git_repo,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/land/computed-d*-go-{pr}"),
            &format!("refs/heads/land/computed-d*-go-{pr}-*"),
        ],
    )?;
    for line in listing.lines() {
        let Some((head, reference)) = line.split_once('\t') else {
            continue;
        };
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if branch == current || !chain::full_sha(head) {
            continue;
        }
        let Some(id) = branch
            .strip_prefix("land/computed-d")
            .and_then(|value| value.split_once("-go-"))
            .map(|(id, _)| id)
            .and_then(|id| id.parse::<u64>().ok())
        else {
            continue;
        };
        git::out(git_repo, &["fetch", "--quiet", "origin", head])?;
        let parent = git::out(git_repo, &["show", "-s", "--format=%P", head])?;
        if !chain::full_sha(&parent) || parent == tip || !git::is_ancestor(git_repo, &parent, tip)?
        {
            continue;
        }
        let before = git::out(git_repo, &["show", &format!("{parent}:{DECISIONS_LOG}")])?;
        let after = git::out(git_repo, &["show", &format!("{head}:{DECISIONS_LOG}")])?;
        if owns_row(&before, &after, id, evidence) {
            finish::data::close_open_pr(host, slug, branch)?;
        }
    }
    Ok(())
}

/// Recognize a new decision from this repository and pull request on the stale branch.
fn owns_row(before: &str, after: &str, id: u64, evidence: &Evidence) -> bool {
    let pr = evidence.pr;
    let prefix = format!("| D-{id} |");
    !before.lines().any(|line| line.starts_with(&prefix))
        && after
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .any(|row| {
                row.split('|')
                    .nth(3)
                    .map(str::trim)
                    .and_then(go_statement::statement)
                    .filter(|statement| {
                        computed(statement, &evidence.repo).is_ok_and(|binding| binding.is_some())
                    })
                    .and_then(|statement| go_statement::binding(statement, &evidence.repo))
                    .is_some_and(|(row_pr, _)| row_pr == pr)
            })
}

#[cfg(test)]
#[test]
fn a_stale_branch_must_have_introduced_this_trains_go() {
    let mut e = crate::land::go_verify_tests::green();
    e.manifest = "a".repeat(64);
    let row = rows::table_row(42, "fixture", &cell(&e, &["fixture:READY".into()]));
    assert!(owns_row("", &row, 42, &e));
    assert!(!owns_row(&row, &row, 42, &e));
    let mut foreign = e;
    foreign.repo = "elsewhere/repository".into();
    assert!(!owns_row("", &row, 42, &foreign));
}
