# AGY-ARGON-LEGS-OUT-OF-THE-REVIEW-ORDER

- plan_source. Supplied keeper contract for `plangraph:AGY-ARGON-LEGS-OUT-OF-THE-REVIEW-ORDER`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `cac7ea78af6eff739b4666a913da8f0a1ec41dd60ce51ec2f3d183c6c9d312d2`.
- tree SHA-256. `2538f83d488ae288efbac7caa4f838d4c7021baf3b3fbdeb792029e952ef17a8`.
- evidence_after_deploy. Retain a redacted controller result from the installed review probe plus the admitted agy model roster and revision used to compare it.

## Objective

Serve the planner and all-reviewers probe from one Rust review order that omits retired Argon legs.

## Decision sources

D-7207 governs the legacy bridge. The native review route already excludes Argon in `rust/pg-spawnd/src/review_route.rs::eligible` and `rust/pg-spawnd/src/review_route.rs::select`. The scheduled Python probe still reaches the legacy order through `deploy/systemd/plangraph-review-probe.service:11`, `src/plangraph/spawner/cli.py:411` and `src/plangraph/planner/legs.py::routed_review_legs`. Supersede the Argon review candidates in `docs/specs/LE-HAND-RESEARCH-RUNS-EXHAUSTED-ARGON-REVIEW-QUOTA.md` because the supplied controller investigation found neither on the installed agy roster. Keep the remaining pool's quota policy.

## State and ownership

Rust owns the ordered IDs. The Python callers may retain the imported order name as a projection from the single call. Preserve remaining review-only and research-capable declarations, required substitutes and current policy holds. Remove retired declarations and score aliases. Resolve the source and failure behavior of the agy availability input before dispatch. A failed inventory never admits a retired model.

## Call paths

Follow `src/plangraph/planner/legs.py::routed_review_legs`, `src/plangraph/planner/seats.py::smart_review_legs`, `src/plangraph/routing_support/catalog_seed.py:31` and the `REVIEW_ORDER` membership and sort in `src/plangraph/planner/routing.py:669`. The planner import and the launched unit must use the same Rust projection. Delete obsolete Python assertions only once a Rust integration assertion replaces their coverage. Keep other Python callers on the compatibility projection. Keep `tests/test_review_gpt_native_codex_leg.py`, `tests/test_route_free_first.py`, `tests/test_route_order_d5696.py`, `tests/test_leg_probe_w1.py` and `tests/test_route_claude_effort_legs.py` green through the replacement coverage sequenced in X1. Move the shared-pool assertion that treats Argon as a routed candidate in `tests/test_route_order_d6652.py` to X1. Keep historical quota record compatibility and assert that only supported legs are admitted or skipped.

## Reuse

Extend the installed dispatcher in `rust/plangraph-cli/src/routing_policy.rs::run` and reuse the public retired-model predicate in `rust/worker-core/src/review_split.rs::retired_argon_review`. `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` supplies the required slots and substitutes. It contains four candidates, so the rest of the route needs its canonical policy input.

Resolve each named docs-map placeholder to its exact fragment path when binding the implementation card. Use the trimmed source pattern as specified by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` and update the card and tree together.

- `docs-map.d/<fragment-for-review-order-test>.map` maps `rust/plangraph-cli/tests/review_order.rs` to `docs/routing.md`.

## Tests

At the base, the Python route and probe still include Argon candidates and use a literal order. E1 and B1 exercise the missing shared Rust projection and roster handling.

- E1 · `review_order_drives_planner_and_probe` · `rust/plangraph-cli/tests/review_order.rs` · new. Use a fixture roster and the production Python planner and probe enumeration through the installed Rust entry point. Assert the exact agy intersection in route order, absence of Argon in both projections and unchanged non-agy ordering and required slot substitutes.
- B1 · `review_order_refuses_missing_agy_roster` · `rust/plangraph-cli/tests/review_order.rs` · new. Exercise malformed or unavailable model inventory and the approved failure behavior. Never fall back to the former Argon order.
- X1 · `review_order_preserves_supported_policy` · `rust/plangraph-cli/tests/review_order.rs` · new. Replace retired-seat-dependent Python assertions with Rust fixture coverage for non-Argon ranking, family exclusion, account-scoped quota/hold behavior, review probe timeouts, and unchanged writer defaults. Preserve unrelated Python tests.

## Non-goals

Keep registry history, required family fences and the agy quota grouping. The Rust route currently filters a legacy result. This item makes the order authoritative before that result is built. Python scope is deletions and a single Rust call line.

## Acceptance

Run the card command and require E1, B1 and X1. On the approved controller run, compare the agy subset of `plangraph.spawner.cli probe --all-reviewers` with the installed model inventory intersected with the routed IDs after current holds. Record the absence of both retired seats.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test review_order review_order_`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which agy availability input owns the comparison? Default. Use the installed controller roster as deployment evidence with a fixture of the same shape in CI. Option. Use a stored roster consumed by both paths and name its owner and freshness policy.

- Q2. How should the remaining fallback declarations be preserved if deletions and one call cannot keep Python callers intact? Default. Keep a compatibility projection for remaining legs and return for a scope decision if a second Python line is needed. Option. Land a prerequisite Rust port of the affected planner callers.
