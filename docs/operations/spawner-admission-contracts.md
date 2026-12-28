# Spawner admission contracts

Freshness admission checks every worker checkout HEAD, including review/judge and pinned document runs; a fresh diff head cannot waive a stale worker checkout.

Only completed implement parents can start fixer continuations; review and judge findings never create implement children. Implement continuations retain both freshness checks.

Detached split-writer admission waits for every local child and preserves each refusal in the writers envelope; the CLI prints per-writer reasons and exits nonzero if any writer is refused.

An admission timeout cancels every worker started by that request, including already-admitted split siblings, and persists failure; runs that existed before the request keep running.

Admission timeout removes a created worktree when its worker never reached launch admission, using the same non-forced cleanup as a freshness refusal.

Refused worktree cleanup uses the attempt record’s selected checkout, including continuations whose repository differs from the runner default.

Review and judge freshness admission requires both the worker checkout HEAD and the reviewed diff head to contain origin’s default branch; the worker checkout witness remains the recorded checked base. Each distinct resolved repository fetches before comparison at both admission boundaries; the same repository reuses the worker fetch, and a separate diff repository failing its fetch is refused.

Review admission fetches the worker’s default branch once per admission boundary; the following diff-head ancestry check reuses tracking refs with `fetch=False`.

Freshness admission and refused-worktree cleanup use the shared checkout Git environment, stripping inherited object-store redirects and config injection as well as repository, index, and worktree overrides.

## Writer batch admission

The serving daemon checks the Unix socket or Windows pipe before recovering runs. Explicitly enabled reconciliation initializes private state and binds the supervisor's slots. An ordinary startup settles detached runs before binding its endpoint. Absent state produces an empty inventory, and state-backed maintenance starts once a launcher creates the directory.

Native lane admission and package placement share versioned batch decoding and
card membership validation. Malformed assigned keys refuse the launch before
the fixture requirement is evaluated.
Ordinary cards and cards with supplied epochs use the 60-second lane check and
the existing Python registration under the host lock. A Linux writer card with
`batch_steps` and no supplied epochs uses Rust registration after its sandbox
probe. A replay returns the existing run. A fresh registration checks lanes
and acquires the claim under the batch lock, then counts places and publishes
the private supervisor request and run record under the host lock.
The ordinary supervisor samples CPU under the drive reservation lock before drive
selection. It publishes its start or a terminal CPU refusal with exit 3. The refusal
carries the launch's status path so the feeder can settle a queued start. Batch starts
return their claim on CPU refusal and use exit 2 with the measured CPU code in
the error. The compatibility adapter reserves registration exit 3 for place waits.

An authorized named feeder pick can wait inside registration when CPU pressure
or load blocks its start. The launcher publishes the pick and admission and
retains the writer place and Keeper epoch. The saved CPU wait must clear in the
owner record before any start. A takeover with a pending wait rechecks CPU.
Every first takeover and supervisor release honors the original cutoff, stop file
and pick expiry. A CPU refusal leaves the run available for another takeover
or abandoned-claim cleanup.

Batch-step cards start on the computer that receives the operator's start. If
placement or a pin names another computer, admission saves a terminal refusal
and tells the caller to start there. The receiving adapter also refuses cards
that carry the destination and placement reason set by older SSH dispatchers.
The placement probe and registration both use the local registry ID when configured.
The Python dispatcher requires the placement probe's `["batch-placement-checked"]`
reply and refuses an older `pg-spawnd` that returns an ordinary lane-admitted card.

The detached caller shares its 180-second admission window with registration.
Local registration requires `launch.admission_until` in seconds on the host's
`CLOCK_MONOTONIC` clock, within the next 180 seconds. A capacity wait that ends
with local admission starts a new work window. Git and Keeper calls stop early
enough to return a late grant using the original registration deadline.
The private request carries the state selected by `--state`. Rust reserves up to
155 seconds inside the caller's budget, leaving at least 15 seconds for the caller and
reserving 45 seconds of the Rust budget for rollback. The supervisor confirms
ownership on the release channel after the lifecycle watermark is durable. The
launcher sends the release byte on that channel before the work cutoff and saves
a handoff receipt before attempting the next journal write.
When the journal can advance, it publishes the start marker at a new sequence
and preserves any recorded end state.
A replay also acknowledges a run whose saved record is already bound to batch steps.
An explicit `native-writer` start checks the cutoff when acquiring the journal and again after publishing ownership.
When a direct spawn's positive wait expires, it returns the latest record of the admitted run.

The local feeder puts `chain_pick` and `pick_digest` on a named batch card.
The launcher checks the sealed local dispatch, one-item roster, exact step configuration
and brief before taking a claim. It refuses supplied claim epochs. The local launcher
matches the pinned commit and the claimant's item content digest to the saved
pick and writes
`chain/pick.json` under the run ID before publishing the run.
The supervisor renders instructions with the local run's status file, shared
with the run record, report readers and Keeper budget. The feeder
settles a lost start reply from the local run journal. The starter's PID records
registration ownership until the supervisor takes over.
The first receipt includes the session recipient and wait command. Its branches,
paths and commit identities remain exact while credentials are masked.
The `lane-admit` verb receives batch registration in a `launch` object. The
published record carries the starter's PID, process start and stderr path until
the native supervisor publishes ownership. EOF before release ends the start.
A start publication failure after release is logged and retried at the next saved step.
The launcher closes the release channel, rechecks ownership and fences a failed
start. For a named pick it records the budget outcome locally, returns the saved
epochs, and then attempts settlement. Child exit and journal
recovery can follow the response. The failure receipt uses the
original run ID even while publication is pending. A retry or maintenance pass
retries an unconfirmed release and settles deferred publication under that ID.
A status read can close a run whose starter exited.
Direct batch resume can take over that run while its saved admission and Keeper
grant remain valid. The batch registration lock serializes that takeover with rollback.
A retry retires an expired registration and returns its claim before refusing the used
run ID. A replacement uses a fresh run ID. A live supervisor keeps its registration.
A late supervisor reads the retirement under the same lock and exits with the stored
reason before entering a step.

Native writers and batches publish startup cancellations, drive reservations,
and startup refusals under the same lifecycle journal lock. This also applies
when the cancellation arrives through the legacy projection command. A settled
startup cancellation keeps its terminal receipt and stops further startup writes.

A change to a run's chain records advances the run list cursor even when the
run projection is unchanged.

A queued native batch checks ownership and records its roster before waiting for capacity. At the work cutoff, the launcher closes the pipe, fences the failed start and returns its claim within the registration budget. The launcher also returns the claim if cancellation ends the run before handoff. The lifecycle journal records supervisor start after release. A running launch reply uses `base_admitted: true` to say the Rust supervisor owns the base check, while the saved run tracks actual base admission and execution. Claim maintenance checks the current owner under the supervisor lock before releasing epochs for an ended run.
