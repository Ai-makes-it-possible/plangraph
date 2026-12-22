# Honor supported native writer efforts by default

plan_source: Supplied item `plangraph:WRITER-EFFORT-CHOSEN-BY-ORCHESTRATOR-NOT-GATED`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 996e38afee750e60354f280bc7ab28a4eb0bbeb732324cf820e6aee92944367a
tree SHA-256: 9ecc0ff3d900198a80c6aece299554fb1db228df0e7f14cdc300193020649bd9
evidence_after_deploy: No separate deploy beyond the normal spawner binary and its shipped model configuration.

## Objective

Allow every supported native writer effort unless its model configuration limits it, and record the effective effort with its parent session.

## Decision sources

The supplied 15 December owner instruction supersedes the earlier writer decision requirement. Main's `rust/pg-spawnd/src/native_writer_host.rs::writer_effort` uses high as of D-7223, requires an effort decision for other values and rejects max. The item says unchanged default and also names medium. `catalog/ai-registry.json:129` has an empty Sol model effort ladder. Populate the model's existing `effort_ladder` with the four supported values and read typed `card.effort`. If routing confirms the catalog location, add an optional nonempty, unique `writer_allowed_efforts` list to the model schema. The model rejects undeclared properties (`catalog/ai-registry.schema.json:295`) and already defines the supported effort ladder separately (line 322). Rust rejects any configured value outside the model's ladder.

## State and ownership

Resolve the trusted model and effective effort in normal launch validation. Apply supported values intersected with the configured optional list. Report allowed values on refusal. Persist model, effective effort and parent session on the owner run and reuse on resume. Dry run and refusal start no writer. Omitted and null effort use the authorized default, subject to the same validation.

## Call paths

Route `native_writer_host.rs::check_launch_card`, `native_writer_commands.rs` and `model_args` through a single resolver. Assert supervisor argv and run record agree. Remove the writer-only decision requirement.

## Reuse

Use the shipped registry and the parent session propagation represented in `rust/plangraph-cli/src/plan_order_launch.rs`. Extract the effort policy from the already large host module. Use the native writer launch fixture.

## Tests

- `writer_effort_all_supported_values_launch_without_decision` drives normal host launch and checks medium, high, xhigh and max.
- `writer_effort_allowlist_refuses_other_supported_values_with_choices` checks omitted, invalid and valid lists. Exercise the existing catalog schema validation and assert the Rust loader rejects a value outside the model ladder.
- `writer_effort_keeps_authorized_default_and_records_parent` covers omitted and null effort, argv, owner record and resume.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/src/native_writer_host_tests.rs` | changed | new `writer_effort_all_supported_values_launch_without_decision`, `writer_effort_allowlist_refuses_other_supported_values_with_choices`, `writer_effort_keeps_authorized_default_and_records_parent` |

## Non-goals

No web page, reviewer-policy change or utility function changes.

## Acceptance

Run the card command. Check the installed defaults against the resolved ruling and use a stub executable for all four named efforts.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- Which default is unchanged? The options are high from D-7223 on main, or medium if routing confirms the item supersedes D-7223. The proposed default is keep high.
- Where does the optional list live? The options are alongside supported model values in the installed catalog, or in trusted site configuration layered over it. The proposed default is catalog. Routing approves the registry delta.
