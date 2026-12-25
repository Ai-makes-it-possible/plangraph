-- Applied by the owner of the schema; `{schema}` is the validated, quoted schema name.
CREATE SCHEMA IF NOT EXISTS {schema};

CREATE TABLE IF NOT EXISTS {schema}.pr (
    repo text NOT NULL,
    number bigint NOT NULL,
    state text NOT NULL,
    draft boolean NOT NULL,
    base_ref text NOT NULL,
    head_ref text NOT NULL,
    head_sha text NOT NULL,
    merge_sha text,
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    closed_at timestamptz,
    merged_at timestamptz,
    PRIMARY KEY (repo, number)
);

CREATE TABLE IF NOT EXISTS {schema}.pr_head (
    repo text NOT NULL,
    number bigint NOT NULL,
    head_sha text NOT NULL,
    seen_at timestamptz NOT NULL,
    PRIMARY KEY (repo, number, head_sha)
);

CREATE TABLE IF NOT EXISTS {schema}.ci_run (
    repo text NOT NULL,
    run_id bigint NOT NULL,
    attempt integer NOT NULL,
    workflow text NOT NULL,
    event text NOT NULL,
    head_sha text NOT NULL,
    head_branch text NOT NULL,
    status text NOT NULL,
    conclusion text,
    created_at timestamptz NOT NULL,
    started_at timestamptz,
    updated_at timestamptz NOT NULL,
    selector text,
    PRIMARY KEY (repo, run_id, attempt)
);

CREATE TABLE IF NOT EXISTS {schema}.ci_job (
    repo text NOT NULL,
    job_id bigint NOT NULL,
    run_id bigint NOT NULL,
    attempt integer NOT NULL,
    name text NOT NULL,
    status text NOT NULL,
    conclusion text,
    started_at timestamptz,
    completed_at timestamptz,
    PRIMARY KEY (repo, job_id)
);

CREATE TABLE IF NOT EXISTS {schema}.ref_update (
    repo text NOT NULL,
    id bigint NOT NULL,
    ref text NOT NULL,
    before_sha text NOT NULL,
    after_sha text NOT NULL,
    at timestamptz NOT NULL,
    kind text NOT NULL,
    PRIMARY KEY (repo, id)
);

CREATE TABLE IF NOT EXISTS {schema}.main_commit (
    repo text NOT NULL,
    sha text NOT NULL,
    committed_at timestamptz NOT NULL,
    plan_items text[] NOT NULL,
    PRIMARY KEY (repo, sha)
);

-- The part pull requests and heads a batch tool recorded for one batch pull request.
CREATE TABLE IF NOT EXISTS {schema}.batch_part (
    repo text NOT NULL,
    batch_pr bigint NOT NULL,
    part_pr bigint NOT NULL,
    part_head text NOT NULL,
    PRIMARY KEY (repo, batch_pr, part_pr)
);

CREATE TABLE IF NOT EXISTS {schema}.ingest_cursor (
    repo text NOT NULL,
    source text NOT NULL,
    watermark text NOT NULL,
    PRIMARY KEY (repo, source)
);

CREATE TABLE IF NOT EXISTS {schema}.ingest_pending (
    repo text NOT NULL,
    source text NOT NULL,
    key text NOT NULL,
    PRIMARY KEY (repo, source, key)
);

CREATE TABLE IF NOT EXISTS {schema}.ingest_gap (
    id bigserial PRIMARY KEY,
    repo text NOT NULL,
    source text NOT NULL,
    scope text NOT NULL,
    reason text NOT NULL,
    opened_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz
);
CREATE UNIQUE INDEX IF NOT EXISTS ingest_gap_open
    ON {schema}.ingest_gap (repo, source, scope) WHERE closed_at IS NULL;

-- A NULL value is unknown; `unknown` counts what could not be proven.
CREATE TABLE IF NOT EXISTS {schema}.baseline_daily (
    repo text NOT NULL,
    day date NOT NULL,
    metric text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('event', 'gauge')),
    value double precision,
    unknown bigint NOT NULL,
    observed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repo, day, metric)
);
