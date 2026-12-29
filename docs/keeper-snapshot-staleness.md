# Keeper snapshot: staleness contract (KEEPER-SNAPSHOT-PG)

`plan.snapshot.json` (+ `.sig`) is derived from the database. A write is committed before its HTTP
response. One automatic writer rebuilds the file from a separate committed read transaction. Each
attempt starts at the later of two deadlines:

- The earlier of `snapshot_debounce_s` (default 0.25) since the newest pending mark and
  `snapshot_max_delay_s` (default 2) since the oldest.
- Completion of the prior automatic attempt plus the greater of the debounce and that attempt's
  elapsed time. Failed attempts also set this gap.

The attempt retires only the generation it selected when capture started and only after publication
succeeds. Subsequent marks keep their original age. In healthy operation a pending mark can wait
for an in-progress build, a finite automatic gap, the maximum delay, and its own build. Failures
extend staleness until a build succeeds. The writer logs failures and raises one alarm per streak.

An explicit flush covers the generation present when it starts and bypasses the automatic gap.
Shutdown (SIGTERM/SIGINT) flushes within the daemon's shutdown lifecycle. Startup rebuilds from
committed state, including changes left pending by a crash or failed publication. With
`snapshot_debounce_s: 0`, a successful rebuild is visible before the response. A failed rebuild
leaves the database write committed and can leave the derived file stale.

Publication replaces the signature before the body with atomic renames. A reader in the gap
retries verification once. A bad or missing signature fails verification.

| Consumer | Reads | Needs |
|---|---|---|
| `GET /v1/snapshot`, md-sync, `md_sync_archive`, `pg render` | verified request against a committed head, served from the daemon cache | items and aliases at that head |
| CLI read verbs, local fallback (`cli_verbs.local_snapshot`) | file, keeper unreachable | any complete, verified file; `snapshot_pull.behind_mark` guards older copies |
| `snapshot_serve` / `snapshot_pull` (ssh pull, timer) | file + sig | verified pair with the rebuild and pull delays above |
| `pg admin verify-snapshot` | file + sig | verifies whenever the file is level; a reader in the sig/body gap retries once (unchanged) |
| `throughput collect` | snapshot completion data | refuses a snapshot whose `generated` is earlier than the requested window end |
| `resume-digest` | snapshot-backed site status | marks a snapshot past its configured freshness threshold as STALE |
| reaper | marks a rebuild or publishes synchronously | when the reap revision changes or a synchronous publication needs retry |
| tests | file after a write | call `server.flush_snapshot()` or poll `head_seq` |

The embedded snapshot and batch fixtures load PostgreSQL client dependencies
from the same test interpreter. The storage-schema runner marks both sets of
acceptance cases ignored when the authorized test DSN is absent.

The daemon captures fleet, delivery observations, decision text, activity and
`generated` once per cache generation. Snapshot requests and the snapshot writer
start generations for new committed heads and changed deployment rows.
Those values may age indefinitely on an idle
Keeper. md-sync reads its decision document independently. Archive uses the
committed items. Render displays the capture timestamp and its existing stale
indication after 15 minutes. Before deploying, rehearse md-sync, archive and
render with an idle head. Also collect a throughput window ending after the
capture and confirm the refusal, then run resume-digest past its freshness
threshold and confirm its STALE status. Retain the render owner's decision
about the idle-data age.

A request already admitted at the old head can finish from its immutable
generation. A request that starts after a commit observes the new head or a
later one. Filters are derived per head, and a request for a filter after
a commit derives a fresh view. The signed file is published on the normal
startup and writer schedule. A repeated file attempt repairs incomplete pairs
from the prepared artifact.

`ready` and `show` read their item and deployment data in a committed
PostgreSQL view. Show looks up the latest close in the item's current epoch.
JSON ready shares one deployment projection between eligibility and completion
counts. The live-size PostgreSQL fixture reports phase timings and statement
plans. A second case measures p95 while the cold work-index collector waits on
the demo repository's origin fetch.

Ready and show may serve Git-backed decision text up to 60 seconds old.
Their headers identify the pinned commit and its age in seconds from the start
of the check that supplied it. `current` identifies a successful check for that
request. Reused text reports `checked N seconds ago`. From 15 seconds until
the text reaches 60 seconds, a read can start a background check while serving
the last good text. The first read after startup and a read at or beyond 60
seconds wait for one origin check shared among concurrent readers, within
the fresh reader's configured budget. Background checks have up to 20 seconds.
If a joined check fails or yields no answer, the reader tries once while its
budget lasts. Unavailable decision facts give ready rows a typed unknown cause.
Snapshot builds use the regular decision adapter. Claims, closes, and other
decision-backed writes always check the fresh authority.

Ready reports rows with potentially delivered work as unknown while any
scanned repository awaits its first complete work index. Ready names the source
and its latest failure while the collector retries. Finished-snapshot
integration for show and the hourly figures remain open under
`KEEPER-SHOW-READS-THE-FINISHED-SNAPSHOT`.

## HTTP compression

The Keeper sends gzip when `Accept-Encoding` permits it. An explicit `gzip;q=0`
refuses gzip even when a wildcard allows other encodings. Successful snapshot
responses include `Vary: Accept-Encoding`. Decompression yields the exact bytes
the same view would return without gzip. Error responses and signed files stay
plain.

The first gzip reader compresses the full snapshot once per kept generation,
outside the writer lock. Filtered JSON and text use the bounded per-generation
view cache. A view that is evicted can be rebuilt on a later request.

Feeder snapshot GETs use curl's `--compressed` and fall back to a plain request
within the original budget if curl cannot initialize with it. The Keeper
clients in CI Watch also accept gzip. A feeder and Keeper from different
releases can still exchange plain snapshots. The feeder request limit is 20 seconds.

The cache keeps one generation: the newest successful one by event number, also
when commits overtook it during its build. A request keeps the first head it saw
over all its retries and takes any finished generation that reaches it: the same
whole head, a higher event number, or the same event from a reader that started
after that first read. The file writer follows the same rule.

`max_age=N` (1 to 600 seconds, otherwise HTTP 400) serves the kept generation at
once, without a wait or a build, when its reader started at most N seconds ago.
It is for readers that only choose or count work, since the Keeper refuses a
stale choice at the claim. The feeder sends `max_age=60` for its ready-review
count and its inventory read. The inventory read stays strict while a granted
start has no settled outcome, because its reconcile can release a claim.

After the deployment migration, a changed deployment row also starts a new
generation at the same head, so the next HTTP request serves it. The signed
file follows on the next scheduled write.

The automatic rebuild uses the `system` principal. Configured capture queues its read audits for
the existing audit writer after it closes the reader.

## Bench (tools/bench_keeper_snapshot.py; local postgres:16, 127.0.0.1, 60 sequential writes/size)

Before (main e790e34 + set-based off): PG write p50 95/353/871/1710 ms and SQLite 10/22/59/108 ms at 100/400/1000/2000 items; PG GET snapshot 83/332/870/1661 ms.

After:

| backend | items | write p50 ms | write p95 ms | write max ms | GET snapshot p50 ms | snapshot bytes |
|---|---|---|---|---|---|---|
| sqlite | 100 | 4 | 5 | 15 | 6 | 130412 |
| sqlite | 400 | 5 | 11 | 15 | 14 | 518776 |
| sqlite | 1000 | 4 | 6 | 12 | 48 | 1296579 |
| sqlite | 2000 | 5 | 6 | 6 | 63 | 2597919 |
| backend | items | write p50 ms | write p95 ms | write max ms | GET snapshot p50 ms | snapshot bytes |
|---|---|---|---|---|---|---|
| postgres | 100 | 8 | 16 | 28 | 9 | 130412 |
| postgres | 400 | 8 | 10 | 11 | 18 | 518776 |
| postgres | 1000 | 8 | 11 | 14 | 39 | 1296579 |
| postgres | 2000 | 10 | 16 | 16 | 83 | 2597919 |

This historical sequential benchmark rarely hit the lock contention caused by a concurrent
rebuild. The configured rebuild now captures and publishes outside the request lock. See the
[Keeper lock timing evidence](keeper/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md).
