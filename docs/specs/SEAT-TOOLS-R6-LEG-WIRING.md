# SEAT-TOOLS-R6-LEG-WIRING

- plan_source. Supplied keeper item plangraph:SEAT-TOOLS-R6-LEG-WIRING, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 625568fc69048f9bd9f76c2ceae5df6063f5767c8f24b4e30ffae63aa7d39f1b
- tree SHA-256. f5929308913530ee9c0f7f53861516c2cf4d6b90c4c89b4bf8c1614e6da1ffdd
- evidence_after_deploy. After authorized activation, attach a sanitized test run receipt on the approved qodercli leg.

## Objective

Run authorized tools-mode reviews in the pinned seat lease and record attributable test outcomes.

## Decision sources

R5 is complete. docs/workspace-resolver.md:3–8 puts lifecycle membership proof under the trusted R6 supervisor. rust/worker-core/src/seat_pool.rs::prepare_seat and rust/worker-core/src/seat_pool.rs::finish_seat are callable from pg-spawnd. Keep the registry as the authority for qodercli and Haiku. src/plangraph/review/qoder.py:1 remains the tool-less adapter. LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH owns the common Rust search policy and prompt validation, and lands before this card.

## State and ownership

The current admission grant owns repo, seat slot, run and attempt. Before spawning, the trusted owner pins checkout and venv roots and persists group_empty=false using the current scoped lifecycle record. The supervisor binds the verified process scope or Job to the attempt. It records group_empty=true only on positive empty membership for that same group, after the owning process group drains. A terminal status, missing group or merely absent survivors field cannot prove emptiness. A refusal or uncertain inspection keeps the lease occupied for the existing reclaim path. For an attempt that never spawned any child, release only through the existing pre-launch rollback. A new attempt cannot overwrite or use another group’s proof. After the true record persists, run finish_seat, publish the provenance outcome, and release the exact grant only after successful verification or verified owner cleanup.

## Call paths

- E1. In rust/pg-spawnd/src/runs.rs::Runs::start_prepared and the equivalent fallback path in rust/pg-spawnd/src/review_retry.rs, prepare the approved tools-mode seat after admission and before its child runs. The split route already calls start_prepared via rust/pg-spawnd/src/review_part_launch.rs::start. Pass qodercli through the approved ACP adapter with the leased cwd and repo venv. In rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch, carry the resolved tools-mode route and approved adapter selection into the typed launch request. The lease owner sets and verifies the leased cwd and venv before starting that prepared request. Update docs/routing.md with how the supervisor proof and deferred lease release affect fallback eligibility. Keep it consistent with the mapping for rust/worker-core/src/run/monitor.rs. Preserve Haiku route selection and inline-only behavior. Keep the tool allowlist and checkout policy in the LE seat owner’s common API. Use rust/worker-core/src/run/monitor.rs to obtain positive scope or Job emptiness on immediate exit and delayed drain. Extend rust/worker-core/src/run/supervise.rs::FinishHook with a trusted proof handoff, then record through rust/worker-core/src/writer_cleanup.rs::save_lifecycle before finish_seat. Use private attempt identity and idempotent writes on retry.

- E2. Extend rust/pg-spawnd/src/review_check_receipt.rs::observe’s receipt boundary with a bounded tool-test outcome on the same run, attempt and head. Preserve the existing selected-test success-only validation and its consumers. The general seat receipt adds command exit, reported counts or unavailable with reason, and provenance. Never grant selected-test credit for a failed command, missing count or reviewer prose.

## Reuse

Use rust/worker-core/src/seat_pool.rs::SeatProof, rust/worker-core/src/run/group.rs::stop_group and the existing empty-membership polling in rust/worker-core/src/run/monitor.rs:342. Use rust/worker-core/src/writer_cleanup.rs::LifecycleRecord and rust/worker-core/src/writer_cleanup.rs::save_lifecycle as the durable recording API. Extend its existing record type only if necessary to bind attempt generation while keeping older cleanup records readable. Use rust/pg-spawnd/src/review_cargo.rs::finishing for the existing Cargo resource retention. The shared Rust receipt remains the structured authority. rust/pg-spawnd/src/review_test_evidence.rs::reported still reports prose and cannot produce execution credit.

Publish the validated record before rust/worker-core/src/seat_pool.rs::finish_seat. Reuse the active-grant release path for the exact run, PID and start identity. Preserve current consumers of the selected-test receipt schema.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E2, changed. cargo target review_tools_seat::qoder_tools_fixture_uses_leased_checkout_and_venv_with_test_evidence. Asserts B1's observable. New test in rust/pg-spawnd/tests/review_tools_seat.rs. Drive actual qodercli dispatch and a bounded test in a leased repo/venv, refuse an external fixture path and verify the same trusted receipt captures exact head, attempt, exit and counts. Check failed exit and unavailable counts never satisfy the required selected-test predicate.
- X2. E1, changed. cargo target review_tools_seat::haiku_retains_route_and_failed_attempt_cleans_lease. Asserts B2's observable. New test in rust/pg-spawnd/tests/review_tools_seat.rs. Preserve the Haiku route and exercise normal completion, failed start, unknown membership and delayed survivor drain. Assert group_empty begins false, is saved true only after proof, and finish_seat precedes grant release. Verify a stale attempt callback cannot admit a new owner.

## Non-goals

Keep Python frozen and registry activation separately owned. Preserve active grant authority and route selection.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | Managed qoder fixture uses the pinned checkout and repo venv, denies external paths and yields recorded exit and counts. | X1 |
| B2 | E1 | Haiku routing is preserved and retries and failures settle the original grant safely. | X2 |

Run the card’s check command: `for selected in 'binary(=review_tools_seat) & test(=qoder_tools_fixture_uses_leased_checkout_and_venv_with_test_evidence)' 'binary(=review_tools_seat) & test(=haiku_retains_route_and_failed_attempt_cleans_lease)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-spawnd -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:REVIEW-TOOLS-SEAT-DOCS-MAP and lands its mapping of rust/pg-spawnd/tests/review_tools_seat.rs to docs/spawner-seats.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit. This slice follows the review-search slice, including their shared docs/SPAWNER.md edit.

## Open questions

- Q1. Which existing qodercli tools route and venv source is approved? A (default) Keep routing in the current registry and require the approved ACP route and explicit binding in the managed runner. B If the registered route lacks those capabilities, scope a separately approved adapter/configuration change before dispatch.
