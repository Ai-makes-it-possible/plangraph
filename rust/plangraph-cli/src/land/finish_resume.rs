//! Where an earlier `land-train finish` of the same train stopped: a GO row already on the data
//! repository's main, a pushed row branch whose PR did not merge, or keys already closed. A rerun
//! continues from there or resumes from the active GO in the Keeper.
use super::{close, git, keeper, row, Finish, Host, Landed, BASE};
use crate::decision_ledger::{self, DecisionLog};
use crate::land::finish_row::{Go, DECISIONS_LOG};
use crate::land::go_statement;
use regex::Regex;
use std::{collections::BTreeSet, path::Path};

/// How far the GO row of the train got.
pub(super) enum Stage {
    /// No row yet, or the pushed row's D-id was taken on main (`stale`: that D-id and branch):
    /// this run writes the row with a fresh D-id.
    New {
        table_row: String,
        line: String,
        stale: Option<(u64, String)>,
    },
    /// An earlier run pushed the row on `branch` (at `head`); its PR is still to merge.
    Pushed { branch: String, head: String },
    /// The row is on the data repository's main.
    Merged,
}

impl Stage {
    pub(super) fn word(&self) -> String {
        match self {
            Stage::New { stale: None, .. } => "new row".into(),
            Stage::New {
                stale: Some((id, branch)),
                ..
            } => format!("new row: D-{id} of {branch} is taken on {BASE}"),
            Stage::Pushed { branch, .. } => format!("row pushed on {branch}, PR not merged"),
            Stage::Merged => format!("row already on {BASE}"),
        }
    }
}

/// Resume an active Git GO or prepare a new row after checking protected main for retirement.
pub(super) fn log_stage(
    f: &Finish,
    host: &mut dyn Host,
    landed: &Landed,
    log: &str,
    changelog: &str,
) -> Result<(u64, String, Stage), String> {
    let parsed = DecisionLog::parse(log)?;
    let retired = parsed.authorization_retired();
    if let Some((decision, cell)) = find_visible_row(&parsed, &retired, f.pr, landed)? {
        return Ok((decision, cell, Stage::Merged));
    }
    let pending = pushed_row(host, &f.data_repo, f.pr, landed)?;
    let mut floor = 1;
    let stale = if let Pending::Usable(decision, cell, stage) = pending {
        refuse_retired_cell(&parsed, &retired, landed, &cell)?;
        match stage {
            Stage::Pushed { branch, .. } if taken(log, changelog, decision) => {
                Some((decision, branch))
            }
            Stage::Pushed { .. } if retired.contains(&decision) => {
                return Err(format!("D-{decision} is withdrawn or superseded"));
            }
            stage => return Ok((decision, cell, stage)),
        }
    } else {
        if let Pending::Malformed(id) = pending {
            if retired.contains(&id) {
                return Err(format!("D-{id} is withdrawn or superseded"));
            }
            floor = id
                .checked_add(1)
                .ok_or("pending GO branch exhausted the decision ID range")?;
        }
        None
    };
    let time = host.time();
    let go = landed.go(f, &time);
    let cell = row::go_cell(&go);
    refuse_retired_cell(&parsed, &retired, landed, &cell)?;
    let decision = row::next_decision(&[log, changelog]).max(floor);
    let stage = Stage::New {
        table_row: row::table_row(decision, &landed.project, &cell),
        line: row::changelog_line(decision, &landed.project, &go),
        stale,
    };
    Ok((decision, cell, stage))
}

/// Refuse to publish approval for the same PR, head, merge and CI run as a retired GO.
fn refuse_retired_cell(
    log: &DecisionLog<'_>,
    retired: &BTreeSet<u64>,
    landed: &Landed,
    cell: &str,
) -> Result<(), String> {
    if retired.is_empty() {
        return Ok(());
    }
    let Some(approval) = go_statement::finished_approval(cell, &landed.slug) else {
        return Ok(());
    };
    let logical = pg_worker_core::review_split::decision_segments(log.raw()).map(|(line, _)| line);
    for line in log.raw().lines().chain(logical) {
        let Some((id, scope)) = decision_ledger::row_cells(line) else {
            continue;
        };
        let Ok(id) = id.parse() else {
            continue;
        };
        if retired.contains(&id)
            && (scope == landed.project || scope == landed.slug)
            && line
                .split('|')
                .nth(3)
                .and_then(|old| go_statement::finished_approval(old.trim(), &landed.slug))
                .as_ref()
                == Some(&approval)
        {
            return Err(format!("D-{id} is withdrawn or superseded"));
        }
    }
    Ok(())
}

/// A malformed draft reserves its branch number but supplies no approval or close authority.
enum Pending {
    Absent,
    Malformed(u64),
    Usable(u64, String, Stage),
}

/// Check the physical reader's merge restriction before selecting a visible proof.
fn find_visible_row(
    log: &DecisionLog<'_>,
    retired: &BTreeSet<u64>,
    pr: u64,
    landed: &Landed,
) -> Result<Option<(u64, String)>, String> {
    let legacy_retired = log.legacy_retired();
    find_row(
        log.physical_unretired(&legacy_retired)
            .map(|(line, _)| line),
        pr,
        landed,
    )?;
    find_row(log.active_physical(retired), pr, landed)
}

/// Prefer a literal GO over a mapped GO and require proof of the verified merge.
pub(super) fn find_row<'a>(
    lines: impl Iterator<Item = &'a str>,
    pr: u64,
    landed: &Landed,
) -> Result<Option<(u64, String)>, String> {
    let row =
        lines
            .filter_map(|line| {
                let mut cells = line.strip_prefix("| D-")?.split('|').map(str::trim);
                let id = cells.next()?.parse().ok()?;
                let scope = cells.next()?;
                if scope != landed.project && scope != landed.slug {
                    return None;
                }
                let cell = cells.next()?;
                let statement = go_statement::statement(cell)?;
                let (recorded_pr, recorded_head) = go_statement::binding(statement, &landed.slug)?;
                (recorded_pr == pr && landed.aliases.same(&recorded_head, &landed.head))
                    .then_some((id, cell, statement, recorded_head != landed.head))
            })
            .min_by_key(|&(_, _, _, mapped)| mapped);
    row.map(|(id, cell, statement, _)| {
        let merge = &landed.merge;
        if go_statement::merge_proof(statement)
            .is_none_or(|(_, recorded_merge, _)| recorded_merge != merge)
        {
            return Err(format!(
                "PR #{pr}: saved GO row merge mismatch in D-{id} (expected {merge})"
            ));
        }
        Ok((id, cell.to_owned()))
    })
    .transpose()
}

/// The newest `land/d<n>-go-<pr>` branch on the data repository's origin and its commit, with the
/// row it carries for the exact PR head and merge.
fn pushed_row(
    host: &mut dyn Host,
    data_repo: &Path,
    pr: u64,
    landed: &Landed,
) -> Result<Pending, String> {
    let refs = host.run(git(data_repo, &["ls-remote", "--heads", "origin"]))?;
    let name = Regex::new(&format!(r"^refs/heads/(land/d(\d+)-go-{pr})$")).expect("static regex");
    let newest = refs
        .lines()
        .filter_map(|line| {
            let (sha, reference) = line.split_once('\t')?;
            let found = name.captures(reference.trim())?;
            Some((
                found[2].parse::<u64>().ok()?,
                found[1].to_owned(),
                sha.trim().to_owned(),
            ))
        })
        .max_by_key(|(id, _, _)| *id);
    let Some((id, branch, sha)) = newest else {
        return Ok(Pending::Absent);
    };
    host.run(git(data_repo, &["fetch", "-q", "origin", &branch]))?;
    let kind = host.run(git(
        data_repo,
        &[
            "ls-tree",
            "--format=%(objecttype)",
            &sha,
            "--",
            DECISIONS_LOG,
        ],
    ))?;
    if kind.trim() != "blob" {
        return Ok(Pending::Malformed(id));
    }
    let log = host.run(git(data_repo, &["show", &format!("{sha}:{DECISIONS_LOG}")]))?;
    let Ok(log) = DecisionLog::parse(&log) else {
        return Ok(Pending::Malformed(id));
    };
    let retired = log.authorization_retired();
    let Some((decision, cell)) = find_visible_row(&log, &retired, pr, landed)? else {
        if find_row(
            log.physical_unretired(&retired).map(|(line, _)| line),
            pr,
            landed,
        )?
        .is_some_and(|(decision, _)| decision == id)
        {
            let occurrences = log
                .raw()
                .lines()
                .filter(|line| {
                    decision_ledger::row_cells(line)
                        .and_then(|(candidate, _)| candidate.parse::<u64>().ok())
                        == Some(id)
                })
                .count();
            if occurrences == 1 {
                return Ok(Pending::Malformed(id));
            }
        }
        return Err(format!(
            "{branch} carries no GO row for #{pr} at {}: remove it or finish by hand",
            landed.head
        ));
    };
    Ok(Pending::Usable(
        decision,
        cell,
        Stage::Pushed { branch, head: sha },
    ))
}

/// Whether the decisions log or changelog on main already holds decision `id` (the pushed row
/// itself is not on main, so any holder is another row).
fn taken(log: &str, changelog: &str, id: u64) -> bool {
    let row = format!("| D-{id} |");
    let line = format!("- D-{id}:");
    log.lines().any(|l| l.starts_with(&row)) || changelog.lines().any(|l| l.starts_with(&line))
}

/// Whether the deploy-evidence principal sees a key that no longer needs evidence.
pub(super) fn key_done(f: &Finish, host: &mut dyn Host, key: &str) -> Result<bool, String> {
    let shown = host.run(keeper(&f.keeper_l1, &["show", key]))?;
    let state = Regex::new(r"(?m)^state (\w+)").expect("static regex");
    let found = state
        .captures(&shown)
        .ok_or_else(|| format!("keeper show {key}: no state line"))?;
    Ok(matches!(&found[1], "done" | "cancelled"))
}

/// Finish an exact merged train using the append-only Keeper decision document.
pub(in super::super) fn finish_keeper(
    f: &Finish,
    host: &mut dyn Host,
    document: impl FnOnce() -> Result<String, String>,
    record: impl FnOnce(&str, &str, &str) -> Result<decision_ledger::Recorded, String>,
) -> Result<Vec<String>, String> {
    let landed = super::read_landed(f, host, false)?;
    let text = document()?;
    let log = DecisionLog::parse(&text)?;
    let retired = log.authorization_retired();
    let found = find_visible_row(&log, &retired, f.pr, &landed)?;
    let cell = found
        .as_ref()
        .map(|(_, cell)| cell.clone())
        .unwrap_or_else(|| row::go_cell(&landed.go(f, &host.time())));
    let id = found.as_ref().map(|(id, _)| *id);
    if id.is_none() {
        refuse_retired_cell(&log, &retired, &landed, &cell)?;
    }
    let blocked = close::check_go(f, host, &landed, id, &cell)?;
    if !f.apply {
        return Ok(vec![
            id.map_or_else(
                || format!("DRY-RUN GO #{} via Keeper", f.pr),
                |id| format!("DRY-RUN D-{id} GO #{} already in the Keeper", f.pr),
            ),
            format!("cell: {cell}"),
            blocked.map_or_else(
                || "go-row check: accept".into(),
                |reason| format!("apply blocked: {reason}"),
            ),
        ]);
    }
    let lines = if let Some(id) = id {
        vec![format!("D-{id} GO #{} already in the Keeper", f.pr)]
    } else {
        let saved = record(&landed.project, &f.by, &cell)?;
        if retired.contains(&saved.id) {
            return Err(format!("D-{} is withdrawn or superseded", saved.id));
        }
        vec![format!("D-{} in the Keeper seq {}", saved.id, saved.seq)]
    };
    close::record_and_close(f, host, &landed.project, &landed.keys, lines)
}

impl Landed {
    /// Build the same GO cell for either publication source.
    pub(super) fn go<'a>(&'a self, f: &'a Finish, time: &'a str) -> Go<'a> {
        Go {
            pr: f.pr,
            head: &self.head,
            merge: &self.merge,
            ci_run: self.run,
            keys: &self.keys,
            note: f.note.as_deref(),
            migration: self.migration,
            by: &f.by,
            time,
        }
    }
}
