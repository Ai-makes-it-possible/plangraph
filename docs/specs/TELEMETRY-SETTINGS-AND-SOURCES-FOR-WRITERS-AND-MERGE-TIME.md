# TELEMETRY-SETTINGS-AND-SOURCES-FOR-WRITERS-AND-MERGE-TIME

- plan_source. Keeper item `plangraph:TELEMETRY-SETTINGS-AND-SOURCES-FOR-WRITERS-AND-MERGE-TIME`.
- base commit. 2da532e35260fb232012de86c576f88d86fcc763
- card SHA-256. fc1fdf999a92c07a0bc34e52006875391fcfbc4a558b79fb65bdcf34a2f343e8
- tree SHA-256. a99052481e48562807ff54ab08b05449d5cb97d69af30d3ab58b47f50ea75d00
- evidence_after_deploy. On the controller: the run folder line in `throughput.env`, one tick, and page Telemetry.

## Objective

Page Telemetry shows writers, tokens and time to merge where a source proves them, and otherwise names
the source that is missing, in place of an empty chart. No new setting and no new capability.

## Decision sources

- Batch brief: causes read on the controller (no run folder configured, last native record old, time to
  merge only in the old lander's table).
- `docs/specs/WEB-TELEMETRY-PAGE.md`: the published file, its size bound and its privacy rule.

## Rules

Setup step (E1). `host-sync --install-env throughput` writes `PLANGRAPH_THROUGHPUT_RUNS` as `runs` under
the spawner's state folder; the rule moves to `pg-worker-core` so both programs use one. An existing file
gets the line appended only when the name is absent; no other byte changes, the mode stays, the write is
atomic. A name with an empty value stays.
`PLANGRAPH_THROUGHPUT_QUOTA` has **no producer in the setup today**: `throughput export-quota` writes the
file, but no unit, timer or setup step runs it or sets the name. The setup step does not invent it; the
collector names the source as not set.

Time to merge (E2). The existing commit lookup also returns when the pull request was opened and last
marked ready for review; one that was never a draft is ready when opened. The times are stored per pull
request beside the membership, not in its immutable envelope. The chart `merge_time` shows, one value per
pull request: for rows of the old landing program build start to landing, else ready to merged. A row of
the old program wins over a queue landing of the same pull request. A failed lookup stays a named gap;
later ticks ask again for those commits, after the current ones and inside the same 20 seconds.

Writers (E3). The agents inventory holds per writer host, runtime, model, state and age, but no start,
no end and no tokens. Each 5-minute resource history frame also counts, per computer, the agents with role
`implement` or `fix` that are running, waiting or blocked. An unreadable computer or unread run records
give no count. Chart `writers` shows hourly means of these samples for the last 7 days. Sessions without a
recorded role are not counted. Tokens of lasting sessions are not measured and the page says so.

Sources (E4). Every source has a state: ok, not set, empty, unreadable or stale. Limits: writer records
24 hours, quota 3 hours, keeper snapshot the tick's cutoff, weekly CI 14 days, collector 3 hours, agent
samples `agents_stale_seconds`. The collector prints the states and stores them; the publisher logs the
state of the agent samples. A chart whose source is not ok carries the reason ("no source set", "last record
of DATE") and shows it in place of an empty chart. Unreadable run records, quota or keeper snapshot do not
fail the tick. Hours collected without the keeper snapshot have no items value (not zero) until a later
tick with a snapshot fills them, with the releases observed in them. A run folder that is named and not there,
and records or quota rows without a readable time, are unreadable.

## Reuse

The spawner's state folder rule, the batched commit lookup, the membership gap table, the lander's
`landing` table, the resource history and the existing chart projection. No new collector, reader or
chart component.

## Tests

- E1 `rust/plangraph-cli/tests/host_sync_throughput.rs` and the tests in `host_sync_env`.
- E2 `rust/plangraph-cli/tests/throughput_attribution/merge_time.rs`.
- E3 `pg-worker-core` `resource_history` tests and the `web_telemetry` tests.
- E4 `rust/plangraph-cli/tests/throughput_attribution/sources.rs`, `ui/src/data/telemetry.test.ts`,
  `ui/tests/telemetry.spec.ts` (desktop and phone width).

## Non-goals

Token usage of lasting sessions, a quota export timer, changes to the old landing table, and hourly rows
for items in `throughput report` (it shows 0 for an hour until the snapshot fills it). A missing main
checkout or landing database still fails the tick: they are what the tick reads and writes.

## Acceptance

E1: a new and an existing settings file both name the run folder, own lines unchanged, a second run
changes nothing. E2: a queue pull request with a draft phase gives one time to merge, also after a second
tick; a failed lookup is filled later; an old row and a queue landing of one pull request count once.
E3: writer counts appear only from readable samples. E4: each missing source is named while the others
still give rows, and the page shows the reason at desktop and phone width.

## Dispatch prerequisites

hold: none
