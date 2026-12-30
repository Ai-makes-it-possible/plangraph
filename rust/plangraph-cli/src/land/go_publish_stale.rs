//! Supersede open computed GO attempts once a fresh snapshot is pinned.
use super::*;
use crate::decision_ledger::{physical_body, DecisionLog};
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
    let listing = data_origin(
        git_repo,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/land/computed-d*-go-{pr}"),
            &format!("refs/heads/land/computed-d*-go-{pr}-*"),
        ],
        DATA_GIT_TIMEOUT,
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
        data_origin(
            git_repo,
            &["fetch", "--quiet", "origin", head],
            DATA_GIT_TIMEOUT,
        )?;
        let Some(parent) = row_fork(git_repo, tip, head)?.filter(|parent| parent != tip) else {
            continue;
        };
        let before = historical_log(git_repo, &parent)?;
        let after = historical_log(git_repo, head)?;
        if before
            .as_deref()
            .zip(after.as_deref())
            .is_some_and(|(before, after)| owns_row(before, after, id, evidence))
        {
            finish::data::close_open_pr(host, slug, branch)?;
        }
    }
    Ok(())
}

/// A missing or invalid historical document cannot establish ownership of an old row PR.
fn historical_log(repo: &Path, commit: &str) -> Result<Option<String>, String> {
    if git::out(
        repo,
        &[
            "ls-tree",
            "--format=%(objecttype)",
            commit,
            "--",
            DECISIONS_LOG,
        ],
    )? != "blob"
    {
        return Ok(None);
    }
    let bytes = git::bytes(
        repo,
        &["cat-file", "blob", &format!("{commit}:{DECISIONS_LOG}")],
    )?;
    Ok(String::from_utf8(bytes).ok())
}

/// Reuse an active Keeper row or revalidate before publishing and checking the receipt.
pub(super) fn publish_keeper(
    project: &str,
    cell: &str,
    evidence: &Evidence,
    read_document: impl FnOnce() -> Result<String, String>,
    revalidate: impl FnOnce() -> Result<(), String>,
    record: impl FnOnce() -> Result<u64, String>,
) -> Result<u64, String> {
    let text = read_document()?;
    let log = DecisionLog::parse(&text)?;
    let retired = log.retired();
    let historical = log.legacy_retired();
    if let Some(decision) = find_go(&log, &retired, &historical, project, cell, evidence)? {
        return Ok(decision);
    }
    revalidate()?;
    let decision = record()?;
    if log.authorization_retired().contains(&decision) {
        return Err(format!("D-{decision} is withdrawn or superseded"));
    }
    Ok(decision)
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

/// Both a matching retired row and a retired receipt from Keeper refuse publication.
#[cfg(test)]
#[test]
fn keeper_computed_go_rerun_refuses_the_withdrawn_receipt() {
    let mut evidence = crate::land::go_verify_tests::green();
    evidence.manifest = "a".repeat(64);
    let project = evidence.repo.rsplit('/').next().unwrap();
    let statement = cell(&evidence, &[format!("{project}:READY")]);
    let withdrawn = format!("| D-44 | {project} | Withdraws D-41 and D-42. |");
    for has_row in [true, false] {
        let text = if has_row {
            format!("{}\n{withdrawn}", rows::table_row(42, project, &statement))
        } else {
            withdrawn.clone()
        };
        let revalidated = std::cell::Cell::new(false);
        let result = publish_keeper(
            project,
            &statement,
            &evidence,
            || Ok(text),
            || {
                revalidated.set(true);
                Ok(())
            },
            || {
                assert!(!has_row && revalidated.get());
                Ok(42)
            },
        );
        assert_eq!(result.unwrap_err(), "D-42 is withdrawn or superseded");
        assert_eq!(revalidated.get(), !has_row);
    }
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
    // A malformed historical branch cannot prove which PR it owns. The verified
    // current tip is checked independently before publication.
    let (Ok(before), Ok(after)) = (DecisionLog::parse(before), DecisionLog::parse(after)) else {
        return false;
    };
    let pr = evidence.pr;
    let prefix = format!("| D-{id} |");
    occurrences(before.raw(), id) == 0
        && occurrences(after.raw(), id) == 1
        && after
            .visible_physical()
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

/// Count reservations independently of visibility, using the canonical numeric decision ID.
fn occurrences(text: &str, number: u64) -> usize {
    pg_worker_core::review_split::decision_segments(text)
        .filter(|(line, _)| {
            crate::decision_ledger::row_cells(line)
                .is_some_and(|(id, _)| id.parse::<u64>() == Ok(number))
        })
        .count()
}

#[cfg(test)]
#[test]
fn a_stale_branch_must_have_introduced_this_trains_go() {
    let mut e = crate::land::go_verify_tests::green();
    e.manifest = "a".repeat(64);
    let row = rows::table_row(42, "fixture", &cell(&e, &["fixture:READY".into()]));
    let empty = "";
    assert!(owns_row(empty, &row, 42, &e));
    assert!(owns_row(empty, &format!("preface\r\n{row}\r\n"), 42, &e));
    assert!(!owns_row(empty, &format!("preface\u{2028}{row}\n"), 42, &e));
    assert!(!owns_row(&row, &row, 42, &e));
    assert!(!owns_row(&format!("~~~\n{row}\n~~~"), &row, 42, &e));
    assert!(!owns_row(
        &format!("~~~\n{}\n~~~", row.replacen("D-42", "D-042", 1)),
        &row,
        42,
        &e
    ));
    assert!(!owns_row("~~~\n", &row, 42, &e));
    assert!(!owns_row(empty, &format!("~~~\n{row}"), 42, &e));
    let mut foreign = e;
    foreign.repo = "elsewhere/repository".into();
    assert!(!owns_row(empty, &row, 42, &foreign));
}

/// A logical-line fragment cannot stand in for a published Git row.
#[cfg(test)]
#[test]
fn computed_go_readback_requires_a_physical_row() {
    let mut e = crate::land::go_verify_tests::green();
    e.manifest = "a".repeat(64);
    let statement = cell(&e, &["fixture:READY".into()]);
    let row = rows::table_row(42, "fixture", &statement);
    for separator in ['\u{2028}', '\u{85}', '\r'] {
        let text = format!("Prose{separator}{row}\n");
        assert_eq!(readback(&text, "fixture", &statement, &e).unwrap(), None);
    }
    let text = format!("Prose\r\n{row}\r\n");
    assert_eq!(
        readback(&text, "fixture", &statement, &e).unwrap(),
        Some(42)
    );
    let why = format!("{row} fixture | First\u{2028}Second |\r\n");
    assert_eq!(readback(&why, "fixture", &statement, &e).unwrap(), Some(42));
}

/// Reuse an unquoted active row and refuse to publish an identical retired GO.
pub(super) fn readback(
    text: &str,
    project: &str,
    cell: &str,
    e: &Evidence,
) -> Result<Option<u64>, String> {
    let log = DecisionLog::parse(text)?;
    find_go(
        &log,
        &log.retired(),
        &log.legacy_retired(),
        project,
        cell,
        e,
    )
}

/// Extract a matching GO candidate's ID and exact decision cell.
fn exact_go<'a>(line: &'a str, project: &str, cell: &str) -> Option<(&'a str, &'a str)> {
    let mut columns = line.split('|').map(str::trim);
    if !columns.next()?.is_empty() {
        return None;
    }
    let id = columns.next()?;
    let scope = columns.next()?;
    let decision = columns.next()?;
    (scope == project && decision == cell).then_some((id, decision))
}

/// Find a live GO while retaining physical reservations and both retirement checks.
fn find_go(
    log: &DecisionLog<'_>,
    retired: &BTreeSet<u64>,
    historical: &BTreeSet<u64>,
    project: &str,
    cell: &str,
    e: &Evidence,
) -> Result<Option<u64>, String> {
    let mut found = None;
    let mut withdrawn = None;
    let legacy_logical = log.legacy_logical_retired();
    for (physical, visible) in log.physical_lines() {
        let Some((id, decision)) = exact_go(physical_body(physical), project, cell) else {
            continue;
        };
        let number = id
            .strip_prefix("D-")
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .ok_or("go-publish: invalid decision ID")?;
        if retired.contains(&number) != historical.contains(&number)
            || (legacy_logical.contains(&number) && !retired.contains(&number))
        {
            return Err(format!(
                "D-{number} is withdrawn or superseded in one decision view"
            ));
        }
        if retired.contains(&number) {
            withdrawn.get_or_insert(number);
            continue;
        }
        if !visible {
            return Err(
                "go-publish: matching physical GO is not visible in the validated log".into(),
            );
        }
        if found.replace(number).is_some()
            || occurrences(log.raw(), number) != 1
            || !go_statement::statement(decision)
                .and_then(|s| go_statement::binding(s, &e.repo))
                .is_some_and(|(pr, head)| pr == e.pr && head == e.head)
        {
            return Err("go-publish: protected GO is ambiguous or has the wrong binding".into());
        }
    }
    match (found, withdrawn) {
        (None, Some(id)) => Err(format!("D-{id} is withdrawn or superseded")),
        (found, _) => Ok(found),
    }
}
