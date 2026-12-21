# LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH

- plan_source — Supplied keeper item `plangraph:LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `4f28162890b7fa81eeb37ba040280113c2b9609acec055878396fe782279342e`.
- tree SHA-256 — `ab17a896fc28f70fee88995a3d22594c0f319f1753f4c08ebc7ca8ca634fe2e9`.
- evidence_after_deploy — Deploy with the review launch binary and observe one successful bounded review search on a supported seat.

## Objective

Refuse unresolved review fields before launch and give review seats bounded read-only source search.

## Decision sources

Lesson A39 supplies the contract. rust/pg-spawnd/src/batch_writer_brief.rs::ensure_expanded already detects whole-value template tokens in template-labeled fields. rust/pg-spawnd/src/cli_review.rs::prepare invokes that validator for the native CLI path, but rust/pg-spawnd/src/cli_review_checkout.rs::isolate gives Agy a broad permission in a disposable checkout. The contract still needs a real read-only search boundary and coverage across selected tools-mode launch paths.

## State and ownership

The versioned headings and field names own template validation. Inspect unresolved placeholders in the review context before appending raw source or findings. Preserve literal shell variables in source excerpts. A review command broker owns search permission and binds execution to the admitted review root, with no write to the repo or outside roots. Reuse process retirement and distinct bounded test permissions where present. Check both supported placeholder spellings in declared fields, including embedded unresolved tokens, and exclude the source excerpt from this scan.

## Call paths

E1. Enforce the common brief validator on first launch and fallback, including generated prompts and explicit brief transport. E2. In the tools-mode review setup, expose grep, git grep and git show through the read-only command boundary with structured arguments, bounded runtime and checkout-relative scope. Tests keep an allowed search and a representative denied write on the same routed seat.

## Reuse

Reuse rust/pg-spawnd/src/batch_writer_brief.rs::ensure_expanded and rust/pg-spawnd/src/cli_review.rs::prepare. Use the existing head-bound disposable checkout for its applicable routes and keep patch/read evidence pinned through rust/pg-spawnd/src/cli_review_checkout.rs::verify_completion. Coordinate capabilities and checkout confinement with SEAT-TOOLS-R6-LEG-WIRING before either edits the same entry points.

## Tests

- **X1 · E1 · B1 · changed** — `rust/pg-spawnd/src/cli_review_tests.rs` / `unfilled_item_key_is_refused_before_seat_spawn`. Drive first and fallback launch with an unresolved item_key in a context field even when surrounded by other value text. Prove no child was started. Preserve the existing whole-value refusal and accept a literal variable in appended source.
- **X2 · E2 · B2 · changed** — `rust/pg-spawnd/tests/agy_review_spawn.rs` / `review_seat_can_search_checkout_but_cannot_write`. Run bounded read-only search against a managed fixture and assert the same permission boundary refuses a write.

## Non-goals

Keep ordinary shell access, repository mutations, external path browsing and routing-policy changes out of this slice. Retain the existing bounded test route contract.

## Acceptance

B1. No child from an unresolved brief. B2. All three searches run through the selected tools-mode permission boundary and a write is denied.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd cli_review && cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test agy_review_spawn`.

## Open questions

- Q1. Which review command boundary should own E2? A (default) A Rust argv broker in the existing managed checkout launch path. B A harness-native operation only if it demonstrably enforces the same root and read-only policy. Confirm which tools-mode adapters consume the boundary before dispatch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
