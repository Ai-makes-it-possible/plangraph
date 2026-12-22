# Feeder decision evidence

The public `plangraph feed --once` command requires dry-run or readback mode,
except on the host of the [live grant](site-config.md#feeder-live-grant). There
each live tick record carries the decision id as `live_decision`; elsewhere the
refusal lists `failed_conditions`; a live tick without a well-formed `[feeder]` pair
opens no registry. The `feeder.shadow` check reports every live
feeder writer whose run record does not name the granted host. With
`--record-shadow` a dry tick publishes an atomic 30-minute observation,
including a reason code for a failed evaluation. Readback makes no Keeper writes
and publishes no scheduled observation.

## Placement report

Run `plangraph feed placement-report --hours 24` on a feeder host to read its
event journal. Each host's count includes admitted runs in the chosen window.
Each run includes the observed placement candidates, including refusal, rank,
load per core, free memory in MiB, free bytes on the build mount, and occupied
writer places. A legacy start can lack placement evidence. The report skips
malformed journal lines and returns their count in `skipped_lines`.

The site operator must publish the writer request at
`placement-shadow/implement.json` under the spawner state directory. This
repository ships the readers. Each host reading and its readiness check must
be at most 120 seconds old, and neither timestamp can be in the future.
The feeder and the spawner's route observation prepare the same request using
the registered writer roster and completed native runs for learned demand.
The feeder's roster is the registry the site file's `paths.hosts` names. A placement winner
is this host only when that registry resolves both names to one id.
The shared chooser ranks and explains every supplied candidate. The record
also lists registered writer hosts without readings. An available request
limits proposals to the ranked winner and refuses when no candidate qualifies.
A missing request remains visible as unavailable placement evidence, with the
ordinary local gates still determining the dry decision.

## Parked work

A tick lists blocked prerequisites under `parked` with the Keeper item key,
owner, and missing input identifier. A dependency with missing authority
uses a null owner. The readiness check acquires no claim for these items.
For owner-data decisions, Keeper must publish the reviewed prerequisite
contract in ready and snapshot responses at the same item revision.

A feeder writer with a clean worktree at its admitted base can put one JSON
object in its bound status file. Use `schema_version: 1`, `result: "BLOCKED"`,
the current `run_id`, matching `base_sha` and `head_sha`, and `items` with
unique `item_key`, `owner`, and `input_id` strings. The native supervisor
records `blocked_no_diff` and ends the run without a retry. The owner can use
that evidence to verify and park the work in Keeper. The claim stays subject
to its normal lease. Keeper's router-owned requeue resumes parked work after
resolution.

## Tick deadline

The tick budget is read at the start of each batch attempt. A source read is
bounded by the service safety window. A begun batch proceeds through the
independent request and launch caps. Losing a batch member causes a fresh
pick after the feeder releases its remaining claims.
