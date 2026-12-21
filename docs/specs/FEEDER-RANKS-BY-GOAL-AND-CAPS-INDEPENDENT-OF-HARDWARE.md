# FEEDER-RANKS-BY-GOAL-AND-CAPS-INDEPENDENT-OF-HARDWARE

- plan_source. Supplied item contract in spec batch sb6. SHA-256 of the supplied title 3df6174e224e0401e5693b436e766897230badeb4a5b8b97651eb7ead7181e95
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. c93568e640f54ae007bc19acaf92ffd94cc1fbeafa87215e6d03f2a329f451e4
- tree SHA-256. 80aca3959a50c090cdf11af7952f0dbcc91f86597eb9c4b660cfcbc0b20840d2
- evidence_after_deploy. Retain 24 hours of decision rows showing goal category, host and fleet caps, token inputs and backlog, with refusal reasons and admitted starts.

## Objective

Rank eligible repairs and new work under project goal policy and bound feeder admissions by configured capacity, tokens and landing backlog.

## Decision sources

The supplied November order sets goal-ranked admission. The checked-in ITEM-CATEGORY-RANKED spec assigns catalog revisions and the optional ready fields category, category_rank and category_rank_revision to Keeper. Require that producer before switching category order. Preserve repair class precedence, then compare the configured goal rank before effective priority. A row with no classifiable category uses the approved missing-category ordering. Leave the remaining rank components to FEEDER-ORDER-USES-PLAN-WAVE-AND-UNBLOCKS-COUNT and coordinate the shared selection file.

The two Plan-Item commits are partial evidence. In main, capacity.rs::apply caps the RAM calculation, backlog.rs::sample supplies an existing refusal and attempts.rs::skip_barren blocks a fleet family. The estimate in feeder/mod.rs::card supplies a per-run estimate but does not reserve it. Keep provider quota and token accounting distinct.

## State and ownership

Resolve caps and backlog before any claim. Count one start and one estimate per connected batch. A fleet cap must include running and pending starts across hosts and reserve headroom atomically on the selected authority before claims. Bind reservations to the batch attempt, consume on confirmed or uncertain launch, compensate on confirmed pre-launch failure and reconcile uncertain attempts against durable run identity before reuse. A missing or stale authoritative sample blocks admission when the budget is enabled. Dry-run projects and consumes simulated headroom in order without writes. Preserve the existing Keeper claim and release fences. Log effective caps, category and revision, estimated cost, budget and backlog on the same decision row.

## Call paths

- E1. The live and readback path runs feeder/runtime.rs::decide and selection.rs::eligible. Make the same rank available to the offline batch selector through the decoded ready rows.
- E2. At feeder/workflow.rs::tick use one authority operation for a candidate batch before claims, and reconcile it at the existing final launch disposition. For the default coordinator option expose the reservation command through keeper_policy.rs, using the installed authenticated host transport from feeder/adapters.rs. Store the budget state under a single coordinator owner with transactional persistence. Enabled fleet limits require all feeder hosts to use that authority.

## Reuse

Reuse host/RAM limits, backlog sampling, family history and the category projection contract. Keep the existing spec-write-set gate. Roll out any shared file changes in sequence with the rank-wave item and quota publisher.

## Tests

- X1. E1, changed. cargo target plangraph_cli::budgeted_live_admission_reports_rank_cap_tokens_and_backlog. Asserts B1's result. With RAM for eight and host cap three, admit three. A speed item beats an other item of equal priority. Token and backlog refusals are distinguishable. Replay three barren family runs from different hosts.
- X2. E2, changed. cargo target feeder_two_host_simulation::concurrent_ticks_share_budget_reservations. Asserts B2's result. Race two ticks for the final fleet slot and token estimate. A prelaunch refusal returns headroom. An unknown launch keeps it, and stale evidence cannot create a reservation.

## Non-goals

Changing category management, Keeper write-set admission, provider quota semantics or launch ownership is outside this item.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib budgeted_live_admission_reports_rank_cap_tokens_and_backlog && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_two_host_simulation`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | With RAM for eight and host cap three, admit three. A speed item beats an other item of equal priority. Token and backlog refusals are distinguishable. Replay three barren family runs from different hosts. | X1 |
| B2 | E2 | Race two ticks for the final fleet slot and token estimate. A prelaunch refusal returns headroom. An unknown launch keeps it, and stale evidence cannot create a reservation. | X2 |

## Open questions

- What should set fleet cap and estimated token budget and their initial values? Default: require operator-provided positive limits before live enablement. Option: deploy in readback mode first and propose limits from measured volume.
- What accounting interval should the token estimate consume? Default: a configured UTC-day budget, charged on committed or possibly committed start. Option: use the provider reset window if a reliable, single reset authority is available.
- Which shared authority should serialize fleet reservations? Default: one coordinator-owned Rust reservation command with transactional state. Option: an existing authenticated Keeper native reservation API if the driver identifies one before dispatch.
- How should absent categories sort? Default: after configured categories using the category projection's null semantics. Option: classify eligible items before enabling ranking.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
