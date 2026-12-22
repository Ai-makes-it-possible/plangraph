# CARD-PREHYDRATED-CONTEXT

- plan_source. Supplied keeper digest for `plangraph:CARD-PREHYDRATED-CONTEXT` in batch sb19-1102. SHA-256 of the reviewed input 614b6fc465b0c950b483e533dceb922e94f1f21b37ea870c186c9eb6e5ff0c21
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. d161f7f7808babd569997cab6948a9c46dc3b48fbd8825aa9d85ec20b1e300e3
- tree SHA-256. 9e82248ef9fffe022e1cbf8dfcbb4130b58a049bbe6d216750bc93a1178de2f8
- evidence_after_deploy. Record resolved artifacts and paired tool reads, comparing the original zero-of-1,479 legacy card.context baseline separately from new hydration adoption.

## Objective

Resolve an item's validated files, keeper links and rules into its launch card before starting the agent.

## Decision sources

D-6677 establishes the hydration step after CARD-REFS. Use its typed pins and CONTEXT-RESOLVER's snapshot-scoped facts. CARD-PACK-TOKENS owns ordering. The existing local planner pack reads paths in `src/plangraph/planner/context_pack.py:296`. The spawn output is a pre-resolved payload backed by the launch pin.

Land CONTEXT-RESOLVER’s shared adapter output and native writer resume extractions before editing either parent. Until that happens this card is unclaimable. Re-pin to the landed parent ceilings and keep the hydration dispatch within them. The publisher uses the same existing retry adapter call and needs no retry file split.

## State and ownership

Preserve the legacy `card.context` slice list of `{path,start,end}` entries accepted by `src/plangraph/spawner/context_pack.py:171`. Store the resolved manifest in a separate, server-owned `prehydrated_context` launch artifact. Bind it to the original prompt, item, role, exact Keeper/mirror revisions, validated refs and rendering budget. Row provenance records the source and exact byte range. Retain mandatory write references and cited rules in full. Refuse claimed mandatory overflows or broken refs. Cut optional bytes only on declared UTF-8 boundaries. A create reference contributes its validated absent-target status and parent provenance. Cache the sealed per-run result: duplicate preparations of identical admitted inputs reuse it and reconstruct the outgoing prompt from the original bytes once. A different pin, role or prompt triggers fresh validation. Caller-supplied data can neither replace nor attest to the artifact.

## Call paths

At `rust/pg-spawnd/src/launch.rs::request_for_launch` resolve into the launch artifact and append its rendered block to the outbound `request.prompt` before adapter serialization. Send the original legacy `card.context` through the existing Python adapter. That adapter validates the slice list at `src/plangraph/spawner/launch_spec.py:284` and passes the supplied prompt into `_leg_prompt` at `src/plangraph/spawner/launch_spec.py:298`; the rendered block therefore reaches the agent through the existing adapter without Python changes. Extend `rust/pg-spawnd/src/native_writer_commands.rs::execute` to use the same function before the native prompt handoff. Reuse the same artifact on queue admission, split or retry for an unchanged pin. Retry already enters the common adapter at `rust/pg-spawnd/src/review_retry.rs:402`. Resolve or reuse the artifact at that seam using the request’s run identity and original input. Keep the retry caller and its Cargo handoff outside this write set. Include that retry route in X4. Verify the actual final prompt bound and refuse if legacy preparation cannot deliver the mandatory text.

- E1. Exercise `card_context_delivers_pinned_files_rules_and_keeper_links` at its entry point described below.
- E2. Exercise `card_context_refuses_broken_ref_before_adapter_start` at its entry point described below.
- E3. Exercise `card_context_truncates_only_optional_text_at_declared_bound` at its entry point described below.
- E4. Exercise `card_context_reprepare_does_not_repeat_hydration` at its entry point described below.

## Reuse

Extract the existing prompt persistence in `rust/pg-spawnd/src/runs.rs::store_prompt` into `runs/prompt_record.rs` before adding the artifact binding. Keep the existing entry callable and preserve release, retry and evidence behavior. Limit parent changes to delegation and preserve its no-growth ceiling.

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Reuse CARD-REFS and CONTEXT-RESOLVER's approved typed interfaces and the existing prompt record boundary `rust/pg-spawnd/src/runs.rs::store_prompt`. Continue invoking the frozen legacy slice parser with its existing type. Pack ordering stays with CARD-PACK-TOKENS.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target pg-spawnd::card_context_tests::card_context_delivers_pinned_files_rules_and_keeper_links. Asserts B1's outcome. `rust/pg-spawnd/src/card_context_tests.rs` (new test, new file).
- X2. E2, changed. cargo target pg-spawnd::card_context_tests::card_context_refuses_broken_ref_before_adapter_start. Asserts B2's outcome. `rust/pg-spawnd/src/card_context_tests.rs` (new test, new file).
- X3. E3, changed. cargo target pg-spawnd::card_context_tests::card_context_truncates_only_optional_text_at_declared_bound. Asserts B3's outcome. `rust/pg-spawnd/src/card_context_tests.rs` (new test, new file).
- X4. E4, changed. cargo target pg-spawnd::card_context_tests::card_context_reprepare_does_not_repeat_hydration. Asserts B4's outcome. `rust/pg-spawnd/src/card_context_tests.rs` (new test, new file).

## Non-goals

Keep context ordering with CARD-PACK-TOKENS and leave prompt compression out of the hydration path.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Prepare a real launch fixture and inspect delivered exact write text, rules, links, and pins. | X1 |
| B2 | E2 | Inject an unresolved typed reference and assert the child and launch artifacts are absent. | X2 |
| B3 | E3 | Exercise multibyte optional text, protected text and mandatory overflow, checking exact output bounds and refusal. | X3 |
| B4 | E4 | Use an adapter fixture plus same admitted input and changed pin. Assert one resolver call and one rendered block on repeat, then a fresh resolution. Also pass a valid legacy slice through the frozen adapter and compare the final provider prompt. | X4 |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - CONTEXT-RESOLVER launch and native writer splits required' >&2; exit 1; fi
```

After the predecessor lands, restore an exact-selector check for X1–X4 and retain the card’s independent legacy-launch heldout. Before activating, verify the actual split files and native hydration entry.

## Open questions

- Q1. Which bound applies before CARD-PACK-TOKENS is active? Options are the existing effective launch-card allowance or an explicit mandatory and optional budget from the pack item. Default is the existing launch limit with an explicit unit and measured refusal until the pack budget is available.
