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
After the sandbox probe, the launcher calls Rust on a worker thread. Rust
replays a saved registration before admission, then checks the lane and claims
the batch under its own lock. Under the host lock it checks for replay again,
counts places using the admitted roster, and publishes the supervisor request
and journaled run record. A failed registration or supervisor start returns
only the epochs the launch acquired. A failed supervisor start also saves the reason as `error`
so `plangraph-spawn spawn --wait` can print it.
Direct registration has a 60-second limit. Batch registration has an 11-minute
limit, including the existing claim retry window of up to 10 minutes and time
for rollback. Its Git and Keeper calls share the registration deadline. The launcher waits 65 seconds for ordinary admission and abort, and 720 seconds for a registration with a `batch_steps` object. Forwarded batch launches give the SSH launch call 810 seconds. After staging or a refused host, the adapter starts a batch only when its remaining budget covers the launch and cleanup. The private request carries the registration state directory so the supervisor and step runner use the state selected by `--state`.

Named feeder picks travel on the card as `chain_pick`, `pick_digest` and
`pick_sender_host`. Before taking either admission lock or claiming, the
launcher resolves the base ref under its work deadline. The placed launcher
checks that commit against the Keeper admission and uses the new run ID when
it writes `chain/pick.json` before publishing the run. A replay compares the
saved pick, authorization, checkout and pinned commit to the incoming values.
A new placement branch at the same commit can recover the existing registration. The
supplied brief stays bound to the pick digest. When the
runner renders the writer's instructions, it uses the run owner's status file.
The first receipt includes the session recipient and wait command. Its branches,
paths and commit identities remain exact while credentials are masked.
The `lane-admit` verb receives registration in a `launch` object and returns a
lane-check response when called without it.

Native writers and batches publish startup cancellations, drive reservations,
and startup refusals under the same lifecycle journal lock. This also applies
when the cancellation arrives through the legacy projection command. A settled
startup cancellation keeps its terminal receipt and stops further startup writes.

A change to a run's chain records advances the run list cursor even when the
run projection is unchanged.
