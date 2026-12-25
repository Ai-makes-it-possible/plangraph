//! The statements of each source.
use super::{Summary, Writer};
use crate::github_ingest::{Attempt, Commit, Pull, RefUpdate, Scope};

/// An insert that updates a row only when a stored value differs.
fn upsert(table: &str, columns: &[(&str, &str)], keys: usize) -> String {
    let names: Vec<_> = columns.iter().map(|(name, _)| *name).collect();
    let values: Vec<_> = columns
        .iter()
        .enumerate()
        .map(|(at, (_, cast))| format!("${}{cast}", at + 1))
        .collect();
    let rest = &names[keys..];
    let mine = rest
        .iter()
        .map(|name| format!("t.{name}"))
        .collect::<Vec<_>>();
    let theirs = rest
        .iter()
        .map(|name| format!("EXCLUDED.{name}"))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO {table} AS t ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}
         WHERE ROW({}) IS DISTINCT FROM ROW({})",
        names.join(", "),
        values.join(", "),
        names[..keys].join(", "),
        rest.iter()
            .map(|name| format!("{name} = EXCLUDED.{name}"))
            .collect::<Vec<_>>()
            .join(", "),
        mine.join(", "),
        theirs.join(", "),
    )
}

const TIME: &str = "::text::timestamptz";

pub(super) fn store_pulls(
    mut w: Writer,
    scope: &Scope<Pull>,
    summary: &mut Summary,
) -> Result<(), String> {
    let (schema, repo) = (w.schema, w.repo);
    let pr = upsert(
        &format!("{schema}.pr"),
        &[
            ("repo", ""),
            ("number", ""),
            ("state", ""),
            ("draft", ""),
            ("base_ref", ""),
            ("head_ref", ""),
            ("head_sha", ""),
            ("merge_sha", ""),
            ("created_at", TIME),
            ("updated_at", TIME),
            ("closed_at", TIME),
            ("merged_at", TIME),
        ],
        2,
    );
    let head = format!(
        "INSERT INTO {schema}.pr_head (repo, number, head_sha, seen_at)
         VALUES ($1, $2, $3, $4::text::timestamptz) ON CONFLICT DO NOTHING"
    );
    for row in &scope.rows {
        w.write(
            &pr,
            &[
                &repo,
                &row.number,
                &row.state,
                &row.draft,
                &row.base_ref,
                &row.head_ref,
                &row.head_sha,
                &row.merge_sha,
                &row.created_at,
                &row.updated_at,
                &row.closed_at,
                &row.merged_at,
            ],
        )?;
        w.write(&head, &[&repo, &row.number, &row.head_sha, &row.updated_at])?;
    }
    w.finish(
        "pulls",
        scope.watermark.as_deref(),
        &scope.failures,
        summary,
    )
}

pub(super) fn store_runs(
    mut w: Writer,
    scope: &Scope<Attempt>,
    summary: &mut Summary,
) -> Result<(), String> {
    let (schema, repo) = (w.schema, w.repo);
    let run = upsert(
        &format!("{schema}.ci_run"),
        &[
            ("repo", ""),
            ("run_id", ""),
            ("attempt", ""),
            ("workflow", ""),
            ("event", ""),
            ("head_sha", ""),
            ("head_branch", ""),
            ("status", ""),
            ("conclusion", ""),
            ("created_at", TIME),
            ("started_at", TIME),
            ("updated_at", TIME),
            ("selector", ""),
        ],
        3,
    );
    let job = upsert(
        &format!("{schema}.ci_job"),
        &[
            ("repo", ""),
            ("job_id", ""),
            ("run_id", ""),
            ("attempt", ""),
            ("name", ""),
            ("status", ""),
            ("conclusion", ""),
            ("started_at", TIME),
            ("completed_at", TIME),
        ],
        2,
    );
    for row in &scope.rows {
        w.write(
            &run,
            &[
                &repo,
                &row.run_id,
                &row.attempt,
                &row.workflow,
                &row.event,
                &row.head_sha,
                &row.head_branch,
                &row.status,
                &row.conclusion,
                &row.created_at,
                &row.started_at,
                &row.updated_at,
                &row.selector,
            ],
        )?;
        for found in &row.jobs {
            w.write(
                &job,
                &[
                    &repo,
                    &found.id,
                    &row.run_id,
                    &row.attempt,
                    &found.name,
                    &found.status,
                    &found.conclusion,
                    &found.started_at,
                    &found.completed_at,
                ],
            )?;
        }
        let key = format!("{}/{}", row.run_id, row.attempt);
        w.write(
            &format!(
                "DELETE FROM {schema}.ingest_pending WHERE repo=$1 AND source='runs' AND key=$2"
            ),
            &[&repo, &key],
        )?;
        w.write(
            &format!(
                "UPDATE {schema}.ingest_gap SET closed_at = now()
                 WHERE repo=$1 AND source='runs' AND scope=$2 AND closed_at IS NULL"
            ),
            &[&repo, &key],
        )?;
    }
    for failure in scope.failures.iter().filter(|f| f.scope.contains('/')) {
        w.write(
            &format!(
                "INSERT INTO {schema}.ingest_pending (repo, source, key) VALUES ($1, 'runs', $2)
                 ON CONFLICT DO NOTHING"
            ),
            &[&repo, &failure.scope],
        )?;
    }
    w.finish("runs", scope.watermark.as_deref(), &scope.failures, summary)
}

pub(super) fn store_refs(
    mut w: Writer,
    scope: &Scope<RefUpdate>,
    summary: &mut Summary,
) -> Result<(), String> {
    let (schema, repo) = (w.schema, w.repo);
    let insert = format!(
        "INSERT INTO {schema}.ref_update (repo, id, ref, before_sha, after_sha, at, kind)
         VALUES ($1, $2, $3, $4, $5, $6::text::timestamptz, $7) ON CONFLICT DO NOTHING"
    );
    for row in &scope.rows {
        w.write(
            &insert,
            &[
                &repo,
                &row.id,
                &row.name,
                &row.before,
                &row.after,
                &row.at,
                &row.kind,
            ],
        )?;
    }
    w.finish("refs", scope.watermark.as_deref(), &scope.failures, summary)
}

pub(super) fn store_commits(
    mut w: Writer,
    scope: &Scope<Commit>,
    summary: &mut Summary,
) -> Result<(), String> {
    let (schema, repo) = (w.schema, w.repo);
    let insert = format!(
        "INSERT INTO {schema}.main_commit (repo, sha, committed_at, plan_items)
         VALUES ($1, $2, $3::text::timestamptz, $4) ON CONFLICT DO NOTHING"
    );
    for row in &scope.rows {
        w.write(
            &insert,
            &[&repo, &row.sha, &row.committed_at, &row.plan_items],
        )?;
    }
    w.finish(
        "commits",
        scope.watermark.as_deref(),
        &scope.failures,
        summary,
    )
}
