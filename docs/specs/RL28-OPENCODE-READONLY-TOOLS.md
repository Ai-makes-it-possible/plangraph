# RL28-OPENCODE-READONLY-TOOLS

- plan_source. Supplied keeper contract for `plangraph:RL28-OPENCODE-READONLY-TOOLS`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `3398410dc0a6d605c5c740c67af8c16a6dd68b20b69ce78bd51347a3c0782775`.
- tree SHA-256. `139a65a9f06ef1e0cb5bd7fad0a6609cd38e2f506d747fd51e9653f76d33c797`.
- evidence_after_deploy. Retain one approved runtime proof against the installed OpenCode build using fixture checkout and output classifications.

## Objective

Enforce a Rust read-only OpenCode review permission policy at the actual launch boundary.

## Decision sources

D-6848 authorizes read-only review tools. `rust/worker/src/harness.rs::opencode_permission_config` enables editing for the worker harness and therefore cannot serve as review permission policy. `src/plangraph/spawner/opencode_isolation.py::apply_review_permissions` is the current legacy policy boundary. The unlanded review-seat-path implementation returned the policy to Python. D-7207 supersedes that approach.

## State and ownership

The owner validates the effective child configuration before launching the attempt, closes inherited layers through the established isolation path, and refuses unexpected allows and policy inputs it cannot verify. Derive repository privacy from the admitted review checkout and configured repository identity. Treat missing classification conservatively. The run persists a bounded refusal or the observed harness `permission_denied` and cleans up attempt-local state through its owner.

## Call paths

Check the native Rust adapter in `rust/pg-spawnd/src/launch.rs` and the legacy runner call in `src/plangraph/spawner/runner.py:318`. Both use the same Rust `seat_tools` policy. The compatibility command and its test use the paths already proposed in LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS. This item owns their shared policy foundation. The navigation item extends the approved capability inputs after this foundation lands. Resolve shared file ownership before dispatch. The scope touches review attempts with tools.

## Reuse

Use the normalized approved repository catalog in `rust/worker-core/src/hosts.rs`, the projection in `rust/worker-core/src/host_projection.rs`, and the existing structured outcome in `rust/worker/src/opencode_events.rs`. Extract the worker's existing denial classification into its direct dependency in `rust/worker-core/src/events/opencode.rs` so both existing consumers can call one public predicate. Keep the worker event summary as the compatibility projection. Keep the current review command allowlist as input to the one authoritative implementation.

Resolve each named docs-map placeholder to its exact fragment path when binding the implementation card. Use the trimmed source pattern as specified by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` and update the card and tree together.

- `docs-map.d/<fragment-for-seat-tools>.map` maps `rust/worker-core/src/seat_tools.rs` to `docs/operations/spawner-mimo-seats.md`.
- `docs-map.d/<fragment-for-opencode-review-permissions-test>.map` maps `rust/pg-spawnd/tests/opencode_review_permissions.rs` to `docs/operations/spawner-mimo-seats.md`.

- `docs-map.d/<fragment-for-opencode-review-permissions-cli>.map` maps `rust/plangraph-cli/src/opencode_review_permissions.rs` to `docs/SPAWNER.md`.
- `docs-map.d/<fragment-for-opencode-review-permissions-cli-test>.map` maps `rust/plangraph-cli/tests/opencode_review_permissions.rs` to `docs/SPAWNER.md`.

## Tests

The base splits the legacy review config from Rust launch handling. The new checks require one effective review policy, fail-closed admission and a recorded runtime denial.

- E1 · `opencode_review_allows_checkout_reads` · `rust/pg-spawnd/tests/opencode_review_permissions.rs` · new. Use launch fixtures through the tools-enabled review path with public and private reviewed repositories. Read back the effective policy and verify the permitted checkout reads and approved shell entries.
- B1 · `opencode_review_refuses_extra_allow` · `rust/pg-spawnd/tests/opencode_review_permissions.rs` · new. Inject an additional allow in an effective config source. Verify refusal before the launcher and an owner record with a bounded policy reason.
- X1 · `opencode_review_denies_writes_and_external_directories` · `rust/pg-spawnd/tests/opencode_review_permissions.rs` · new. Exercise controlled fixture permissions through the review runner. Verify write and external-directory denials, unchanged checkout and a permission_denied outcome from the harness event.

- E2 · `opencode_review_compatibility_uses_the_shared_policy` · `rust/plangraph-cli/tests/opencode_review_permissions.rs` · new. Drive the command used by the Python call and verify the same allow, extra-allow refusal and privacy result as the Rust launch seam.

## Non-goals

Writer permissions, provider configuration, catalog routing and wider overlay migration are outside this scope.

## Acceptance

The card command executes E1, E2, B1 and X1. On the approved runtime proof, an actual review session permits the configured checkout reads, denies fixture external reads and writes, and refuses an extra allow before launch. Record the permission-denied event separately from config refusal.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test opencode_review_permissions opencode_review_ && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test opencode_review_permissions opencode_review_compatibility_`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. What policy boundary owns active OpenCode config for the compatibility path? Default. Close existing layers and apply one Rust policy command through the current call seam. Option. Fold the port into the broader Rust launcher cutover and use its entry point.

- Q2. How should repository privacy be classified if the checkout has no matching configured identity? Default. Apply the private repository capability set. Option. Refuse the tools review and report the missing repository identity.
