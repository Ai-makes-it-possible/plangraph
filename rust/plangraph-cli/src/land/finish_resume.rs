//! Where an earlier `land-train finish` of the same train stopped: a GO row already on the data
//! repository's main, a pushed row branch whose PR did not merge, or keys already closed. A rerun
//! continues from there or resumes from the active GO in the Keeper.
use super::{close, git, keeper, row, Finish, Host, Landed, BASE};
use crate::decision_ledger;
use crate::land::finish_row::{Go, DECISIONS_LOG};
use crate::land::go_statement;
use regex::Regex;
use std::path::Path;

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
        if !statement
            .split_once(" merged as ")
            .is_some_and(|(_, proof)| proof.starts_with(&format!("{merge} (CI ")))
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
pub(super) fn pushed_row(
    host: &mut dyn Host,
    data_repo: &Path,
    pr: u64,
    landed: &Landed,
) -> Result<Option<(u64, String, Stage)>, String> {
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
    let Some((_, branch, sha)) = newest else {
        return Ok(None);
    };
    host.run(git(data_repo, &["fetch", "-q", "origin", &branch]))?;
    let log = host.run(git(data_repo, &["show", &format!("{sha}:{DECISIONS_LOG}")]))?;
    let retired = decision_ledger::retired_ids(&log);
    let (decision, cell) = find_row(decision_ledger::active_lines(&log, &retired), pr, landed)?
        .ok_or_else(|| {
            format!(
                "{branch} carries no GO row for #{pr} at {}: remove it or finish by hand",
                landed.head
            )
        })?;
    Ok(Some((decision, cell, Stage::Pushed { branch, head: sha })))
}

/// Whether the decisions log or changelog on main already holds decision `id` (the pushed row
/// itself is not on main, so any holder is another row).
pub(super) fn taken(log: &str, changelog: &str, id: u64) -> bool {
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
    let retired = decision_ledger::retired_ids(&text);
    let found = find_row(
        decision_ledger::active_lines(&text, &retired),
        f.pr,
        &landed,
    )?;
    let cell = found
        .as_ref()
        .map(|(_, cell)| cell.clone())
        .unwrap_or_else(|| row::go_cell(&landed.go(f, &host.time())));
    let id = found.as_ref().map(|(id, _)| *id);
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
