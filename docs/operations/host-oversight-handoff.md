# Oversight handoff

The keeper host runs oversight every minute. The [oversight inbox guide](oversight-inbox.md) covers
schedules, collection, acknowledgements and the failed-unit baseline. For `plangraph-keeper.service`, `timer.noisy`
reads the errors from every journal line. The same guide describes `units.service-failed` (one line per failed
manifest unit) and `keeper.waiting`, which replaced the Python oversight-check unit.
[`sessions.waiting`](oversight-inbox.md#sessions-waiting) reports a project that stands still. A failed
unit of the manifest is named also when its file is gone. `keeper.fleet-projection` checks the complete published snapshot up to 256 MiB. A forced `oversight run --check host.load` neither files
nor clears the overflow finding and takes up no line to send. On workers, `plangraph oversight run --check
feeder.notice` reads persisted feeder counters and warns when a current host and notice kind spans 24 hours. See the
[feeder state and recovery rules](../writer-feeder.md#scheduled-shadow-decisions). If the host registry is unreadable,
`feeder.error` still reports failure events and flags incomplete idle-place coverage. `feeder.silent` and
`hold.unowned` continue to check the local timer and hold state.

`feeder.error` also reads the recorded ticks in `feeder/shadow.json`, dry ticks
included. When every recorded tick has ended in an error for 15 minutes it raises
one urgent finding with the last reason; one tick that decides again clears it.
Oversight uses the shared writer capacity codes for routine placement refusals,
including destination load and CPU pressure.
A `feed --once` that stops at a refused `plangraph.env` is recorded there too, and
`oversight` still runs on the lines of that file that the reader accepts.

On the keeper host `landing.queue` reports a [land-queue tick](../land-queue.md) that cannot
read a source or does not run, and `ci.waiting` reports a [CI job that no runner takes](../ci-waiting.md)
once two hourly runs see it.

`plangraph oversight run --check feeder.shadow` also reads the start record
`feeder/starts.jsonl` and the status files kept from aged-out rows in
`feeder/permitted-starts.txt`. A live feeder writer whose status file is in neither
is an urgent finding. A `pg-feeder.timer` active for ten minutes without a shadow
record in the last ten is a warning. A shadow history that cannot be read does
not show that the unit writes none. An unreadable start record or timer state
makes the pass incomplete. See the [feeder decision evidence](../feeder-decision-evidence.md) for pick-store faults.

On the keeper host, `plangraph oversight run --due` evaluates local spawner run
records, native writer push refusals, failed jobs on open main-bound PR heads,
missing or invalid [full host-suite receipts](../spawner-seats.md#full-host-suite-evidence-for-integration), and failed user units.
The check groups failures by normalized reason over 24 hours. Failed units stay visible until recovery.
An unreadable source produces a blind finding.
Unreadable native runs or quota windows report partial coverage while readable entries
contribute evidence. Missing session measurements preserve findings without a fresh reading.
The Claude census reads job state and transcripts from `CLAUDE_CONFIG_DIR`
when it is set, defaulting to `~/.claude`.
Unresolved forge comparisons and individual unit errors also leave their
observations partial. The runner still publishes findings it can establish from
the remaining heads or units.
Keeper health checks the endpoint's status and compares schema versions when
the response supplies an applied version. The quota hold check reads
`quota-pause` from the configured spawner state directory.
Repository checks use `PG_REPO` or `~/code/plangraph` independently of the service directory.

The keeper host's `ci.variables` check reads the GitHub Actions repository variables for the
checkout's `origin` every 30 minutes. It reports each missing variable among `LAND_CREATOR_ID`,
`CI_SELF_HOSTED`, and `CI_SELF_HOSTED_WIN`. It reports a blind finding if it cannot read the
origin or list its variables. With `CI_SELF_HOSTED=1`, it reports the age of an expired queue
pool offer or a missing offer when a publisher is configured. The observation records presence
and age. Run `plangraph oversight run --check ci.variables` from the repository to refresh the
check.

To link a fix, copy the finding's `evidence.signature` from the JSON inbox into
the open keeper item's description or note on a line beginning
`Friction-Signature: `. The same line in a `plangraph lessons seen` note
acknowledges a known recurrence. CI Watch's open fix items also cover their
matching jobs. Use `plangraph oversight ack ID --item KEY` to acknowledge a
finding in the local inbox.

Train failure attribution can also use named failures in the local CI Watch
ledger that match a train part's frozen PR and head.

Resume digests can call `plangraph oversight inbox --role overseer --open`. The hourly `runs.failure-reasons` check
prints daily totals and per-host counts from the configured spawner records in that inbox, including for
`attended-impl`. It reports missing run inventories and invalid terminal records as coverage gaps. New fix lanes
attach to the experiment's active Keeper goal. The same goal registration check is used for the standing main CI goal.
See the [run failure reasons experiment](../specs/RUN-FAILURE-REASONS-WATCHED-AND-FIXED.md) for the Keeper item rules and
measurement. CI Watch sends same-attempt Rust timeout advisories to this inbox after a successful CI run. The finding
includes the run, attempt and test timings. Handoff checks can call `plangraph oversight handoff-check`, which exits 2
and prints unresolved findings when friction is unacknowledged or coverage is incomplete. The status card of a session
is checked by the separate release binary [`handoff-check`](../fleet-sync.md#handoff-check), which `host-sync` puts on
`PATH`. The inbox also holds a [live-page alarm](../../deploy/README.md#live-page) that could not be delivered, as
`live-page.alarm-command` or `live-page.keeper-incident`.

For a green PR into main, the inbox and resume digest print
`READY <pr> <head> since <time>: merge?` after an hour with both exact-head
acceptance and green required checks. Readiness uses the landing gate's configured
single-seat policy when evaluating acceptance. Check queued pull requests against
the [landing rules](../../AGENTS.md#branches-and-landing).
`plangraph land-train waiting --repo DIR` reports the
current state and age of the repository’s accepted heads, including those with
draft, red, conflicting, or missing pull requests. An acceptance voided by
policy is queued for native recheck on its owning worker. Without a local
owner, the finding links to a durable review request for manual dispatch.
A green PR remains pending while the forge computes mergeability.

`plangraph pull-requests` reads acceptance receipts with the code of the `pr.ready` check. It also reads the approval
files `approval-<sha>.txt` in the folder `reviews` of the common Git directory. An unreadable record does not end it.
`oversight/timers.toml` lists `plangraph-pull-requests.timer`,
so `timer.failed` and `timer.late` cover it.
It also lists the templates `pg-quota-facts@.timer`, with a period of 5 minutes,
and `plangraph-claim-heartbeat@.timer`, with a period of 45 minutes. On the keeper
host the same two checks cover each instance of them that the service manager lists.
A template without an instance reports nothing, and host sync enables none.

The legacy `alpha.intake` check reports writer heads that have waited 15 minutes outside alpha,
merge conflicts immediately, and red joined checks. Malformed rows make the
observation incomplete while valid rows still produce findings. The feeder check reports writer places
that have sat idle alongside ready work for 15 minutes. Idle spans under
different names for one host are joined through any intervening spans. Ticks
consumed while the registry is unreadable interrupt idle coverage.

Owned fast checks wait up to 900 seconds for a warm slot by default. Set
`PG_FAST_CHECK_SLOT_WAIT_S` to 0 through 7200 whole seconds. Interactive checks
without a wait setting can use a temporary target when warm slots are busy.
The shared Cargo pool uses CPU, memory and disk capacity. Admission records
name the lock, holder PID and run. Final records include milliseconds waited.
Dispatch applies each host's memory floor and load threshold, ranks eligible
hosts by CPU load and pressure, and records the placement reason. Exit 75 or a
completed `host_busy` result can retry on another eligible host. Exit 76
reports a timeout on a loaded host and preserves the red receipt in the
scope of the check. The `cargo.queue`
oversight check reports a host when an active wait exceeds five minutes, a
finished wait exceeds ten minutes, or the last hour's wait time exceeds build
time. For long active waits it includes the waiting runs, lock holders and
available local CPU, RAM and disk readings. Queue reads expire inactive
records after seven days and preserve usable samples alongside unreadable rows.

The `run.priority` oversight check lists processes of running runs above agent priority
([run priority](run-priority.md)).

The `merge.open-overdue` oversight check names every key that is still open,
claimed or in review 2 hours after its whole `Plan-Item` reached main
([how the scheduled pass closes](../keeper-operations.md#check-the-list-then-lift-the-marker)).
