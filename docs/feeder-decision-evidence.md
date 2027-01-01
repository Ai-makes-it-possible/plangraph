# Feeder decision evidence

The public `plangraph feed --once` command starts writers only on the one
computer that `live_host` of `deploy/feeder/policy.toml` names, and only as that
computer's [live setting](writer-feeder.md#live-starts) permits. Every other tick
is dry, and `live.held_by` says why a tick was held. With `--record-shadow` it
publishes an atomic 30-minute observation, including a reason code for a failed
evaluation. Readback makes no Keeper writes and publishes no scheduled
observation.

An unreadable or invalid [trial pick](writer-feeder.md#trial-picks) sets
`pick_state_error` in the scheduled sample. Oversight reports it in
`pick_store_faults` even when the same tick also has an ordinary source failure.

The [`feeder.shadow` check](operations/oversight-inbox.md#feeder-shadow) compares
these observations with the writers that run. A feeder writer whose status file is
on no start row of `feeder/starts.jsonl` raises an urgent finding, and a running
feeder timer without an observation in the last ten minutes raises its own.
Such a finding whose line in an [urgent message](operations/oversight-inbox.md) the fleet bus has not confirmed stays open, marked
`recovered:`, for up to a day after the condition ends.

## Placement report

Run `plangraph feed placement-report --hours 24` on a feeder host to read its
event journal. Each host's count includes admitted runs in the chosen window.
Each run includes the observed placement candidates, including refusal, rank,
load per core, free memory in MiB, free bytes on the build mount, and occupied
writer places. A legacy start can lack placement evidence. The report skips
malformed journal lines and returns their count in `skipped_lines`. Starts and
candidates recorded under a former computer name share the count and placement history of its
[registry id](writer-feeder.md#one-name-per-computer).

`pg-fleet-series.timer` publishes a private writer request at
`placement-shadow/implement.json` in the spawner state directory. It combines
the minute probes with `host-ready` evidence from the local host or the
[registered readiness controller](fleet-readiness-return-route.md#controller-selection).
The request uses the same CPU, RAM and swap readings as fleet history.
The common writer checks sweep freshness again immediately before replacing the
request. The readiness timestamp retains its original fractional part.
The feeder reads a bounded regular file and never waits for the collector.
Host load expires after 120 seconds. The existing host-ready limit is 600 seconds
from the original sweep, covering both the 60-second sweep interval and the
60-second publication interval. Future timestamps are refused. The chooser
requires a matching host-ready report with `ok: true` and preserves sweep
failures in the refusal. Full hosts and hosts with unknown writer occupancy
have no open writer places. The refusal reports missing occupancy evidence,
including the invalid record when the collector can identify it. Stale or
unreachable load readings supply no load or rank.
The report includes `observation_error` when the collector could not use a
sample and `state_disk_free_bytes` when it measured the state filesystem and
readiness passed. State and build headroom expire with the original readiness
timestamp, even while CPU and memory readings are still current. Work and build
headroom use the host-ready report for their respective mounts. These observation
fields may be absent from older evidence.
When several names identify the same host, fractional seconds determine which
readiness measurement is newest. Only single-component names are used to open
readiness and fleet files.
The request seeds memory from the largest configured writer warmup across the
roster, with a 4 GiB default. Readers learn demand from completed native runs.
The shared chooser ranks and explains every supplied candidate. The automatic
spawner decision journal waits up to one second for concurrent appends, rotates
at 4 MiB and keeps one previous segment. The record
also lists registered writer hosts without readings. An available request
limits proposals to the ranked winner and refuses when no candidate qualifies.
A missing request remains visible as unavailable placement evidence, with the
ordinary local gates still determining the dry decision.
The destination reads [CPU headroom](placement-rules.md#cpu-headroom-at-writer-admission)
just before a fresh native start. A launch receipt reporting `cpu_short` or
`cpu_load` settles as capacity and returns the reserved start budget to the item.
For a queued start, the feeder follows the queue receipt to the refused child and matches
the launch's status path before settling the reservation.

A tick reads work disks before quota: an ordered drive policy stops at the first eligible
disk, a pinned one reads only the first, else all are read. With none eligible, it ends there.

## Parked work

A tick lists blocked prerequisites under `parked` with the Keeper item key,
owner, and missing input identifier. A predecessor that is still open
without an owner is parked as `dependency_open`; only a predecessor the
snapshot does not carry at all is `prerequisite_authority_missing`, with a
null owner. The readiness check acquires no claim for these items.
For owner-data decisions, Keeper must publish the reviewed prerequisite
contract in ready and snapshot responses at the same item revision.
The feeder's discovery reads may take a snapshot up to 60 seconds old; claims and
admission use the newest graph.

A feeder writer with a clean worktree at its admitted base can put one JSON
object in its bound status file. Use `schema_version: 1`, `result: "BLOCKED"`,
the current `run_id`, matching `base_sha` and `head_sha`, and `items` with
unique `item_key`, `owner`, and `input_id` strings. The native supervisor
records `blocked_no_diff` and ends the run without a retry. The owner can use
that evidence to verify and park the work in Keeper. The claim stays subject
to its normal lease. Keeper's router-owned requeue resumes parked work after
resolution.

## Tick deadline

The tick budget bounds pre-admission Keeper requests, starting with the ready
request, and gates each new batch attempt. A Keeper read that reaches the
cutoff reports `tick_deadline` in the decision and the scheduled shadow
sample. Other source reads use the service safety window. A begun batch
proceeds through the independent request and launch caps. Losing a batch
member causes a fresh pick after the feeder releases its remaining claims.

## Start budget

The named-pick budget adapter uses the same Keeper reservation under its
booked run ID. It requires the exact admitted singleton and compares the
current Keeper epoch and revision with the granted values before making a
budget write. It checks trial mode, the expiry and the stop file again after
reservation. A stop returns the reservation before dispatch. An unanswered
dispatch preserves its reservation. The native owner supplies the proven
outcome for settlement.

Each tick reads the [Keeper's start budget](keeper-operations.md#feeder-start-budget).
Held items appear under `skipped` with their reason, count, streak and next
eligible time. The row's `backoff` object carries the limits and, per ready item
with history or a proposed start, the recorded count and the `would_be_count`. A
dry run makes no Keeper write and no launch write; with `--record-shadow` it
publishes its observation as above. An unreadable budget is listed in `refusals`
as `feeder_backoff_unavailable` and records the observation as unavailable.
When the read reaches the work cutoff of the tick, the decision and the recorded
observation carry `tick_deadline` instead.

A live tick reads the kill switch, `live_host`, the live setting and the start
record again before each claim, writes the start to `feeder/starts.jsonl` before
the spawner is asked, and after the dispatch grant counts the computer's writers
once more against the setting, reads the switch, the host and the setting and
checks that its readings are at most 60 seconds old. It claims, reserves one start
of every batch member, and takes a single dispatch grant before the spawner runs. A refused reservation releases the claims
before any spawn or model call. The reservation is saved in the state directory as
`attempt-<id>.json` until the Keeper confirms its settlement; without that record
nothing is dispatched. From the dispatch request on, a writer counts as possibly
running: the claims are kept and the request is not sent again, until the Keeper
refuses the grant or a run record proves the end. A lost answer changes nothing.
A request that never left the host is stored as `stopped_capacity` when the launch
cutoff passed or no connection was made, and gives the start back. It is stored as
`stopped_local_fault` when a local fault stopped it (unreadable token file, missing
or unusable URL, curl not runnable), and is a failed start. The redacted reason is
stored with that state or with the refusal, and every later settlement reports it. Once the original claim
is gone and the Keeper recorded no grant, recovery settles the abandoned
reservation from the stored state: a stored local fault as a failure, anything else
as capacity. A dispatch the Keeper refused is stored with its failed outcome and
settles as that after a restart. A failure always rests on a proof: a refused
request, a failed run record or such a local fault.

A run record counts for an attempt only when it is an implement run that still
names every reserved item and carries the launch's status path. A scope addition
may have added items. A record without a status path counts by the admitted run
ID. Each handed-off child needs the items and the status path, and an unreadable
hand-off link leaves the attempt open. A terminal
successful run settles as success; a refusal for host load,
memory, disk, quota or queue length, and a launch cut off by the tick deadline,
settle as capacity; every other known end, a quota stop inside a run included, is
a failure. A later tick settles from the spawner inventory once the run, or the
last child it handed off to, has ended with no surviving process. A dispatched
attempt without any run record is given back as capacity once its claims have
ended, by a tick that read every record of the computer. Any other attempt whose
outcome cannot be proven stays reserved until a router release.

## Waiting reviews

The flow snapshot counts waiting reviews from the spawner listing through the feeder adapters. The
rules for stale runs and unlisted hosts are in [flow watchdog](flow-watchdog.md), "Pool use".

Ordered writer decisions include `writer_selection` on the tick, its starts
and the recorded shadow. See the [model order](writer-feeder.md#writer-model-order)
for the fields and skip reasons.

The [placement readiness check](feeder-placement-readiness-expiry.md) uses the time of evaluation to decide whether a host sample is still valid.
