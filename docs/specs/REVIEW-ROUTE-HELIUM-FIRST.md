# Prefer Gemini Helium on ordinary native reviews

plan_source: D-7366 option b, with the D-7362 and D-7363 review preference
base commit: 228a53b08 (reviewed reproducer). Implement after the T8 replay lands with the swap removed.
card SHA-256: 26edfe05b934aa5e9f2555255537398aef5760217ac44fef8e270c46eb12b360
tree SHA-256: 2f2ede453b6ec9b4648ea5e4c56648089bd5215e5c9d4d024fd32e4e0ce90f45
evidence_after_deploy: Record the exact candidate head, the ordinary and guarded preview receipts, and the queued-seat fallback test and CI receipt.

## Objective

Prefer Gemini Helium high, then Muse Ember at max effort, then SubQ on ordinary native review routes. Offer Sonnet after those admitted seats. Preserve the planner order for protected cards and the supervisor fallback if a queued CLI selector becomes unavailable.

## Decision sources

- D-7366 option b separates the model preference from the native spawner and worker replay. The reviewed implementation is evidence for the failure, especially the two selector messages and the queue match in `rust/pg-spawnd/src/review_route.rs::select` and `rust/pg-spawnd/src/seat_admission.rs::admit_with_order`.
- D-7362 and D-7363 apply the preference among admitted candidates. The D-7340 required chain lives in `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS`. The planner's protected precedence is visible in `src/plangraph/planner/routing.py:476` and `:760`. Witness capability is a gate at `src/plangraph/spawner/gateway_witness.py::witness_gate_legs`.

## State and ownership

The native route selector owns only order and identity within an admitted review plan. Keep Hydrogen in the model registry and on implementation routes. Register Helium as a separate review model. The existing caller owns the queue and fallback. Preserve seat limits, waits, attempt records, and the required seat chain. Keep the planner's shared AGY quota identity and the old argument template until the adapter can consume the new identity directly.

## Call paths

1. Route selection starts with the validated card and admitted plan in `rust/pg-spawnd/src/placement.rs::route_plan`. Apply the existing risk tags, privacy and privacy-sensitive flags, inferred sensitive paths, D-6804 effort, delta document, large-context threshold, required pair, review parts, explicit seats and witness requirements before ranking. Use the existing bounded diff read in `rust/pg-spawnd/src/prompt_git.rs` and preserve order if that comparison cannot be read. Apply the same restriction to explicit Helium selection. Preserve witnessed candidates as ordering boundaries through Muse insertion, health demotion and launch fallthrough. A requested CLI harness that would cross a witness or change the first leg of a protected route is unavailable with a diagnostic specific to that cause.
2. Apply native catalog ranks through `rust/pg-spawnd/src/review_order_catalog.rs` and regenerate the packaged projection using the Rust renderer. Bind Muse effort to max. Preserve ordinary first-seat and coverage consistency when changing the first leg. Bind the Helium alias in serving leg records, matching candidate identities and admission bounds. Leave implementation writer snapshots and unrelated diagnostics alone. Keep the candidate join intact for `rust/pg-spawnd/src/attempt_outcome.rs::project` and `rust/pg-spawnd/src/route_utility_shadow.rs::line`.
3. Let `rust/pg-spawnd/src/leg_ref.rs::AdapterCatalog` expose the alias only for review. Use the existing Hydrogen template at `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, rewrite only the exact model argument before launch, and retain the planner quota key. Python remains frozen.
4. Classify selector availability explicitly at the route and admission seam. Keep the public Parameter refusal kind and the three human diagnostics. Share an exact classifier for missing eligible CLI legs, witness precedence and protected first-leg refusal. In `rust/pg-spawnd/src/seat_admission.rs::admit`, translate just those recognized availability reasons during queued reroute to the existing `seat_leg_limited` response and weak-pair fallback. Initial route refusals retain their specific diagnostics. Unknown Parameter errors remain hard errors. If the deadline passed while rerouting, report the existing timeout first.

## Reuse

Extend `review_route::select`, `seat_admission::admit_review_route` and the catalog renderer. Reuse reservations, existing guard inputs, the attempt projection and AGY launch adapter. Keep existing fallback execution and writer replay.

## Tests

- Drive `cli_review::select` with a serving plan containing Helium, Muse, SubQ and Sonnet in another order and assert the exact ordinary order and Muse effort. Add individual guard cases and an explicit-pin case. Add a witnessed candidate before an eligible native seat and assert witness precedence through both selectors, native Muse insertion and the health path. Check clean and unreadable comparison handling through the placement boundary.
- Add `queued_review_uses_weak_pair_when_a_selector_becomes_unavailable` in `rust/pg-spawnd/src/seat_admission_tests.rs`. Saturate the initial selected leg. Have deterministic ports reroute to each real selector refusal, including missing leg, witness precedence and protected first leg. Assert the resulting response contains `seat_leg_limited`, qualifies for weak-pair fallback and creates no alternative reservation. Include a hard-error control using an unrelated Parameter refusal, and a late-response control that returns the queue timeout. The two new diagnostics reproduce a hard error on the reviewed head.
- Extend the catalog and launch tests for the exact serving order, AGY argument and quota identity. Use a measured candidate row to assert that both attempt and shadow outputs retain its score under Helium, and that the writer snapshot remains Hydrogen.

## Non-goals

No Python edits, new transports, changes to required votes, new seat limits, or worker replay changes. Keep historical model references and implementation Hydrogen entries.

## Acceptance

The card command passes. An ordinary preview and launch prefer Helium then Muse max then SubQ after every guard. Guarded and witnessed order remains intact. Each queued selector-availability refusal reaches the existing fallback and the unrelated-error and timeout controls pass. The generated order matches the registry, and the three live routing docs describe the same behavior.
