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
The detached caller shares its 180-second admission window with the registration.
When a queued request is placed remotely, its window starts anew as forwarding
begins. Requests forwarded without queuing keep their original start time.
For a local launch, `launch.admission_until` is required and is expressed in
seconds on the host's `CLOCK_MONOTONIC` clock. The cutoff must fall within the
next 180 seconds.
Git and Keeper calls stop early enough to replay and return a late grant. The
final SSH hop carries the remaining seconds, a target uptime sample, and a run ID.
The relay runs `pg-spawnd lane-admit --clock` in the launch checkout with its
environment file on both SSH paths. It resolves the helper on `PATH`, then in
`~/.local/bin`. The command prints the boot ID and uptime in seconds. A failed or
unreadable probe refuses placement before launch. The dispatcher can try another
host or settle the queued request without a remote owner.
The final command checks the adapter loaded in the same Python process that
invokes it. A receiver without the forwarded registration field refuses the
launch. Rust verifies that the adapter returns the forwarded run ID.
The target reads `PG_SPAWND_BATCH_ADAPTER_UNTIL` as
`boot-id:uptime-seconds:remaining-seconds` and refuses unreadable values.
The target checks its boot identity and counts the time spent opening the final
SSH channel against the budget. It rechecks the suspend-aware clock before
spawning the supervisor and on both sides of the durable handoff write. If
ownership publication crosses the cutoff, the supervisor ends the run and
returns the grants before entering the runner. If the reply is lost, the origin
records when it sent the launch and waits under the forwarded run ID. The
target saves sandbox and registration refusals under that ID, and its record
supplies the writer's actual start time when the origin adopts a successful launch.
The private request carries the state selected by `--state`.
After publication, the receipt identifies the durable run while the supervisor
prepares the checkout.
When a direct spawn's positive wait expires, it returns the latest record of the admitted run.
The first receipt includes the session recipient and wait command. Its branches,
paths and commit identities remain exact while credentials are masked.
The `lane-admit` verb receives batch registration in a `launch` object. The
published record carries the starter's PID, process start and stderr path until
the native supervisor takes ownership. Capacity reconciliation closes a run
whose starter exited before that handoff. Retry and daemon maintenance return
the abandoned run's epochs.
A replacement uses a fresh run ID. A retry that reuses the abandoned run ID receives
a refusal. A live supervisor keeps its registration. A late supervisor reads the
retirement under the same lock and exits with the stored reason before entering a step.

Native writers and batches publish startup cancellations, drive reservations,
and startup refusals under the same lifecycle journal lock. This also applies
when the cancellation arrives through the legacy projection command. A settled
startup cancellation keeps its terminal receipt and stops further startup writes.

A change to a run's chain records advances the run list cursor even when the
run projection is unchanged.

A queued native batch checks ownership and records its roster before waiting for capacity. The supervisor must claim ownership before the stored monotonic work cutoff for the current boot. Rollback stops and reaps a child that failed to take ownership even if the admission lock remains busy. A running launch reply uses `base_admitted: true` to say the Rust supervisor owns the base check, while the saved run tracks actual base admission and execution.
