# WRITERS-NEVER-DIE-ON-A-WAIT

plan_source: Accepted pipeline plan v1.1 A4 and the reviewed worktree-pipeline-plan-1074 spec, including both correction rounds. Rebased here against the supplied A4 incident digest and current D-7207 and D-7266/D-7267 rules. See the ship-with group at docs/specs/LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD.md:61.
base commit: 00bd13543
card SHA-256: 971c747f3f8800145a930b23367926d274e6f48b9a2c00b0a49c8d51a1cb35d3
tree SHA-256: eec4a7f19b9e022222df8fa140fbefa53db7800a85d7ae090675f8191a175bfa
evidence_after_deploy: Retain ten admission or queue records and ten matching start receipts, the destination checkout and verified head, RAM samples and measured drain time. Record the loaded-host and substituted-head refusals.

## Objective

Admit fixed-folder writer cards once on their pinned head, or retain them in an observable queue until a registered checkout can accept them.

## Decision sources

Resolve the source and receiver to the same enrolled RepoEntry and capture the source's exact clean commit before queue entry. Refuse dirty, private or unregistered transfers and verify actual HEAD on the receiver (rust/worker-core/src/hosts.rs::RepoEntry and src/plangraph/spawner/overflow.py::target_checkout). Branch tip advancement while queued does not alter the pin.

The controller-owned native queue specified in LE-QUEUED-NATIVE-SPAWN-LOSES-ITS-QUEUE-OWNER is an explicit activation prerequisite. Its order, deadline, cancellation and ownership rules are authoritative. A4 supplies validated fixed-checkout inputs and target-side result reconciliation to that queue, keeping a single durable request owner. Bind the A3 benchmark snapshot and effective required setting to the same launch identity across admission, queueing and delegation.

The receiver owns fresh RAM sampling and reservation through rust/worker-core/src/admission/ledger.rs::reserve. Under the shared ledger lock count all unmaterialized reservations against the role's measured headroom. Stale or missing capacity waits. Check the reservation and fresh floor again immediately before worker execution along with A12's final freshness and the pinned Git HEAD.

## State and ownership

The queue assigns one launch ID before forwarding and records the target, repository, pin and original deadline. The receiving ledger fences that ID under the host lock with owner PID/start identity and reserved, starting, started or failed-before-start state. Write starting before crossing the process boundary. Publish the actual run ID and verified worker HEAD once known. Retry of an existing identity reads that same receipt. Keep the unmaterialized charge until a fresh observation accounts for the running process, and release a slot after verified pre-start failure, confirmed cancellation, or safe terminal ownership proof.

An ambiguous SSH reply or controller restart queries the original target by the same launch ID, including process evidence when the receipt is incomplete. Only target proof of pre-start failure permits another attempt within the original deadline. An unresolved deadline reports acknowledged_unknown and retains the target fence for normal owner recovery. Keep the source pin until positive handoff or terminal proof and keep the target's verified ref until actual checkout ownership or safe terminal cleanup. Reconcile the original identity under the same lock. A dry run takes no queue reservation or Git ref.

## Call paths

E1 routes fixed-folder CLI and supervisor MCP admission through the same Rust typed request, using rust/pg-spawnd/src/placement.rs::checkout_spawn for the existing supervisor door. The controller hands the request to the existing native queue and retains the initial snapshot and deadline. Ordinary and forwarded admission both use the registered destination and far-end resource checks.

E2 extends the target ledger and native process start guard. Import the admitted snapshot before routing. When the forwarded ref is absent, verify the original commit in the registered destination object store and materialize an owned placement ref. Require any supplied ref to resolve to that exact commit. Keep the ref through fresh-tree setup and recheck the actual detached worker checkout, RAM reservation and A12 freshness at the child boundary before exec. U4 adds preparation and broker registration inside that checked start boundary, including continuation launches. A4 keeps the common start interface for U5.

E3 adds the fixed-checkout-admission replay subcommand to the existing plangraph binary and reconciles in the existing receiver supervisor. Use the same validator and guard in replay with fake capacity, process and clock inputs. Use the existing queued-run cancellation and owner recovery path.

The reviewed lane proposed Python bridge changes in seat_spawn.py, overflow.py and runner.py. D-7207 takes precedence here. Those files are read-only context. Implement and test the Rust doors, then require the respective caller owners' separately authorized cutover and production proof before enabling the former Python CLI route. Do not retain or add a parallel fixed-folder queue in the meanwhile.

Use the canonical source mapping name from rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path. Map new admission and replay tests to docs/operations/spawner-admission-queue.md.

- `rust/plangraph-cli/src/fixed_checkout_admission.rs -> docs/operations/spawner-admission-queue.md`
- `rust/plangraph-cli/tests/fixed_checkout_admission.rs -> docs/operations/spawner-admission-queue.md`
- `rust/pg-spawnd/tests/fixed_checkout_drain.rs -> docs/operations/spawner-admission-queue.md`

## Reuse

Call the existing controller queue for persistence, order, cancellation and deadline. Reuse the worker-core admission ledger and receiver supervisor reconciliation rather than introducing an independent capacity or queue store. Keep the verified Git object/ref transport contract in src/plangraph/spawner/overflow.py::stage_checkout_commits and the current receipt shape. Preserve existing environment-only overflow coverage at rust/pg-spawnd/tests/overflow_placed_base.rs:39 while covering the child process in the new fixed-checkout targets.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 E2 E3 | B1 | `rust/plangraph-cli/tests/fixed_checkout_admission.rs` | new | `ten_fixed_checkouts_drain_at_pinned_commit_after_floor_recovers` | Drive installed-format CLI and supervisor requests through fake capacity. Queue ten cards with no eligible host, move source HEAD, and release in waves. Require one actual start per card at the original pin within 30 fixture seconds of capacity recovery. |
| X2 | E1 E2 | B1 | `rust/pg-spawnd/tests/fixed_checkout_drain.rs` | new | `queued_forwarding_retains_admitted_benchmarks` | Publish different benchmark catalogs at both ends while waiting. Require the original bound snapshot and effective required setting at the target. |
| X3 | E2 | B2 | `rust/pg-spawnd/tests/fixed_checkout_drain.rs` | new | `competing_controllers_reserve_last_target_slot_once` | Race two controllers for one ledger slot. Require one launch, one waiter and a re-acquirable slot after verified pre-start or stale-owner failure. |
| X4 | E2 | B2 | `rust/pg-spawnd/tests/fixed_checkout_drain.rs` | new | `forwarded_no_ref_starts_at_pinned_worker_head` | Use a receiver default branch at a different commit and exercise actual fresh-tree receiver startup with no forwarded ref. Assert actual worker HEAD and refusals for missing object or mismatched ref. |
| X5 | E2 | B2 | `rust/pg-spawnd/tests/fixed_checkout_drain.rs` | new | `fresh_tree_handoff_rechecks_head_and_floor_before_exec` | Change the attempt HEAD or reduce RAM after parent admission. The detached receiver must start no worker, release its safe pre-start state and retain the original queue deadline. |
| X6 | E3 | B2 | `rust/pg-spawnd/tests/fixed_checkout_drain.rs` | new | `lost_remote_launch_receipt_reconciles_without_second_start` | Lose the first reply, restart and require one actual start and the original run ID. Exercise unresolved deadline and positive pre-start failure as distinct outcomes. |
| X7 | E1 E2 | B2 | `rust/plangraph-cli/tests/fixed_checkout_admission.rs` | new | `fixed_checkout_refusal_and_crash_release_reservation` | Exercise unregistered, dirty and wrong-repo inputs, cancellation, expiry, target refusal and confirmed dead owner. |
| X8 | E1 | B2 | `rust/plangraph-cli/tests/fixed_checkout_admission.rs` | new | `fixed_checkout_preview_is_read_only` | Verify a preview creates neither queue state nor target slot nor owned ref. Repeat with an unregistered checkout and substituted head. |

## Non-goals

Existing follow-ups for disk waits, automatic stale-base repair, duplicate batches and remote native resume keep their established owners. Review-specific admission and post-start build, review and CI waits keep their current lifecycle. The historical queue bridge is outside this write scope.

## Acceptance

Run the focused targets with both freshly built binaries. Use rust/test_support/python.rs::use_cargo_binary where available or inject the absolute freshly built binary paths. For the authorized replay pass one versioned manifest with relative artifact paths, digests, original pinned heads, ordered capacity and transport events, and expected launch and refusal receipts. Reject missing or mismatched manifest members before launch. Run the documented fixed-checkout-admission replay command against that bundle. Match one reported start to each of the ten cards, all within the configured drain bound, with fresh target RAM and exact worker HEAD. Publish the sanitized queue, floor and launch evidence.

Preserve the reviewed A3, A4, U4, U5 dependency order and integration exercise with A12's bound launch input. Coordinate publication under the current protected-main queue policy. Keep the earlier A4 correction requirements for common process start, benchmark snapshots, deduplicated target launch and fresh-tree validation.

```sh
cargo build --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd && sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test fixed_checkout_admission ten_fixed_checkouts_drain_at_pinned_commit_after_floor_recovers; one pg-spawnd --test fixed_checkout_drain queued_forwarding_retains_admitted_benchmarks; one pg-spawnd --test fixed_checkout_drain competing_controllers_reserve_last_target_slot_once; one pg-spawnd --test fixed_checkout_drain forwarded_no_ref_starts_at_pinned_worker_head; one pg-spawnd --test fixed_checkout_drain fresh_tree_handoff_rechecks_head_and_floor_before_exec; one pg-spawnd --test fixed_checkout_drain lost_remote_launch_receipt_reconciles_without_second_start; one plangraph-cli --test fixed_checkout_admission fixed_checkout_refusal_and_crash_release_reservation; one plangraph-cli --test fixed_checkout_admission fixed_checkout_preview_is_read_only'
```

## Open questions

- Q1. What live drain bound is approved? Options: an enqueue deadline or a bound from the first eligible capacity sample with a separate waiting alert. Default: measure both and use the first eligible sample for the drain objective. The fixture uses 30 seconds.
- Q2. Which approved migration will switch the frozen legacy caller to the shared Rust process start? Options: a separately scoped Rust migration or delay activation until the caller's own port lands. Default: keep that route gated until the production caller evidence passes.
- Q3. Must the incident-specific disk, stale-base and duplicate-batch fixes land with A4? Options: consume their existing contracts as separate prerequisites or coordinate an explicit joint rollout. Default: separate owners and shared-path verification.
