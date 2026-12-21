# LE-REVIEW-OVERRIDE-ONE-LEG-NO-FALLTHROUGH

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-OVERRIDE-ONE-LEG-NO-FALLTHROUGH, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 4b6c48201dbf28eb33c258144bc534b451a14095c088ca100a53726e885951c7.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 04dfbdbfdba741447496c77247e40db3afe594271888aea0dc3e7c38708b443b
- tree SHA-256. c3b39e601ff4196386f9a608897a9e30638290b9d76299105378db3bcdd7cbd1
- evidence_after_deploy. No deploy step specified. Normal CI and independent code review supply merge evidence.

## Objective

Fall through from an expired-key review override and keep that leg unavailable until a matching probe recovers it.

## Decision sources

D-6504 applies to the one-leg plan with `p_source=override` and a typed provider 401 with the expired-key cause for its admitted attempt. A bare status or quoted answer text carries no authority. `rust/pg-spawnd/src/seat_admission.rs::automatic_review`, `rust/pg-spawnd/src/selected_review.rs::dispatch` and the spawn tool schema already carry `no_fallthrough`. That boolean is a hard stop for this item. A preference override has it absent or false. Explicit leg selection alone is the preference under this item, subject to the existing part, family and candidate constraints. Preserve the parent's policy when a part child itself is marked no-fallthrough.

## State and ownership

Use the existing per-worker leg-state SQLite database. Add a Rust-owned review_auth_events table in that database. Store an immutable increasing booking ID, canonical leg key, kind and the fixed cause key_expired. A typed recovery event names the exact booking ID it closes. Only the Rust probe owner appends a recovery, after checking that this invocation positively verified the exact leg and comparing its captured ID with the newest booking inside the same transaction. A newer authenticated 401 creates a new generation. The native predicate considers only the newest matching typed booking and a typed recovery for that ID. No row in legacy leg_events supplies clearing evidence.

For unchanged Python readers, project the active hold as an ordinary NULL-account, NULL-combo harness-auth row tagged with the reserved caller rust-review-auth-hold and the fixed body key_expired. Create the projection in the booking transaction. That transaction also projects over any already-present provider-probe row for the same key whose timestamp could sort ahead of the booking. Own a SQLite AFTER INSERT trigger on leg_events for this projection. While a typed hold is active, each inserted same-key provider-probe 200 gets one global harness-auth projection at the same timestamp with a higher row ID. The existing Python reader picks it for every account/combo, including after a scoped runner success or a stale Python probe. Store the original 200 intact for legacy liveness and quota. The reserved caller stays distinct from review-probe, so an auth projection does not suppress the scheduled probe at `src/plangraph/spawner/leg_probe.py:658`. Trigger writes are restricted to provider-probe inputs, so projection rows do not recurse. The projection carries the legacy label auth_required, and the body and native report identify key_expired. The projection and its trigger are a compatibility view of the Rust hold and supply no independent booking authority.

On verified recovery, append the matching typed recovery and remove only this key's Rust-tagged projection rows in that transaction. Never remove ordinary probe evidence or another authentication producer's rows. A stale recovery changes neither the typed hold nor its projection. Install the schema and trigger atomically with the first verified booking, preserving the legacy table, permissions and NULL-scope behavior. A valid database predating the new schema has no typed hold. A failure to query an existing typed table refuses counted admission, and a failed booking still excludes the failed leg in the current run. The active hold and compatibility projection survive restart.

Serialize after the seat-pool and item-key launch changes and before the systemd inventory item if both touch the reviewer probe unit. Roll out the Rust executable before enabling the scheduled wrapper.

## Call paths

- E1. Add the typed outcome at `rust/pg-spawnd/src/review_retry.rs::hook_with_group`. When a preference was the failed one-leg override, rerun the ordinary role-review planning door with leg and model override fields removed, preserving the original head, writer-family exclusion, host, part and admission constraints. Feed it through `rust/pg-spawnd/src/review_route.rs::select` and filter the already attempted leg and active auth bookings before dispatch. Keep the original request and record `auth_fallthrough` on the previous attempt. Keep an explicit no-fallthrough run terminal.

- E2. Extend the existing Rust probe bridge at `rust/pg-spawnd/src/placement.rs::probe` and expose a distinct scheduled review-leg probe verb through `rust/pg-spawnd/src/cli.rs::execute`. The systemd review unit calls that verb, which invokes the unchanged Python harness probe and attaches a typed recovery to the captured booking only if this invocation returns a positive authenticated result for the exact leg. Keep the Python probe's ordinary ledger writes unchanged. Preserve timeout, exit code, all-harnesses-missing no-state behavior and existing diagnostics. Use the Rust predicate in route preview and receiving-host admission. Direct Python readers see the protected legacy projection from the same database even during the interval between the Python probe write and the Rust wrapper's recovery check.

Before a scheduled or manual probe, read any existing auth booking without creating a database. An all-harnesses-missing probe must leave the state directory unchanged. For a stale-probe race, re-read the active booking in the recovery transaction and reject a recovery for any older booking. Keep the result and the Python liveness row as observation only.

## Reuse

The legacy status reader orders by timestamp then row ID and selects the newest eligible harness-auth or provider-probe row at `src/plangraph/routing_support/leg_state.py:370` and `src/plangraph/routing_support/leg_state.py:375`. The trigger projection follows those existing rules. The provider-probe insert in `src/plangraph/routing_support/leg_state.py::record_probe_pass` and quota updates stay intact. The new typed ledger owns only the expired-key cause. Keep the same database permissions as `src/plangraph/routing_support/private_io.py::secure_sqlite_files`. Declare rusqlite version 0.37 with the bundled feature as a direct pg-spawnd dependency, matching `rust/plangraph-cli/Cargo.toml:21`, and include the lockfile update.

## Tests

- X1. E1, changed. cargo target review_override_auth::expired_override_uses_next_eligible_review_leg. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_override_auth.rs` (new). Drive a one-leg preference override without the flag, then the same request with no-fallthrough true. Check the next ordinary eligible leg, exact head and recorded attempt reason in the first case and zero replacements in the second. Bare status prose and a filtered-out family are controls.

- X2. E2, changed. cargo target review_override_auth::route_skips_expired_identity_until_matching_probe_passes. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_override_auth.rs` (new). Drive the real Rust-wrapped Python probe and both Rust and Python status readers against the same SQLite fixture. Book N, start a probe at N, book N+1, then let the original Python probe write its ordinary 200 and finish. Verify both readers and explicit receiving-host admission still treat the leg as down. Then exercise a newer scoped runner 200 and a wrong-leg completion and assert parity again. Run a fresh successful exact-leg probe that captured N+1 and require one matching typed recovery, both readers clear, restart persistence and no quota mutation by auth booking, projection or recovery. Prove the all-harnesses-missing probe leaves an empty state untouched.

## Non-goals

Provider content-filter refusal handling stays terminal. No registry reorder or account configuration change.

Keep the Python probe and status reader frozen. The Rust transaction supplies their existing row shapes.

## Open questions

- Q1. Which operational callers adopt the Rust probe wrapper first? A. Scheduled review probe and Rust probe API together. B. Ship both entry points, then enable scheduled recovery after a verified host rollout. Default A. Explicit no-fallthrough is settled by the existing wire contract.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The selected next leg runs once and the review attempt projects auth_fallthrough. | X1 |
| B2 | E2 | Rust and Python keep the leg down until the exact active booking has a matching typed recovery. | X2 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_auth.rs`, `rust/pg-spawnd/tests/review_override_auth.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.

Drive the unmodified Python reader before the Rust probe wrapper returns, after a stale return and after a matching recovery. Assert one booking generation remains authoritative and preserved ordinary probe rows are still visible for liveness reporting.
