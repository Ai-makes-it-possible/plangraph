//! Supersede open computed GO attempts once a fresh snapshot is pinned.
use super::*;
use std::collections::BTreeSet;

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
        let Some(parent) = row_fork(git_repo, tip, head)?.filter(|parent| parent != tip) else {
            continue;
        };
        let before = git::out(git_repo, &["show", &format!("{parent}:{DECISIONS_LOG}")])?;
        let after = git::out(git_repo, &["show", &format!("{head}:{DECISIONS_LOG}")])?;
        if owns_row(&before, &after, id, evidence) {
            finish::data::close_open_pr(host, slug, branch)?;
        }
    }
    Ok(())
}

/// Resume from a confirmed Keeper row or publish after the current train still passes its gates.
pub(super) fn publish_keeper(
    project: &str,
    cell: &str,
    evidence: &Evidence,
    read_document: impl FnOnce() -> Result<String, String>,
    revalidate: impl FnOnce() -> Result<(), String>,
    record: impl FnOnce() -> Result<u64, String>,
) -> Result<u64, String> {
    let text = read_document()?;
    if let Some(decision) = readback(&text, project, cell, evidence)? {
        return Ok(decision);
    }
    revalidate()?;
    record()
}

/// A new computed GO is revalidated before publication, and a rerun reuses its D-id.
#[cfg(test)]
#[test]
fn keeper_computed_go_publishes_after_revalidation_and_reuses_the_receipt() {
    let mut evidence = crate::land::go_verify_tests::green();
    evidence.manifest = "a".repeat(64);
    let project = evidence.repo.rsplit('/').next().unwrap();
    let statement = cell(&evidence, &[format!("{project}:READY")]);
    let revalidated = std::cell::Cell::new(false);
    let id = publish_keeper(
        project,
        &statement,
        &evidence,
        || Ok(String::new()),
        || {
            revalidated.set(true);
            Ok(())
        },
        || {
            assert!(revalidated.get());
            Ok(42)
        },
    )
    .unwrap();
    assert_eq!(id, 42);
    let reused = publish_keeper(
        project,
        &statement,
        &evidence,
        || Ok(rows::table_row(id, project, &statement)),
        || panic!("Keeper publication revalidated a confirmed row"),
        || panic!("Keeper publication allocated a second D-id"),
    )
    .unwrap();
    assert_eq!(reused, id);
}

/// Find the base of a single row commit followed only by merges from protected decisions history.
pub(super) fn row_fork(repo: &Path, tip: &str, head: &str) -> Result<Option<String>, String> {
    let history = git::out(repo, &["rev-list", "--parents", &format!("{tip}..{head}")])?;
    let outside: BTreeSet<_> = history
        .lines()
        .filter_map(|line| line.split_ascii_whitespace().next())
        .collect();
    let mut fork = None;
    for line in history.lines() {
        let mut parents = line.split_ascii_whitespace().skip(1);
        match (parents.next(), parents.next(), parents.next()) {
            (Some(base), None, None) if !outside.contains(base) && fork.is_none() => {
                fork = Some(base);
            }
            (Some(left), Some(right), None)
                if outside.contains(left) != outside.contains(right) => {}
            _ => return Ok(None),
        };
    }
    Ok(fork.map(str::to_owned))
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

/// Require a single matching row and its canonical PR and head binding on the protected branch.
pub(super) fn readback(
    text: &str,
    project: &str,
    cell: &str,
    e: &Evidence,
) -> Result<Option<u64>, String> {
    let mut found = None;
    for line in text.lines() {
        let columns = line.split('|').map(str::trim).collect::<Vec<_>>();
        let ["", id, scope, decision, ..] = columns.as_slice() else {
            continue;
        };
        if *scope != project || *decision != cell {
            continue;
        }
        let number = id
            .strip_prefix("D-")
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .ok_or("go-publish: invalid decision ID")?;
        if found.replace(number).is_some()
            || text
                .lines()
                .filter(|line| line.starts_with(&format!("| {id} |")))
                .count()
                != 1
            || !go_statement::statement(decision)
                .and_then(|s| go_statement::binding(s, &e.repo))
                .is_some_and(|(pr, head)| pr == e.pr && head == e.head)
        {
            return Err("go-publish: protected GO is ambiguous or has the wrong binding".into());
        }
    }
    Ok(found)
}
