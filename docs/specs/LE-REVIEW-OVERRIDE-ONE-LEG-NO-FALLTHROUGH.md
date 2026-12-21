# LE-REVIEW-OVERRIDE-ONE-LEG-NO-FALLTHROUGH

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-OVERRIDE-ONE-LEG-NO-FALLTHROUGH, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 515cc9c3b8a39c5594da3ec21981b8f912a47934a2f7ac29e461023849592aa8.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 9d5f7535963d7cfb58b635b08f1d91ceb546c9a2a2af697d766243d76888513e
- tree SHA-256. 27f788a4874c65e2718bbbb6a2bab7d5a4c0a8b70ce9ef9275b032854a1b2bd5
- evidence_after_deploy. No deploy step specified. Normal CI and independent code review supply merge evidence.

## Objective

Fall through from an expired-key review override and keep that leg unavailable until a matching probe recovers it.

## Decision sources

D-6504 applies to the one-leg plan with `p_source=override` and a typed provider 401 with the expired-key cause for its admitted attempt. A bare status or quoted answer text carries no authority. `rust/pg-spawnd/src/seat_admission.rs::automatic_review`, `rust/pg-spawnd/src/selected_review.rs::dispatch` and the spawn tool schema already carry `no_fallthrough`. That boolean is a hard stop for this item. A preference override has it absent or false. Explicit leg selection alone is the preference under this item, subject to the existing part, family and candidate constraints. Preserve the parent's policy when a part child itself is marked no-fallthrough.

## State and ownership

Use the existing worker's leg-state SQLite database and `leg_events` table. The Rust review-auth module owns the booking and recovery semantics for the new typed cause. Write status 401, source `harness-auth` and the constant body `key_expired`, using the same leg key normalization as the admitted leg and scheduled probe. The item asks for a leg to be marked down. Use that worker's resolved leg identity with NULL account and combo, matching the legacy host-local authentication row. Preserve account/combo semantics for existing quota and unrelated healthy evidence. The unchanged Python status reader treats the new booking as down under its existing auth label. Rust emits the specific cause and checks the booking for counted review admission. Use a short transaction and a verified probe-generation fence on the same ledger. The Rust probe adapter reads the current booking identity before invoking the existing probe, then records a typed successful recovery for that same identity only on a matching successful fresh probe. A newer booking, a different leg or a scoped runner success cannot retire the active Rust booking. Preserve the ordinary provider-probe and quota events. On a failed booking write, record the infrastructure error and exclude that leg for the rest of the current run.

Serialize after the seat-pool and item-key launch changes, and before LE-REVIEW-PROBE-UNIT-NO-HARNESS-PATH if both change the scheduled unit contract. Update the unit inventory fixture when moving its command boundary.

## Call paths

- E1. Add the typed outcome at `rust/pg-spawnd/src/review_retry.rs::hook_with_group`. When a preference was the failed one-leg override, rerun the ordinary role-review planning door with leg and model override fields removed, preserving the original head, writer-family exclusion, host, part and admission constraints. Feed it through `rust/pg-spawnd/src/review_route.rs::select` and filter the already attempted leg and active auth bookings before dispatch. Keep the original request and record `auth_fallthrough` on the previous attempt. Keep an explicit no-fallthrough run terminal.

- E2. Extend the existing Rust probe bridge at `rust/pg-spawnd/src/placement.rs::probe` and expose a distinct scheduled review-leg probe verb through `rust/pg-spawnd/src/cli.rs::execute`. The systemd review unit calls that verb, which invokes the unchanged Python reviewer probe and attaches verified success to the captured booking generation. Preserve probe timeout, exit code, no-harness no-state behavior and existing leg diagnostics. Use the same Rust predicate on preview, new automatic route and explicit receiving-host launch admission. The booking and its evidence survive restarts in the worker's existing database.

Before a scheduled or manual probe, read any existing auth booking without creating a database. An all-harnesses-missing probe must leave the state directory unchanged. A successful probe may retire only the matching booking generation captured before the probe.

## Reuse

Read the actual event table and compatibility behavior at `src/plangraph/routing_support/leg_state.py::record_auth_required`, `src/plangraph/routing_support/leg_state.py::leg_status` and `src/plangraph/routing_support/leg_state.py::record_probe_pass`. Keep the existing SQLite schema, table and permissions, and add the already workspace-pinned SQLite library as a direct dependency of the Rust adapter. The reason is an event value, with no alternate registry or migration. The current probe wrapper remains the execution authority.

## Tests

- X1. E1, changed. cargo target review_override_auth::expired_override_uses_next_eligible_review_leg. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_override_auth.rs` (new). Drive a one-leg preference override without the flag, then the same request with no-fallthrough true. Check the next ordinary eligible leg, exact head and recorded attempt reason in the first case and zero replacements in the second. Bare status prose and a filtered-out family are controls.

- X2. E2, changed. cargo target review_override_auth::route_skips_expired_identity_until_matching_probe_passes. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_override_auth.rs` (new). Observe a real scoped-by-worker 401 ledger booking with persisted cause, then a later plan and explicit launch admission. Try a wrong-leg probe, a scoped runner success, and a probe that captured the earlier booking before a new refusal. Require the leg to stay down in all three cases. A fresh successful review probe of the current booking restores eligibility without changing quota state.

## Non-goals

Provider content-filter refusal handling stays terminal. No registry reorder or account configuration change.

## Open questions

- Q1. Which operational callers adopt the Rust probe wrapper first? A. Scheduled review probe and Rust probe API together. B. Ship both entry points, then enable scheduled recovery after a verified host rollout. Default A. Explicit no-fallthrough is settled by the existing wire contract.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The selected next leg runs once and the review attempt projects auth_fallthrough. | X1 |
| B2 | E2 | A later route skips the expired identity until a matching successful probe. | X2 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_auth.rs`, `rust/pg-spawnd/tests/review_override_auth.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
