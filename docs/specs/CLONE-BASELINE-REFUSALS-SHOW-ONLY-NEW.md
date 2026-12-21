# CLONE-BASELINE-REFUSALS-SHOW-ONLY-NEW

plan_source. Supplied keeper digest for `plangraph:CLONE-BASELINE-REFUSALS-SHOW-ONLY-NEW` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `19fe64f06f64c21dfcd097a3fc12dc368afc36e08a8500b815afcf4e2a88d63d`.
tree SHA-256. `9ba658097538689652735a0f53779ab50b665ed6cf6e07495d95d43a11437cfc`.
evidence_after_deploy. Capture the owner merge helper output for 30 known clone pairs and one new pair, and verify a known-only merge passes.

## Objective

Emit one refusal per new clone pair and one aggregate count for previously baselined pairs on the merge path.

## Decision sources

The supplied digest identifies the legacy checker module and its merge helper. Neither checker nor caller is tracked at this repository base and no matching history appeared in reachable refs. The fixture and integration require the owning checkout and main revision. D-7207 governs Rust implementation if this repository owns the replacement.

## State and ownership

Read the old baseline used at merge and canonicalize pair identity with the owning checker. Classify and count previously accepted pairs once by canonical pair. Print REFUSED details only for new pairs, and print a single known count. A merge with only known pairs exits successfully. Keep any intentional baseline regeneration outside the decision for the same merge, so regeneration cannot admit a new pair.

## Call paths

Run the checker at the owning merge helper's normal baseline comparison step, using its original range, baseline and pair semantics. Verify ordinary developer report and write-baseline modes retain their intended behavior. If the operator elects a plangraph Rust port after locating the caller, use a dedicated pg-policy range command through `rust/pg-policy/src/main.rs:190`; name the owner helper in a companion write set before claim.

## Reuse

Reuse canonical detector output, baseline equality and merge refusal exit semantics from the recovered implementation. In plangraph, pg-policy already supplies committed-range validation via `rust/pg-policy/src/main.rs::run`.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `clone_baseline_prints_one_refusal_and_thirty_known` | `rust/pg-policy/tests/clone_baseline.rs` | new | For the plangraph port option, drive the verified merge helper with 30 baseline pairs and one new pair. Assert one REFUSED line, count 30 and nonzero exit. |
| B1 | `clone_baseline_known_only_merge_passes` | `rust/pg-policy/tests/clone_baseline.rs` | new | For the plangraph port option, exercise the same helper with no new pairs and verify the known count and exit zero. |

## Non-goals

Preserve the baseline contents, pair-detection rules and refusal of newly detected clones.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test clone_baseline
```

The listed Rust files are conditional on an approved plangraph port. Replace or complete the card after locating the actual checker and merge helper. Close only on a test that exercises that helper.

## Open questions

- Q1. Which repository, base and helper own this checker today? Options are amend the item to the external owner and make the change there, or port the owner detector to Rust through a plangraph command and update the helper with its owner. Default is obtain the owner checkout and hold implementation until the real write set can be verified.
