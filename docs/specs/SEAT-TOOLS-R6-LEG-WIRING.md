# SEAT-TOOLS-R6-LEG-WIRING

- plan_source — Supplied keeper item `plangraph:SEAT-TOOLS-R6-LEG-WIRING`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `6ff27bd8e47e9a0233b0a1e131b06ed6f15a14c3122337dd6b381200e47e16e6`.
- tree SHA-256 — `f02b5f89164986ce2dfd26dd0639ad981c78b46806ad8929cae54646df14b26e`.
- evidence_after_deploy — After authorized activation, attach a sanitized test run receipt on the approved qodercli leg.

## Objective

Run authorized tools-mode reviews in the pinned seat lease and record attributable test outcomes.

## Decision sources

R5 is complete and docs/workspace-resolver.md:3 defines grant ownership. rust/worker-core/src/seat_pool.rs::prepare_seat and rust/worker-core/src/seat_pool.rs::finish_seat are public and usable from pg-spawnd. The Python qoder review adapter in src/plangraph/review/qoder.py:1 is tool-less. The registry-backed review route decides which qodercli and Haiku legs can serve. Main’s rust/pg-spawnd/src/review_route.rs::eligible only describes the native CLI selectors.

## State and ownership

The existing admission grant owns repository, slot and run identity. Prepare the detached pinned workspace before the child starts. Resolve the repo venv explicitly and allow only canonical checkout/venv roots plus the minimum trusted runtime. Deny external filesystem paths within tool operations. Keep the lease until process-group exit and successful provenance capture. When finish refuses, use the existing cleanup/reclaim policy and record the refusal before releasing capacity.

## Call paths

E1. Wire tools-mode legs at the shared Rust launch and retry path and the split-review start in rust/pg-spawnd/src/review_part_launch.rs::start. Pass qodercli through the approved ACP adapter with the leased cwd and repo venv, preserving the Haiku route and inline-only behavior. Apply the same checks on fallback. E2. On terminal completion, save the bounded test command outcome, exit and counts scoped to the run, attempt and head. Absent or unparseable counts remain explicitly unavailable.

## Reuse

Use rust/worker-core/src/seat_pool.rs::SeatProof and the grant-checking public prepare and finish functions. Reuse rust/pg-spawnd/src/review_cargo.rs::finishing for process-group cleanup sequencing and rust/pg-spawnd/src/review_test_evidence.rs::reported for the existing TESTS line. A structured test receipt should depend on tool execution evidence rather than reviewer prose. Coordinate checkout and search hooks with LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH.

## Tests

- **X1 · E1 E2 · B1 · new** — `rust/pg-spawnd/tests/review_tools_seat.rs` / `qoder_tools_fixture_uses_leased_checkout_and_venv_with_test_evidence`. Drive actual launch dispatch with a qodercli stand-in, verify cwd and venv, deny an external fixture path and assert exit/counts on the run record.
- **X2 · E1 · B2 · new** — `rust/pg-spawnd/tests/review_tools_seat.rs` / `haiku_retains_route_and_failed_attempt_cleans_lease`. Exercise admitted Haiku and missing grant, failed test and failed launch paths. Confirm the grant is released only after cleanup, and routes without tools retain their established behavior.

## Non-goals

Keep Python frozen and registry activation separately owned. Preserve active grant authority and route selection.

## Acceptance

B1. Managed qoder fixture uses the pinned checkout and repo venv, denies external paths and yields recorded exit and counts. B2. Haiku routing is preserved and retries and failures settle the original grant safely.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_tools_seat`.

## Open questions

- Q1. Which qodercli tools route and venv source is approved? A (default) Keep routing authority in the current registry, require the approved ACP route and an explicit repo venv binding in the managed runner. B Use a separately approved Rust adapter and repo configuration change if the registered route lacks those capabilities. Record the actual route and owner before dispatch.
- Q2. What is the order for the shared review launch files? A (default) Land the brief/search boundary first, then rebase the tools-seat lease wiring. B The review owner assigns the shared files to one implementation batch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
