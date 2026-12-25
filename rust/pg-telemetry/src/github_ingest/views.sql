-- `gap` flags a row whose sources have an open gap; NULL means the data cannot prove the number.

-- A batch part counts as landed only through the batch tools' recorded part pull request and head.
CREATE OR REPLACE VIEW {schema}.v_pr_lead_time AS
SELECT p.repo, p.number, p.base_ref, p.created_at, b.batch_pr,
       COALESCE(p.merged_at, b.merged_at) AS landed_at,
       EXTRACT(EPOCH FROM COALESCE(p.merged_at, b.merged_at) - p.created_at)::float8 AS lead_seconds,
       EXISTS (SELECT 1 FROM {schema}.ingest_gap g
               WHERE g.repo = p.repo AND g.source = 'pulls' AND g.closed_at IS NULL) AS gap
FROM {schema}.pr p
LEFT JOIN LATERAL (
    SELECT bp.number AS batch_pr, bp.merged_at
    FROM {schema}.batch_part l
    JOIN {schema}.pr bp ON bp.repo = l.repo AND bp.number = l.batch_pr
    WHERE l.repo = p.repo AND l.part_pr = p.number AND l.part_head = p.head_sha
      AND bp.merged_at IS NOT NULL
    ORDER BY bp.merged_at LIMIT 1
) b ON true
WHERE p.state = 'closed';

-- From the first green pull request run of the merged head to the merge.
CREATE OR REPLACE VIEW {schema}.v_wait_after_green AS
SELECT p.repo, p.number, p.head_sha, p.merged_at, g.green_at,
       EXTRACT(EPOCH FROM p.merged_at - g.green_at)::float8 AS wait_seconds,
       EXISTS (SELECT 1 FROM {schema}.ingest_gap x
               WHERE x.repo = p.repo AND x.source IN ('pulls', 'runs')
                 AND x.closed_at IS NULL) AS gap
FROM {schema}.pr p
LEFT JOIN LATERAL (
    SELECT min(r.updated_at) AS green_at FROM {schema}.ci_run r
    WHERE r.repo = p.repo AND r.head_sha = p.head_sha AND r.event = 'pull_request'
      AND r.workflow = '.github/workflows/tests.yml' AND r.conclusion = 'success'
      AND r.updated_at <= p.merged_at
) g ON true
WHERE p.merged_at IS NOT NULL;

-- A cancellation is superseded only when a newer run of the same branch and event existed by then.
CREATE OR REPLACE VIEW {schema}.v_ci_cost AS
SELECT c.repo, c.day, c.outcome, c.cause, count(*) AS jobs,
       (sum(c.seconds) / 3600)::float8 AS job_hours,
       count(*) FILTER (WHERE c.seconds IS NULL) AS unknown,
       EXISTS (SELECT 1 FROM {schema}.ingest_gap g
               WHERE g.repo = c.repo AND g.source = 'runs' AND g.closed_at IS NULL) AS gap
FROM (
    SELECT j.repo, (COALESCE(j.completed_at, r.updated_at) AT TIME ZONE 'UTC')::date AS day,
           COALESCE(j.conclusion, 'unknown') AS outcome,
           CASE WHEN j.conclusion IS DISTINCT FROM 'cancelled' THEN NULL
                WHEN r.head_branch <> '' AND EXISTS (
                    SELECT 1 FROM {schema}.ci_run n
                    WHERE n.repo = r.repo AND n.workflow = r.workflow AND n.event = r.event
                      AND n.head_branch = r.head_branch AND n.created_at > r.created_at
                      AND n.created_at <= j.completed_at) THEN 'superseded'
                ELSE 'unknown' END AS cause,
           CASE WHEN j.completed_at >= j.started_at
                THEN EXTRACT(EPOCH FROM j.completed_at - j.started_at) END AS seconds
    FROM {schema}.ci_job j
    JOIN {schema}.ci_run r ON r.repo = j.repo AND r.run_id = j.run_id AND r.attempt = j.attempt
    WHERE j.status = 'completed' AND j.conclusion IS DISTINCT FROM 'skipped'
) c
GROUP BY c.repo, c.day, c.outcome, c.cause;

-- Three numbers per pull request: heads observed, heads that went red, and reruns.
CREATE OR REPLACE VIEW {schema}.v_fix_rounds AS
SELECT p.repo, p.number,
       count(*) AS heads_observed,
       count(*) FILTER (WHERE x.red > 0) AS red_heads,
       sum(x.reruns)::bigint AS reruns,
       count(*) FILTER (WHERE x.runs = 0) AS heads_without_run,
       EXISTS (SELECT 1 FROM {schema}.ingest_gap g
               WHERE g.repo = p.repo AND g.source IN ('pulls', 'runs')
                 AND g.closed_at IS NULL) AS gap
FROM {schema}.pr p
JOIN {schema}.pr_head h ON h.repo = p.repo AND h.number = p.number
CROSS JOIN LATERAL (
    SELECT count(*) AS runs,
           count(*) FILTER (WHERE r.conclusion = 'failure') AS red,
           count(*) FILTER (WHERE r.attempt > 1) AS reruns
    FROM {schema}.ci_run r
    WHERE r.repo = h.repo AND r.head_sha = h.head_sha AND r.event = 'pull_request'
      AND r.workflow = '.github/workflows/tests.yml'
) x
GROUP BY p.repo, p.number;

-- Each update of main with the latest attempt of its push run; `red` is NULL without a result.
CREATE OR REPLACE VIEW {schema}.v_red_main AS
SELECT u.repo, u.id, u.at, u.after_sha, u.kind, r.run_id, r.attempt, r.conclusion,
       CASE WHEN r.conclusion IN ('success', 'failure', 'timed_out', 'startup_failure')
            THEN r.conclusion <> 'success' END AS red,
       EXISTS (SELECT 1 FROM {schema}.ingest_gap g
               WHERE g.repo = u.repo AND g.source IN ('refs', 'runs')
                 AND g.closed_at IS NULL) AS gap
FROM {schema}.ref_update u
LEFT JOIN LATERAL (
    SELECT c.run_id, c.attempt, c.conclusion FROM {schema}.ci_run c
    WHERE c.repo = u.repo AND c.head_sha = u.after_sha AND c.event = 'push'
      AND c.workflow = '.github/workflows/tests.yml'
    ORDER BY c.run_id DESC, c.attempt DESC LIMIT 1
) r ON true
WHERE u.ref = 'refs/heads/main';

-- What each source has read and what it could not: the flag behind every other view.
CREATE OR REPLACE VIEW {schema}.v_coverage AS
SELECT s.repo, s.source, max(s.watermark) AS watermark,
       sum(s.open_gaps)::bigint AS open_gaps, sum(s.unknown)::bigint AS unknown
FROM (
    SELECT repo, source, watermark, 0 AS open_gaps, 0 AS unknown FROM {schema}.ingest_cursor
    UNION ALL
    SELECT repo, source, NULL, 1, 0 FROM {schema}.ingest_gap WHERE closed_at IS NULL
    UNION ALL
    SELECT repo, source, NULL, 0, 1 FROM {schema}.ingest_pending
    UNION ALL
    SELECT repo, 'selector', NULL, 0, 1 FROM {schema}.ci_run
    WHERE workflow = '.github/workflows/tests.yml' AND status = 'completed' AND selector IS NULL
    UNION ALL
    SELECT repo, 'batch_part', NULL, 0, 1 FROM {schema}.v_pr_lead_time WHERE lead_seconds IS NULL
) s
GROUP BY s.repo, s.source;
