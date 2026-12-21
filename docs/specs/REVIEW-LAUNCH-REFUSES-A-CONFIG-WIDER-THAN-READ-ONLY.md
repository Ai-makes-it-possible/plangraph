# REVIEW-LAUNCH-REFUSES-A-CONFIG-WIDER-THAN-READ-ONLY

- plan_source. Operator item Review launch refuses a config or layer that grants more than the read-only policy and records permission_denied SHA-256 cb99ac0fbc4e9f75e698416b13e03381e3afab84d8467bcc320392efc08bc9a6
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 12e614eb523b3e5b04f82aece47b2dc8807cb0b45cac2d1c5753a65fcbb9438e
- tree SHA-256. da8ec4484f8bb86684ade6c0883578ab5791f7d4f7d12da550743e4445c23339
- evidence_after_deploy. Use the implementation changelog to name the existing host deploy procedure. On the affected host, record that the known-safe fixture launches with share disabled and widened or malformed configuration receives permission_denied with no child.

## Objective

Refuse a review launch with unverifiable or broader-than-read-only OpenCode configuration and record permission_denied.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Review launch refuses a config or layer that grants more than the read-only policy and records permission_denied”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- RISK-RULE-33-TABLE-IN-CLASSIFIER is a blocking dependency. Use review role, selected tool mode and existing repository-tool constraints from `src/plangraph/spawner/opencode_isolation.py::_DENIED_TOOLS` and its existing policy. Inspect every effective layer. Refuse an explicit grant outside the mode's policy even if a later layer would mask it.
- The Rust OpenCode review launch cutover is a separate blocking dependency. Current `rust/pg-spawnd/src/launch.rs:253–258` reads the JSON returned by `src/plangraph/spawner/launch_spec.py:303–305`. Before it returns, `src/plangraph/spawner/runner.py:331` calls `src/plangraph/spawner/opencode_isolation.py::apply_review_permissions`, which overwrites permissions or silently returns on parse failure. The existing adapter output cannot prove the original configuration.

## State and ownership

- Return a structured permission_denied with the layer identifier and policy reason, with no raw config values in records. Do it before process launch, including adapter retry. Use the existing run teardown for any provisional seat, scratch directory and build allocation. Persist the refusal once per run attempt. Count only the typed denial reason.
- Verify the final child config still fits the policy after rendering and force share disabled for all OpenCode review tool modes. Unknown or unreadable effective layers fail closed.

## Call paths

- E1. After the cutover, place the verifier where the Rust launch path first receives original layer contents and before any normalization. Validate the final child plan at `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch` before process start. Implement both checks through one Rust verifier, with the same policy on retries.
- The prerequisite must route native, forwarded and legacy review requests through that Rust launch path, give the verifier access to the actual original unnormalized layers, and remove any direct launch bypass through `src/plangraph/spawner/service.py` and `src/plangraph/spawner/seat_spawn.py` into `runner.py`. Do not dispatch this item before that cutover lands and its real-entry-point fixture proves the layer boundary and no bypass. Rebase on that landed main revision and refresh this card if the cutover relocates the native hook. This item keeps the frozen Python files, sandbox home, credentials and `native_writer.rs` read-only.

## Reuse

- Translate the present policy once from `opencode_isolation.py`, reuse its role/tool-mode and layer selection contracts, and extend native refusal classification. Keep `tests/test_opencode_served_witness.py` as a preserved baseline check using a writable TMPDIR.

## Tests

- X1. E1, changed. cargo target review_permission_launch::a_launch_with_edit_or_external_directory_allowed_is_refused. Asserts B1's real cutover launch refuses an originally widened layer with permission_denied before the child starts even when the final layer would mask the grant. Test file `rust/pg-spawnd/tests/review_permission_launch.rs` (new).
- X2. E1, changed. cargo target review_permission_launch::an_unparseable_config_is_refused. Asserts B2's real cutover launch refuses malformed or unreadable original layer input, starting no child. Test file `rust/pg-spawnd/tests/review_permission_launch.rs` (new).
- X3. E1, changed. cargo target review_permission_launch::share_is_disabled_for_every_review. Asserts B3's every supported OpenCode review mode carries share disabled to the fixture process. Test file `rust/pg-spawnd/tests/review_permission_launch.rs` (new).
- X4. E1, changed. cargo target review_permission_launch::permission_denied_count_counts_only_denied_errors. Asserts B4's only typed denied errors count, including retries, while unrelated failures and textual lookalikes do not. Test file `rust/pg-spawnd/tests/review_permission_launch.rs` (new).

## Non-goals

- The brief names a Python test file absent on the pinned base. Add the named regressions in Rust and preserve the existing witness suite. Keep sandbox home setup and credentials out of scope.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A grant in an original layer is refused before child start even if a later layer would mask it. | X1 |
| B2 | E1 | The fixture verifies malformed and unreadable layer inputs produce no child. | X2 |
| B3 | E1 | The fixture verifies every supported OpenCode review mode carries share disabled to the fixture process. | X3 |
| B4 | E1 | The fixture verifies only typed denied errors count, including retries, while unrelated failures and textual lookalikes do not. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_permission_launch`

Update `docs/spawner-seats.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- The live Done text ends after the changelog reference. Confirm the host and authorized deployment procedure after the blocking Rust OpenCode review launch cutover.
