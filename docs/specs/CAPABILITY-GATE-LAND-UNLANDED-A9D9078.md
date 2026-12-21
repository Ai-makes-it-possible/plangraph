# CAPABILITY-GATE-LAND-UNLANDED-A9D9078

plan_source. Supplied keeper digest for `plangraph:CAPABILITY-GATE-LAND-UNLANDED-A9D9078` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `2285b0ca554a8b585a9e7b461fa75a2511a9e1dcb03ac97a399d7105896faa62`.
tree SHA-256. `263365fd6e96bb462c499a0fbd459f1cef0cb7e3d0b171faa439afe341baf12d`.
evidence_after_deploy. Record a PR CI pass with two independent declarations and the pg-policy and pre-push refusals for a duplicate owner and duplicate key.

## Objective

Enforce unique capability ownership across committed source changes and per-item declarations in pg-policy, pre-push and PR CI.

## Decision sources

B9a landed file-size enforcement. The preserved gate commit titled “Enforce capability ownership on committed source changes” supplies the Rust scanner and ownership semantics. The 19 December pipeline decision assigns capability records to per-item fragments. The earlier CAPABILITIES-PER-CHANGE-FRAGMENTS spec assumes a separate plangraph-cli reader and a base map. Its reader placement and base-map schema conflict with this port and need a joint amendment before claim. The existing command documentation registry at `capabilities.toml:1` has a different shape.

## State and ownership

Load the base and proposed ranges from Git objects, so an uncommitted edit cannot supply a missing owner or conceal a duplicate. Read regular direct-child TOML blobs in lexical order. Keep declaration paths through validation. Refuse duplicate public keys even if rows match and print both fragment paths. Apply the port's structural source scan and explicit owner, alternate, and debt rules. Report a rejected new implementation with the capability and canonical owner. Reject invalid inputs without leaving generated registry state.

## Call paths

Register the port in `rust/pg-policy/src/main.rs::run` so the normal policy route and direct `--capabilities` mode share one range evaluator. Bind the pre-push invocation to the proposed head and trusted base already resolved by `tools/hooks/pre-push::commit_gate`, before optional local preflight. The hook change is one call into Rust under an authorized Gate-Edit. For every PR, add the capability command to the native guard list driven by `.github/workflows/tests.yml:353` and `rust/plangraph-cli/src/ci_select/gate.rs::repository_guards`. Verify that the guard selects the proposed PR range and rejects both duplicates and second implementations without a workflow edit.

## Reuse

Port the preserved Rust modules by responsibility, splitting the syntax module further if the rebased source exceeds the file cap. Use existing committed-range Git resolution from `rust/pg-policy/src/main.rs::run`. Keep the existing trusted file-size checks.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `independent_fragments_pass` | `rust/pg-policy/tests/capabilities_gate.rs` | new | Run the normal and explicit policy paths across two committed fragments and verify both declarations are active. |
| B1 | `duplicate_fragment_key_names_both_paths` | `rust/pg-policy/tests/capabilities_gate.rs` | new | Run pg-policy with conflicting committed fragments and verify refusal cites both relative paths. |
| X1 | `second_implementation_refused_by_policy_and_pre_push` | `rust/pg-policy/tests/capabilities_gate.rs` | new | Drive policy and a local installed hook against the same disposable push range and compare the owner diagnostic. |
| X2 | `repository_guards_run_capabilities_and_propagate_refusal` | `rust/plangraph-cli/src/ci_select/gate.rs` | changed | Drive the required guard's Cargo fixture and prove the capabilities range command runs and its failure makes the guard red. |

## Non-goals

Keep source ownership enforcement in pg-policy and use the data migration item to settle declaration conversion.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test capabilities_gate && \
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph repository_guards_run_capabilities
```



## Open questions

- Q1. Which reader/schema should the fragment migration expose? Options are the restored pg-policy Catalog with normalized per-item owner records, or an operator-amended common schema before either change lands. Default is to amend the migration card to feed the pg-policy Catalog once, with existing command documentation obligations accounted for.
- Q2. Which Gate-Edit D-id authorizes the pre-push invocation? Options are use a matching operator decision if one already covers the edit, or request a new decision. Default is hold the hook edit until the authorization is recorded.
