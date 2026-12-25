# Pipeline baseline telemetry

`pg-telemetry` reads pull requests, workflow run attempts, updates of main and
main commits from GitHub through `gh` into its own PostgreSQL schema, and reads
baseline numbers from views over it. The GitHub reads are the ones ci-watch
uses (`rust/pg-github-read`). Nothing here writes to GitHub.

## Set up

The schema defaults to `telemetry` (`PG_TELEMETRY_SCHEMA` overrides it).
`pg-telemetry ingest-schema` prints its tables and views; the owner of the
database applies that text:

```sh
pg-telemetry ingest-schema | psql "$OWNER_DSN"
```

The ingestion connects with the DSN in the file `PG_TELEMETRY_WRITER_DSN_FILE`
names and refuses to start without it. That role needs SELECT, INSERT, UPDATE
and DELETE on the tables, SELECT on the views and USAGE on the gap sequence. A
report role gets USAGE on the schema and SELECT only.

## Commands

```sh
pg-telemetry ingest --repo OWNER/NAME [--since RFC3339]
pg-telemetry daily --repo OWNER/NAME [--day YYYY-MM-DD]
pg-telemetry parts --repo OWNER/NAME --batch-pr N --manifest FILE
```

`ingest` reads each source from its cursor less an overlap (pulls 1 hour, refs
and commits 1 day, runs 7 days), or from 14 days back without a cursor.
`--since` overrides the cursors for a backfill. It prints the rows written and
the gaps, and fails when there is a gap. A second run without new data writes
nothing.

Each source commits its rows, gaps and cursor in one transaction. A run attempt
is stored with all its jobs or not at all. A listing or attempt that cannot be
read opens a row in `ingest_gap`, keeps the cursor and, for an attempt, adds it
to `ingest_pending`. Stored attempts that had not completed are read again until
they do. A rerun of a run created before the overlap needs `--since`.

A run listing past GitHub's bound of 1000 rows is read in halves of its window.
Each run attempt costs a few requests, so a first ingest of a busy repository can
hit the rate limit; the attempts read are stored and the next pass reads the rest.

`parts` records the part pull requests and heads of a train manifest for its
batch pull request. Only these rows give a part a landing time.

`daily` recomputes the event metrics of a day (default: yesterday, UTC) in one
transaction. The gauges `open_prs` and `unfinished_attempts` are stored for
today when first observed. A `NULL` value is unknown; `unknown` counts what
could not be proven, including open gaps and sources never read.

## Selector result

The `select` job of `tests.yml` uploads `selection.json` as the artifact
`ci-select-attempt-N`, one per run attempt. An attempt without it has
`ci_run.selector` `NULL` (unknown). A failed artifact read leaves the attempt
unread.

## Views

Every view with a `gap` column sets it while one of its sources has an open gap.

| View | Reads |
|---|---|
| `v_pr_lead_time` | creation to merge of closed pull requests; a batch part counts through its recorded part pull request and head |
| `v_wait_after_green` | first green `tests.yml` run of the merged head to the merge |
| `v_ci_cost` | job-hours per UTC day and job conclusion; a cancellation is `superseded` when a newer run of its branch and event existed, else `unknown` |
| `v_fix_rounds` | heads observed, heads with a red run, reruns, and heads without a stored run |
| `v_red_main` | each update of main with the latest attempt of its push run; `red` is `NULL` without a result |
| `v_coverage` | cursor, open gaps and unknown counts per source, the selector and the parts |

Heads are those observed at ingest time, so a head pushed and replaced between
two runs is not counted.

The weekly landing report keeps accept-to-merge time, billed CI minutes and the
green-train share; these views do not restate them.

## Tests

The storage and view tests need a disposable database:

```sh
PG_TELEMETRY_TEST_DSN=... cargo test -p pg-telemetry --test github_ingest -- --ignored
```

The `rust-postgres` job runs them.
