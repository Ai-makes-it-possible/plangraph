# Throughput telemetry

The `landing.ci-per-item` oversight check reads the latest complete 24-hour
window from the landed-item ledger. It compares the distinct Keeper item keys
with main push test runs over those same hours. Missing coverage or a sample
that ended more than two hours ago produces a blind observation.

`plangraph throughput` extends the LAND-MODE-MEASURE SQLite database. Set
`PLANGRAPH_LANDING_DB` to the file used by the lander or use its default
`${XDG_DATA_HOME:-$HOME/.local/share}/plangraph/landing-telemetry.sqlite3`.
The collector requires an initialized landing table keyed by repository and
landed SHA. The CLI uses bundled SQLite. It stores UTC hourly and daily rows
in that file alongside the lander rows.

The CLI library can also read the distinct landed item keys from the latest
complete 24-hour window. It uses a single read-only transaction and requires
contiguous hourly coverage with a cutoff at most two hours old.

Run collection from the repository whose main history is being measured. Use
the same forge repository identity as the lander and a keeper snapshot covering
the measurement period. To load the two baseline days through the reported
cutoff, use a main ref observed through that cutoff.

```sh
plangraph throughput collect "$FORGE_REPO" "$KEEPER_PROJECT" refs/remotes/origin/main \
  "$KEEPER_SNAPSHOT" 2026-11-20T00:00:00Z 2026-11-21T17:30:00Z
plangraph throughput report "$FORGE_REPO"
```

Collection counts all commits made reachable by each first-parent update,
including its merge commit. Keeper closures count unique done items from the
selected project by `done_at`, including closures made outside a merge.
The report also counts unique `Plan-Item` trailers newly reachable on main
and attributes each item to its earliest collected landing. The
report includes observed seconds so a partial UTC day is visible. Repeating or
extending a collection replaces buckets by key. An earlier cutoff cannot
replace a later observation of the same bucket. The weekly comparison returns
both seven-day windows with observed seconds and commits per observed day.

Train counts, part counts and elapsed build-to-land time come from the
existing landing table. `PLANGRAPH_THROUGHPUT_RUNS` is a path list of runs directories
containing native writer and associated reviewer records. The collector uses
the review timestamp or the reviewer end record and pairs attributable commits
with recorded writer tokens. Writer active share divides time in Codex
turns by measured writer-run time. Older runs without observed turns contribute
running time without contributing to that share. Set
`PLANGRAPH_THROUGHPUT_QUOTA` to a JSON array exported by the quota snapshot
reader to record provider headroom. Unmatched records and unavailable historical
observations remain unknown.

The hourly collector reprocesses the previous two completed UTC hours and
catches up from its last bucket after downtime. The shipped unit starts a
new collection on November 20, 2026. Set `PLANGRAPH_THROUGHPUT_START` to
override that date for a new repository. Each tick advances by at most 31 days.
Before enabling `pg-throughput.timer`, configure the lander's database,
forge repository, keeper project and keeper snapshot in
`~/.config/plangraph/throughput.env`. The service reads these last three
values from `PLANGRAPH_THROUGHPUT_REPO`, `PLANGRAPH_THROUGHPUT_PROJECT` and
`PLANGRAPH_THROUGHPUT_SNAPSHOT`. The main ref and published keeper snapshot
need to be refreshed by their owners.

`plangraph setup check --component telemetry` names missing or invalid controller settings.
Setup apply and host release installation supply missing defaults in existing files.
Release installation refreshes telemetry after publishing the binaries and journals
the settings for rollback. The hourly tick defers collection until rollout readback
has finished and its rollback journal is removed.
The writer records default to the spawner runs directory and weekly evidence goes
under `~/.local/share/plangraph/weekly-evidence`. Setup supplies the export path
(default `~/.local/share/plangraph/throughput-quota.json`) and sets
`QUOTA_SNAPSHOT_DB` when it finds a readable quota database. The hourly tick refreshes the
export before import. Setup reports an unavailable database and retains operator paths.

Setup asks the forge for the current name of a remote checkout origin, even when both local names are old. Local path origins use their checkout repository name.
Check shows `renamed` and apply updates the setting and records the former name. The tick
rechecks the redirect, syncs a SQLite backup before moving former keys in one
transaction, and retains the backup on success. A failed move discards its staged
copy. Indexed collector keys match GitHub names without
regard to ASCII case. Existing keys keep their stored spelling on updates, and
collection consolidates older duplicate keys and recomputes daily totals. Duplicate
hourly observations keep the furthest coverage. Duplicate quota samples keep
the first measurement and combine publication bounds and conflict evidence. A move
keeps destination rows on collision and updates moved membership envelopes and
digests. The tick logs the backup path and counts. A rollback journal a tick
finds still present after an hour causes a reported failure. Setup only reads the Git remote, and a saved name different from origin must independently redirect to the same repository.
On a `not-checked-forge-*` result, setup preserves the saved repository setting and fills independent settings. Without a saved name, the row is `missing-not-checked`. A forge answer of `NOT_FOUND` leaves the repository identity unverified.

The previous release's hourly upsert also uses the case-insensitive unique
index when it writes a case variant of an existing key.

## Sources and their states

Each tick names every source under `sources` in its output, with the state
`ok`, `not_set`, `empty`, `unreadable` or `stale` and the UTC date of the newest
record where there is one. A missing source leaves the other sources running
and does not fail the tick. A missing main checkout or landing database still
does.

A run folder that is named and does not exist is `unreadable`, also on a new
computer until the spawner makes it. So are writer records or quota rows of
which none has a readable time. An empty value, and an empty place in the path
list, name no folder. The page names a landing database that is set
but missing, or that is no database, as unreadable.

| Source | Out of date when |
| --- | --- |
| `harness_sessions` | the inventory inbox is more than 15 minutes old at collection time or is dated in the future |
| `writer_records` | the newest record is older than 24 hours |
| `quota` | the newest observation is older than 3 hours |
| `keeper_snapshot` | it was generated before the tick's cutoff |
| `forge_lookup` | a landing still waits for its pull request answer |
| `weekly_ci` | the newest week ended more than 14 days ago |

Hours collected without a usable keeper snapshot have no item count. The page
leaves them out and a later tick with a snapshot fills them, with the releases
observed in them. `throughput report`
counts such an hour as zero items until then. Writer records that are out of date
still give their rows.

## Collecting harness sessions

`pg-spawnd agents-view` reads Codex rollouts and Claude project transcripts
within its inventory budget. A private host checkpoint records offsets and the
directory frontier so the next poll can continue a partial sweep. The scan
normally looks back seven days and finishes an in-progress sweep against its
original cutoff. Linux resumes at a directory cookie. The portable reader
checkpoints entry counts and replays the prefix when it reopens a directory.
Malformed or oversized complete lines are counted as skipped
and later lines can still supply usage. A partial sweep, read error, or invalid
wire row is recorded as incomplete coverage.

Each host offers up to 256 summaries per poll, prioritizing settled sessions
and rotating through the least recently offered ones. Checkout branch and
brief item are bound when first seen. A recorded role and item take precedence,
and resolution of a missing repository can be retried. The repository is the
`origin` address in the checkout's own Git configuration file; no Git process
starts, and an address that needs a rewrite rule stays unresolved. The private reply
carries a session digest, repository digest, times, attribution and token
counters. The host sends a digest of a batch branch. The controller can match
it against a verified landing branch by computing the same digest locally.
An older sender may still transmit the branch name until upgraded. The new
receiver converts those names to digests on input. A slash-qualified model
name must match the shipped catalog before it can appear in the summary.
Codex supplies cumulative usage and turn boundaries. Claude supplies
per-message counters and is settled after an hour without activity.

The controller accumulates pages in its private `agents-harness-inbox.json`
for seven days across inventory polls. Throughput reads it from the same home
as the inventory, including on hosts that set only `USERPROFILE`. A missing
inbox or a fresh inbox with no eligible sessions reports empty. An inbox that
cannot be decoded reports unreadable. Host delivery gaps, skipped lines,
unattributed repositories and unverified former names are stored as coverage
diagnostics. A fresh inbox can have partial coverage. Former repository names
are matched only after the forge verifies the redirect. Opaque digests from
other origins are counted separately.

Throughput stores one private observation per attributable session, including
review, coordination and research sessions. Cumulative usage increases become
increments at the latest reported event, with that observation's host, model,
role and project. An explicit timestamp correction can amend the last
increment. Daily totals include settled sessions. A reopen retracts those
totals until the session settles again, when each increment returns to its UTC
day. When the inbox already combined multiple events, the collector has only
the cumulative reading and its timestamp.

Collecting the same inbox for the same window again leaves both writer time and token totals unchanged.
Hourly harness time uses the latest recorded writer role and the observed session
span, with gaps between a recorded close and a later observed resume taken out.
Native time and native token measurements are reconciled independently, so a
late native run can replace time while retaining transcript usage. A
measured native token ledger supersedes the daily writer increments for
that session. When the ledger lacks token measurements, the first eligible
accepted part to persist may use that session's settled transcript usage once.
Readable run records still supply the witnesses when other roots or ledgers
fail. The collector stores a count of those failures with its coverage diagnostics.
Source coverage and public totals omit session identifiers.

## Time to merge

An untyped GraphQL error is a bad answer. If it prevents a retry batch from being
read, the collector gives individual lookups separate time within the retry window.

The pull request lookup that proves a queue landing also returns when the pull
request was opened, marked ready for review and merged. A pull request that was
never a draft is ready when it was opened. Each pull request gives one value,
ready for review to merged. A pull request that the old landing program
measured inside the shown span keeps that value (build start to landing) and
counts once. A landing
whose lookup failed is a named gap that a later tick asks for again, at most the
newest 100 per tick.

## Publish quota history

Set `QUOTA_SNAPSHOT_DB` to the collector's read-only quota database and
`PLANGRAPH_THROUGHPUT_QUOTA` to the destination JSON file. Run
`plangraph throughput export-quota REPO_CHECKOUT` to publish the full history.
It prints the row count and replaces the file atomically with private permissions.
An empty database publishes an empty array. A refused export preserves the
previous publication.

Collection preserves original observations from the published array as
`quota_samples` in the report. A provider, account and window can have several
reset instants in one UTC hour. The original observations retain those resets,
exact observation times, observed percentages and separate exhaustion flags.
Rows with an unverified account, unobserved reset or conflicting values include
an explicit reason. The export deadline applies to `export-quota`. The quota
pool continues to use its caller's deadline. The report exposes account
observations and marks comparisons `account-level estimate only` pending
attestation. Campaign consumption per item stays unknown.

## Observed readiness waits

The separate `pg-throughput-ready.timer` runs
`plangraph throughput observe-ready FORGE_REPO KEEPER_PROJECT KEEPER_SNAPSHOT`
every minute. It reads the complete live agent-ready groups from Keeper using
`PG_URL` and `PG_TOKEN_FILE` from `plangraph.env`, then records the observation
in the landing database. The published snapshot supplies only the initial
Keeper event cursor. The live ready predicate supplies the readiness decision,
including accepted train parents and the freshness of the work inventory.

Both blocked-to-ready and ready-to-blocked transitions carry the previous
observation time and current observation time. The possible transition starts
at the beginning of the previous read and ends at the completion of the
current read. Missing or stale evidence, an event cursor moving during a read,
multiple events between polls, and delays over three minutes leave coverage gaps.
Train and inventory changes can show up on a later poll even when the Keeper
event cursor is stable. Transitions entirely between polls are unobserved.

The readiness report shows observation and transition counts. It pairs the
first bracketed ready episode with each recorded item's first landing, then
reports eligible, covered and unknown landings and separate medians for the
lower and upper wait bounds. Old landings without live observations remain
in the coverage denominator.

## Parts, landing rows and quota windows

A train joins one acceptance per verified included head. The database stores
its landing, acceptance wait and the commits first brought in by that part.
The report's `trains` rows give `accepted_parts`, the mean wait, `attempts`
(1 + `ci_reruns`), `drops` (`left_out`), `fix_tasks` and `minutes_per_merged_batch`; `hours` gives commits, closed
items, items landed and batches merged per UTC hour. A landing database without one of those lander columns
reports it null, and `attempts` is null when `ci_reruns` is. The train's `red_runs` field
uses the lander's `red_main` observation. It is 0 when completed runs on the landed head
showed no red, 1 when at least one failed or timed out, and null without a completed
observation. Exact counts beyond one, batch histories and fix-round causes require
separate evidence.
Quota rows (`throughput_quota_window`) hold provider, account, window, the percent and the reset the snapshot
names; a missing reset or a stale snapshot is null. Rows an earlier collector wrote to `throughput_quota_hourly`
and `throughput_accept` are carried into the new tables by the next collection (`INSERT OR IGNORE`, once; the old
tables stay), and a report made before that collection reads them from the old tables.

Each landing in a collected window is joined from the landed history, at the landing's own time. Its train is every
commit reachable from its landed SHA and not from its base: in the merging modes (`train-pr-merge`, `single-pr`)
the first parent of the merge commit, in `tested-ff` the latest recorded landing in the landed SHA's ancestry (the
one no other ancestor landing descends from; the landed SHA must lie on the selected main ref; none means no
verified base). One topological walk of the selected main ref identifies the candidate bases. The parts it held
are the second parents of the merges on the first-parent chain from that base to
its tip (the lander builds a train by merging each part's head, so a head that reached main on its own is no such
parent), and their number must equal the number the lander recorded, else nothing is attributed. Only a part head
with an accepted review gets a row; `parts_complete` is 1 when every part head has one (never with zero reviews).
A report row keeps every verified sample, and `accepted_parts` is unknown only when there is neither a sample nor a
complete join. A tested fast-forward, whose parts' merges reach main under SHAs and commit times of their own, and a
train that began before the window both join all their parts. A part head has one row (`repo`, `head`); a
first-parent arrival never replaces the row of the train that carried it. Rows migrated from the first collector are
marked legacy and dropped once verified part rows exist for their landing, so re-collecting does not count a landing
twice and collecting another window never brings a retired sample back. Hourly counts of items landed and batches
merged stop at the hour's observed end (`through`), so a landing after a partial-hour cutoff is not counted.

The queue collector checks first-parent commits against the forge's bounded
PR association reader. It stores the association at the forge's merge time
and reports it once that time falls within a captured hour. Commit totals
continue to use the Git arrival clock. The `landing_membership` rows identify
the landed SHA, original PR head and first-parent base. An ordinary merge
with the exact second parent or a linear landing of a proved single-commit PR
can identify introduced commits. Other linear landings leave the range unknown.
`stored_envelope_digest` is the SHA-256 of the exact stored envelope bytes
before the report adds coverage fields or suppresses unproved attribution.
For private writer attribution, the collector stores a verified batch branch
separately under the repository, landed commit, pull request and exact head.
Missing or conflicting evidence leaves the branch unknown and preserves the digest.
The checked journal roster stays
`membership_unknown`, and protected review status stays `unknown` while
the corresponding owner inputs are unavailable. `landing_membership_gaps`
reports missing or conflicting forge associations only within captured hours.
It uses the stored forge merge time when membership exists and the Git arrival
time otherwise.

Hourly and daily reports count verified queue batches once per PR and
verified merged items once per key. The batch total still includes legacy
landing summaries. Keeper closure counts use closure timestamps.
`items_live` and `live_completions` use verified Keeper release receipts
bound to the item epoch and the exact proved landing. An unknown item roster
makes the merged and live item totals null for the affected period. The
`items_merged_observed` and `items_live_observed` fields retain observed counts.
`live_completion_gaps` lists unproved rosters and merged items with no verified
receipt, including items already closed.

## Plan page
The [Telemetry page](specs/WEB-TELEMETRY-PAGE.md) reads the existing landing database and optional native spawner records. The publisher takes `PLANGRAPH_LANDING_DB`, `PLANGRAPH_THROUGHPUT_REPO`, `PLANGRAPH_THROUGHPUT_PROJECT` and optional `PLANGRAPH_THROUGHPUT_RUNS` from the collector account's `~/.config/plangraph/throughput.env`. An absent or blank repository override uses the publisher's repository, the project defaults to `plangraph`, and the database uses the same XDG data path as the collector unless overridden. Job minutes cover the full intervals recorded by the weekly collector. Charts distinguish an hourly store with no readings, one with readings for other repositories only, and an empty selected span.

If any of those variables appears in the render environment, the publisher logs one line per variable with its name and the collector environment file where it belongs.

The empty-chart disclosure names sources that are unset, empty or unreadable. Cards with stale data keep the source warning beside the plot. When the collector has stored no state for three hours, the card gives the collector's last record. The export dialog previews the filtered UTC rows before downloading them.

The tick reports forge lookup failures as `renamed`, `access`, `time_limit` or
`bad_answer`. A redirect supplies repository identity evidence only. Later ticks
prioritize pending gaps before current arrivals with one 20-second forge deadline
and a four-second cap per batch. An isolated retry pass can recover individual
answers from an unusable priority batch within its share of the deadline.
Attempt timestamps live beside the four-column gap table so a rolled-back
collector can still write gaps. A successful lookup fills the gap and records
the merge membership and verified PR timing.

The controller's `telemetry.freshness` check reads `site/current/telemetry.json`
under the render output directory and the collector's persisted source states.
It alerts the overseer once per open chart, source, or publication finding.
Chart freshness is three hours, with the weekly CI chart following the Monday
timer and a three-hour publication grace. Merge coverage and chart age are
measured when their respective inputs are read. An hour still waiting for the
collector is unknown. Quiet and unknown coverage withhold new merge-chart
findings. A fresh chart record clears its open finding on the next check.

Session telemetry exports only model names from the shipped catalog; any other observed name is exported as unknown, and active or resumed usage stays visible while no native acceptance exists.

The repository-move and landing-retry tests use shipped model names, because the exporter drops any other name.
