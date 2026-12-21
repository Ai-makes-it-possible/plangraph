# REVIEW-LAUNCH-REFUSES-A-CONFIG-WIDER-THAN-READ-ONLY

- plan_source. Operator item Review launch refuses a config or layer that grants more than the read-only policy and records permission_denied SHA-256 cb99ac0fbc4e9f75e698416b13e03381e3afab84d8467bcc320392efc08bc9a6
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. e6229b6591409958f22b9ac4556130ca4b98301c97d3e884de6dee2c80f69161
- tree SHA-256. 7428fcd615a8e71dc37d4833bb1e1e98566c2d6e754e92abcd326a5c38af7fc6
- evidence_after_deploy. Use the implementation changelog to name the existing host deploy procedure. On the affected host, record that the known-safe fixture launches with share disabled and widened or malformed configuration receives permission_denied with no child.

## Objective

Refuse a review launch with unverifiable or broader-than-read-only OpenCode configuration and record permission_denied.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Review launch refuses a config or layer that grants more than the read-only policy and records permission_denied”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Precondition from the item is RISK-RULE-33-TABLE-IN-CLASSIFIER. Use review role plus selected tool mode and the current approved policy, read from `src/plangraph/spawner/opencode_isolation.py::_DENIED_TOOLS` and existing repository-tool constraints. Inspect every effective layer and refuse unverifiable inputs. Refuse an explicit grant outside the mode's policy even if a later layer would mask it.
- `src/plangraph/spawner/opencode_isolation.py::apply_review_permissions` currently overwrites permissions and silently returns on parse failure. `src/plangraph/spawner/runner.py:331` uses it before launch. Replace that behavior with one Rust authority at the launch cutover. A prerequisite cutover lane may use a compatibility bridge only if needed to unblock merge and authorized within the D-7358 ceiling. Keep the home, layer closure and credential machinery as-is.

## State and ownership

- Return a structured permission_denied with the layer identifier and policy reason, with no raw config values in records. Do it before process launch, including adapter retry. Use the existing run teardown for any provisional seat, scratch directory and build allocation. Persist the refusal once per run attempt. Count only the typed denial reason.
- Verify the final child config still fits the policy after rendering and force share disabled for all OpenCode review tool modes. Unknown or unreadable effective layers fail closed.

## Call paths

- E1. `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch` reads the native adapter output before the child. Enforce the same verifier on the original permissions before normalization and the child launch plan after conversion.
- Any retained direct Python runner path must call the same Rust permission verifier before overlay normalization. No launcher is considered covered solely because a test stub supplied an already-safe adapter response. Keep the change out of runner.py and native_writer.rs and re-anchor on main before implementation handoff.

## Reuse

- Translate the present policy once from `opencode_isolation.py`, reuse its role/tool-mode and layer selection contracts, and extend native refusal classification. Keep `tests/test_opencode_served_witness.py` as a preserved baseline check using a writable TMPDIR.

## Tests

- X1. E1, changed. cargo target review_permission_launch::a_launch_with_edit_or_external_directory_allowed_is_refused. Asserts B1's both widened edit and external directory policy produce permission_denied before the child starts
- X2. E1, changed. cargo target review_permission_launch::an_unparseable_config_is_refused. Asserts B2's malformed and unreadable layer inputs produce no child
- X3. E1, changed. cargo target review_permission_launch::share_is_disabled_for_every_review. Asserts B3's every supported OpenCode review mode carries share disabled to the fixture process
- X4. E1, changed. cargo target review_permission_launch::permission_denied_count_counts_only_denied_errors. Asserts B4's only typed denied errors count, including retries, while unrelated failures and textual lookalikes do not

## Non-goals

- The brief names a Python test file absent on the pinned base. Add the named regressions in Rust and preserve the existing witness suite. Keep sandbox home setup and credentials out of scope.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies both widened edit and external directory policy produce permission_denied before the child starts. | X1 |
| B2 | E1 | The fixture verifies malformed and unreadable layer inputs produce no child. | X2 |
| B3 | E1 | The fixture verifies every supported OpenCode review mode carries share disabled to the fixture process. | X3 |
| B4 | E1 | The fixture verifies only typed denied errors count, including retries, while unrelated failures and textual lookalikes do not. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_permission_launch`

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- How should the still-live Python entry reach the Rust verifier? Options are a prerequisite Rust launch cutover or an explicit D-7358 bridge after prerequisite deletions fit. Default to cutover if approval or budget is missing. The live Done text is cut off after the changelog reference. Confirm the host and the authorized deploy procedure.
