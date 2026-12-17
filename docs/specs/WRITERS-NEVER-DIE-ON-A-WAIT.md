# WRITERS-NEVER-DIE-ON-A-WAIT

plan_source: Accepted pipeline plan v1.1, A4 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after A12, with A3 first in the shared PR, D-7251)

Start the shared PR on main with A12 included, or stack on A12's pushed head under D-7251 while it is unlanded. The recorded base commit is the source-validation baseline.

card SHA-256: d96d781e82acb6b5d798dafa747d7274bd45a47a451ba806fec2daed69200cea

tree SHA-256: 6383fb4d4477000cf24e10271ef6be09ae999513dedf1c9b09c4aa7c83ff90ee

evidence_after_deploy: Replay ten synthetic fixed-folder cards through the installed spawner with controlled capacity, then replay an operator-supplied bundle and attach the queue drain, floor and exact-start receipt summary.

## Objective

Admit or queue ten fixed-folder writer cards and execute each exact pinned commit on a registered checkout while respecting the RAM floor.

## Decision sources

- Accepted plan §3 A4, MAP2 A4 and plan review r1 B18/A3/A4 require a registered alternate checkout, pinned head, real start and bounded drain. Resolve source and target under the same canonical repository ID using `rust/worker-core/src/hosts.rs::RepoEntry` and `overflow.py::repos_public` / `target_checkout`. Pin a clean source checkout before queue entry. A dirty source, private or unregistered checkout refuses transfer.
- The queue lock at `src/plangraph/spawner/seat_spawn.py:197` only orders requests and `overflow.py:227` excludes outstanding reservations. Use the executing host's shared `rust/worker-core/src/admission/ledger.rs:19` for atomic target-side sampling and reservation. Count all unmaterialized reservations against fresh role-specific RAM headroom under the ledger lock. Stale/unknown readings return capacity wait. At final start, validate the original reservation against a new sample and the pinned attempt worktree. Expiry preserves the controller queue's original deadline and `retry_at` behavior.

## State and ownership

The existing controller queue owns queue order, deadline, cancellation and reconciling the exact original remote attempt. It assigns a stable launch ID before forwarding and records the executing host, repository ID, full commit and pin. The target atomically claims that ID under the host ledger lock, recording owner PID/start identity and states reserved, starting, started or failed-before-start. Persist `starting` before crossing the process boundary and publish the target's actual run ID and verified `HEAD` after start. Replays of the same ID return that state and never start a second worker. Retain the reservation through start until a fresh sample accounts for the live PID and releases or replaces its unmaterialized charge. Release on verified pre-start failure, cancellation, expiry or dead owner with confirmed no live process. Extend the ledger's pruning to expire unused pre-start reservations at the original queue deadline and to retain every unresolved start behind its durable launch ID.

A lost SSH or malformed reply can follow an actual start (`overflow.py:828`). The controller queries the original target by the stable launch ID through the target record, with process/owner-start evidence where the receipt is incomplete. A lost reply alone permits no alternate launch. Only target proof of failure before spawn can permit another authorized attempt while the queue deadline remains. At deadline report stable `acknowledged_unknown` if proof is unavailable and continue existing owner recovery against that ID. Keep the source pin through target handoff or terminal proof. The target retains its verified ref until actual worktree ownership or terminal cleanup. Following restart, the target reconciler takes the same ledger lock and checks the recorded owner and launched process group before settling. Expire capacity and pins after proved pre-start failure, known worker termination or positive handoff as above. An unreachable target leaves its unresolved start fenced and charged locally until the target can reconcile it. Keep the final launch-ID receipt or tombstone for normal run retention. A dry run allocates neither a queue record nor a ledger/ref reservation.

## Call paths

CLI spawn and supervisor MCP `placement::checkout_spawn` use the shared fixed-checkout Rust admission at the controller and on the target. Port the affected controller and target paths at `seat_spawn::admit`, `overflow::remote_spawn` and the runner's shared process start boundary, with one Python call line per cutover under `Python-Edit: D-7250`. Use the same typed attempt for local, forwarded and queued starts. Carry A3's verified benchmark rows and effective required setting under the stable launch ID through queueing, retries and detached worker handoff. Preserve the A3 snapshot across a capacity wait and any authorized transfer retry. The target must import it before routing. Fresh-tree admission at `seat_spawn.py:657` can precede the handoff (`seat_spawn.py:27,686`), so pass the admitted attempt to its detached child and have the actual Rust launch guard check the target reservation, fresh floor and exact worktree immediately before process spawn. Keep the old queue/capacity refusal behavior through that guard. This is the single Rust process-start wrapper at `src/plangraph/spawner/runner.py:488`. Preserve A12's final freshness revalidation before start. U4 adds its preparation call inside the common pre-render boundary and binds its broker inside this checked start, including for direct continuation launches. Apply the fixed-checkout checks when the typed attempt has a reservation. Every admitted ordinary harness start uses the common wrapper. On changed HEAD or a failed floor, release the pre-start slot and refuse or return to the same queue without starting.

On receipt, materialize a validated ref in the existing placement namespace and verify it resolves to the admitted full commit in the registered target object store. If no ref was forwarded, verify the local object and create the owned ref or stage the exact object through `overflow::stage_checkout_commits`; unavailable objects refuse. The legacy receiver drops a raw SHA at `src/plangraph/spawner/git_guard.py:280`, so pass the verified placement ref to its worktree path and verify actual worker HEAD, including when its default branch differs. Carry the identity through transfer, local fallback and fresh-tree worker launch. E03 is the shared CLI/Python MCP launch and E09 is the supervisor fixed-checkout branch. Review-specific admission is outside this writer repair.

## Reuse

Reuse `overflow::stage_checkout_commits`, the target receipt/run lookup and the current queue owner/deadline. Extend the shared target ledger rather than minting a second capacity store. Commit `7ba56da30` improved the transmitted value, and `rust/pg-spawnd/tests/overflow_placed_base.rs:39` covers the environment alone. Keep that coverage and add the worker-side test. MAP2's `1b5e9b119` concerns post-start build, review and check waiting and stays with that work. The P10 A12 repair lands separately. Preserve its writer freshness inputs where the receiving worktree boundary overlaps.

## Tests

- `ten_fixed_checkouts_drain_at_pinned_commit_after_floor_recovers` drives production CLI and supervisor MCP with a fake target worker/clock. Queue ten cards below floor, move source HEAD, release capacity in waves and require ten starts at the original commit by a 30-second fixture deadline. Assert reservations and fresh floor on each start.
- `queued_forwarding_retains_admitted_benchmarks` drives public fixed-checkout queueing and forwarding, publishes a conflicting controller and worker catalog while waiting, then verifies at the target the original snapshot ID and required setting bound to the launch ID.
- `competing_controllers_reserve_the_last_target_slot_once` races two controllers against one target ledger, verifies a single start and a queued loser, and exercises release after verified stale owner and pre-start failure.
- `forwarded_no_ref_starts_at_pinned_head_on_real_worker_worktree` makes the worker default differ, enters the actual fresh-worktree receiver with no transfer ref, and checks the fake worker's actual HEAD. Missing object and mismatched ref refuse. Retain the original environment assertion.
- `fresh_tree_handoff_rechecks_head_and_floor_before_worker_exec` changes the attempt HEAD and drops RAM after successful parent admission in separate cases. Drive the detached child path and assert no worker process before re-admission, no leaked pin/reservation and the unchanged queue deadline.
- `lost_remote_launch_receipt_reconciles_without_second_start` drops the first reply after the target starts, restarts controller reconciliation and verifies one actual start, the original run ID and eventual pin/ledger cleanup. Also exercise unresolved deadline and proved pre-start failure.
- `fixed_checkout_refusal_and_crash_release_reservation` and `fixed_checkout_preview_is_read_only` exercise wrong repo, unregistered/dirty checkout, cancellation, expiry, target refusal, dead-owner cleanup and dry-run, preserving the existing same-repository coverage.

## Non-goals

Retain current routing and review authorization. Post-start native build, review and CI waits keep their own lifecycle.

## Acceptance

Run the card's focused Rust targets. Both local and forwarded fixture paths must use the freshly built `CARGO_BIN_EXE_plangraph` from the plangraph-cli integration target and a freshly built `pg-spawnd`, using `rust/test_support/python.rs::use_cargo_binary` or explicitly injected binary paths. The old pg-spawnd-only setup at `rust/pg-spawnd/tests/overflow_placed_base.rs:8` cannot exercise the new plangraph subcommand by itself.

The authorized controller operator packs `manifest.json` v1 from CLI/MCP card requests, controller queue records, target registry/placement receipts and sampled capacity/worker observations. Include ordered cases with relative file names and SHA-256, synthetic IDs for public fixtures, admitted full commits, clock origin/deadline/floor, ordered memory and transport events, and expected launch IDs/outcomes or named missing sources. Invoke `plangraph fixed-checkout-admission replay --bundle DIR` offline using the tested production admission and launch guard with fake worker/clock. Validate relative members and digests, and attach the sanitized queue, floor and exact-start receipt summary.

Add source-to-doc mappings for the new Rust paths. Use `Gate-Edit: D-7247` for protected gate-path changes.

Implement A3, then A4, U4 and U5 in one batch-4 PR. A4 owns the checked process start; U4 adds preparation and broker registration inside that launch contract, and U5 extends the broker.

Ship with: LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED, LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS, LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD
