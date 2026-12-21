# CARD-REFS

plan_source. Supplied keeper digest for `plangraph:CARD-REFS` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `d1a66f316a00b951c8e7cf0fb3154d668bb7fad23d0bfd17d25669dfd6515098`.
tree SHA-256. `afdadc6d17afe12d76bce4abca3ba352c0d7ef3aa2f31ead4992758d9cae0a10`.
evidence_after_deploy. Record a report-only legacy scan, then a good and a refused READY transition with mirror revision and typed ref diagnostics.

## Objective

Validate card file, symbol, create and documentation references against an explicit repository mirror revision.

## Decision sources

D-5080, D-5112, D-6549 and D-6677 assign repository pinning to REPO-MIRROR, context contract to CONTEXT-RESOLVER, and documentation coverage to PLAN-COVERAGE. Today `src/plangraph/planner/card.py::parse_card` normalizes path lists and `src/plangraph/planner/readiness.py::check_card` validates local scopes. This card extends those semantics for typed refs at the Keeper boundaries after a native integration path exists.

## State and ownership

Store the submitted spelling plus normalized ref kind and target, repository and base revision, AST fingerprint for the saved syntax, and resolution status. Plain files bind to the pinned blob. Symbol lookups use one tree-sitter definition and refuse ambiguity. A create ref in write_set proves absence of the target and existence of its parent directory or containing file on the base. Verify the new target after the run against its delivered revision. Document refs bind to a heading and optional key within that section in a tracked repository. Keep old cards report-only first. Failed ref resolution or an empty write set refuses READY for enrolled cards with the offending ref and revision.

## Call paths

Validate at define, update, READY and spawn. Operator-facing define enters through `rust/plangraph-cli/src/keeper_define.rs::run` and the current server writes through `src/plangraph/keeper/store_cards.py:118`. An atomic native Keeper integration must cover every mutating door, including batch define. Pass validated refs into the launch route and use the recorded implementation base for post-run create validation. Preserve path-based overlap checks by projecting symbol and create refs to their file path.

## Reuse

Use the public `rust/pg-ctx/src/mirror.rs::Mirror` pin and expose a typed resolver through pg-ctx. Implement AST lookup by extending `rust/pg-ctx/src/nav/syntax.rs::grammar` and sibling nav extraction inside their owning module. Existing crate-private syntax helpers need an owning public wrapper.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `typed_refs_resolve_files_symbols_creates_and_docs` | `rust/pg-ctx/tests/card_refs.rs` | new | Resolve all kinds on a pinned mirror even when its live tip moves, with Rust and Python definitions and exact heading and key. |
| B1 | `typed_refs_reject_ambiguous_missing_and_unsafe_targets` | `rust/pg-ctx/tests/card_refs.rs` | new | Reject escapes, ambiguous symbols, existing create targets and missing parent or doc scope. |
| X1 | `legacy_lint_and_enrolled_mutation_and_ready_share_ref_validation` | `rust/plangraph-cli/tests/card_refs_contract.rs` | new | Drive real define, update and READY, including batch and an empty write set, then compare legacy report-only state. |
| X2 | `card_refs_spawn_refuses_bad_ref_and_verifies_delivered_create` | `rust/pg-spawnd/src/launch_card_refs_tests.rs` | new | Run preparation and final create verification against pinned and delivered revisions and assert child start is blocked on a bad ref. |

## Non-goals

Keep launch-time text hydration and pack ordering in their dependent cards.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-ctx --test card_refs && \
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test card_refs_contract && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd card_refs_spawn
```

Resolve the server integration question before claim. The acceptance checks include authenticated define, update, READY and launch through their actual doors.

## Open questions

- Q1. Where should atomic server hooks be installed? Options are the dependency-owned native card transaction and READY dispatcher, or a dedicated prerequisite port of the frozen card write boundary. Default is reuse the native transaction once it exists and amend this card with exact server paths before claim.
- Q2. For path-only and create references without an existing target AST, what fingerprint must be stored? Options are the containing syntax or parent tree identity with typed provenance, or a nullable AST field and separately stored base target identity. Default is typed containing identity for create and pinned blob identity for path-only, pending wire contract agreement.
