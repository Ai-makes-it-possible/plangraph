# CARD-PREHYDRATED-CONTEXT

plan_source. Supplied keeper digest for `plangraph:CARD-PREHYDRATED-CONTEXT` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `3027a82ce96bcec5e7a9c9781547e07f38b47388ca9a9009250ccb6d2430dc41`.
tree SHA-256. `ae651bad7e359d174ad4909c617d2e8433a398ae3d5067ca55ce828fd8ffd440`.
evidence_after_deploy. Collect paired run tool reads with and without hydration and report the fraction with card.context, with the original sample of zero of 1,479 shown separately.

## Objective

Resolve an item's validated files, keeper links and rules into its launch card before starting the agent.

## Decision sources

D-6677 establishes the hydration step after CARD-REFS. Use its typed pins and CONTEXT-RESOLVER's snapshot-scoped facts. CARD-PACK-TOKENS owns ordering. The existing local planner pack reads paths in `src/plangraph/planner/context_pack.py:296`. The spawn output is a pre-resolved payload backed by the launch pin.

## State and ownership

The native spawner owns a versioned `card.context` value and resolution manifest before admission. Record source kind, revision, resolved range and whether each optional section was truncated. Include all cited rules and existing write-ref content in full. A create ref contributes its validated absent-target status and parent provenance. Refuse if mandatory text exceeds the selected bound or a named reference fails. Cut only optional sections at declared valid UTF-8 boundaries and preserve source bytes. Persist and hand off the same resolved card to the launched agent, with revalidation at queued launch if the pin expired.

## Call paths

Hydrate before the adapter handoff at `rust/pg-spawnd/src/launch.rs::request_for_launch` and native writer prompt consumption at `rust/pg-spawnd/src/native_writer_commands.rs::execute`. Share one resolver and serialized format across both paths. Bind persisted launch evidence to the delivered card and avoid duplicate hydration of identical admitted input.

## Reuse

Use the public interfaces planned by CARD-REFS and CONTEXT-RESOLVER. Use `rust/pg-spawnd/src/runs.rs::store_prompt` for the existing persisted prompt boundary.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `card_context_delivers_pinned_files_rules_and_keeper_links` | `rust/pg-spawnd/src/card_context_tests.rs` | new | Prepare a real launch fixture and inspect delivered exact write text, rules, links, and pins. |
| B1 | `card_context_refuses_broken_ref_before_adapter_start` | `rust/pg-spawnd/src/card_context_tests.rs` | new | Inject an unresolved typed reference and assert the child and launch artifacts are absent. |
| X1 | `card_context_truncates_only_optional_text_at_declared_bound` | `rust/pg-spawnd/src/card_context_tests.rs` | new | Exercise multibyte optional text, protected text and mandatory overflow, checking exact output bounds and refusal. |

## Non-goals

Keep context ordering with CARD-PACK-TOKENS and leave prompt compression out of the hydration path.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd card_context
```



## Open questions

- Q1. Which bound applies before CARD-PACK-TOKENS is active? Options are the existing effective launch-card allowance or an explicit mandatory and optional budget from the pack item. Default is the existing launch limit with an explicit unit and measured refusal until the pack budget is available.
