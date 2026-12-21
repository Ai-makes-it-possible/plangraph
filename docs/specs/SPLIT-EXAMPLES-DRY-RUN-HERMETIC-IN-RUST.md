# SPLIT-EXAMPLES-DRY-RUN-HERMETIC-IN-RUST

- plan_source. D-7341 (c) round-two brief for `plangraph:SPLIT-EXAMPLES-DRY-RUN-HERMETIC-IN-RUST` and the fixture precedent in `5ce4f9c69`.
- base commit. `dd21786bde9d16f1738634d3085b51794e8248e9`.
- card SHA-256. `1b72e8bacc05ebadb49bb9df258dc676d938940cbda755f5318e735f502640ac`.
- tree SHA-256. `346ccf40670651c072733dfc5806b7a8550ea2b889b6203ddbe2ded9b44dd48c`.
- evidence_after_deploy. The Tests workflow runs the Rust replacement when either shipped batch input changes.

## Objective

Validate the shipped batch and its source pin with the real dry-run command in a self-contained Git fixture (`tests/test_split_examples.py::test_batch_dry_runs_with_pinned_source`).

## Decision sources

Use the shipped batch and source bytes (`examples/batch/demo-batch.yaml`, `examples/batch/demo-source.md`). The checked-in pin remains the authority. The test still expects exit zero and the operation counts for one cancellation, one creation and one priority update.

## State and ownership

The test owns a temporary clone of a private origin at a fixed main commit. A fetch performed by the dry-run command can only read from that private origin (`rust/plangraph-cli/tests/apply_batch_support/mod.rs::fixed_checkout`, `rust/plangraph-cli/src/apply_batch_dry_run/checkout.rs::report`).

## Call paths

Use the existing `run_prepared` compatibility-wrapper test path, which invokes the Cargo-built Rust command through the actual Python entry point (`rust/plangraph-cli/tests/apply_batch_dry_run.rs::run_prepared`).

## Reuse

Stage the real batch as the fixture's `batch.yaml` and stage its pinned Markdown beside it. Keep the existing token fixture, Git setup and diagnostics helper (`rust/plangraph-cli/tests/apply_batch_support/offline.rs::report`). Register both embedded files as CI selector inputs and account for the Markdown coverage in the golden test.

## Tests

`batch_dry_runs_with_pinned_source` asserts the original successful exit and summary while using the private fixed origin. The old Python test used the real checkout and could exit 4 after its origin advanced. A changed source with the old pin is refused, as covered by `rust/plangraph-cli/tests/apply_batch_support/offline.rs::dry_run_sha_mismatch_refused`.

## Non-goals

Keep production freshness checks, the checked-in example bytes and the remaining Python examples tests. Delete only the Python function replaced by the Rust test.

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test apply_batch_dry_run batch_dry_runs_with_pinned_source` runs the replacement and passes. The CI selector's input inventory checks that it will be selected when the shipped inputs change.
