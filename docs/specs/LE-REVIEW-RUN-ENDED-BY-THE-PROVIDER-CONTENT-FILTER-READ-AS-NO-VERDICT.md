# LE-REVIEW-RUN-ENDED-BY-THE-PROVIDER-CONTENT-FILTER-READ-AS-NO-VERDICT

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-RUN-ENDED-BY-THE-PROVIDER-CONTENT-FILTER-READ-AS-NO-VERDICT, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 50cb50acdddaad523ec029e9a309914cc26c6383d2e7f84d18842839efe50cec.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 8a1646dd06b29b20156f093af8487c4ed3b4e7efad1c94995de4db95db65f2f1
- tree SHA-256. bad9f41f10cde5dae984a91dce5ebb80f2a3231950c83b63580e82949abdfc05
- evidence_after_deploy. Capture a real refusal reason through normal operation, or record seven deployed days with zero unclassified refusals. Use passive observations.

## Objective

Record a provider content-filter refusal as a terminal review outcome with an attended handoff.

## Decision sources

Extend the existing terminal `model_refusal` path in `src/plangraph/spawner/exit_outcome.py::refusal_record`, the stop in `src/plangraph/spawner/service.py:870`, and Rust's existing retry exclusion. Treat `content_filter` as a subtype of model refusal. Prefer the exact finished-attempt gateway witness decoded by `rust/pg-spawnd/src/gateway_witness_rows.rs::finish_reason`, with the allowlisted structured value `content_filter`. For the Codex non-gateway incident, accept that harness's exact terminal stderr diagnostic `ERROR: This content was flagged for possible cybersecurity risk` only on its own failed attempt, outside captured assistant prose, tool output and quoted lines. Recognize the existing trusted terminal refusal event when the adapter has one. Generic errors, mismatched gateway bindings and text inside the diff or answer supply no subtype.

## State and ownership

Persist reason `model_refusal` and detail `content_filter` with exact attempt, head and admitted leg. Retain the normalized detail through reporting. Use the existing Keeper class `needs_input` for this attended stop in the unchanged schema. Cancellation, verified cleanup errors and binding failures retain their existing precedence. The Rust review-health report counts refusal attempts per leg and time window, deduplicated by run and attempt, with a separate refusal count and no outage or no-verdict sample for demotion. Keep the final refusal visible without creating a vote or changing leg availability.

## Call paths

- E1. Complete the bound witness read before verdict promotion at `rust/pg-spawnd/src/runs.rs::finish_with_allowlist`. Preserve the attempt-scoped witness emitted by `rust/pg-spawnd/src/gateway_witness.rs` when an authenticated provider refusal has no ordinary successful exit. Project the terminal result through `rust/pg-spawnd/src/attempt_outcome.rs::project` as needs_input for Keeper, retaining the exact reason and subtype in the authoritative local run report. The spawner retry hook, part executor and `rust/plangraph-cli/src/review_fallback.rs::recover` stop automatic replacement. Keep the run out of generic no-verdict booking in `rust/plangraph-cli/src/review_no_verdict.rs::book` and route demotion in `rust/pg-spawnd/src/review_health.rs::demote`. Surface the reason and subtype to the operator.

## Reuse

Retain existing model-refusal handling, bound gateway telemetry and the run-attempt projection. `src/plangraph/keeper/schema.py:29` already allows needs_input, and `src/plangraph/spawner/notify.py::retry_spawn_attempts` forwards the existing projection. Keep the early Codex-only reporting request as item-digest provenance in the review handoff. This spec extends the landed model-refusal path and introduces no second refusal reason or retry policy.

## Tests

- X1. E1, changed. cargo target review_provider_refusal::provider_refusal_is_terminal_and_keeps_leg_health. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_provider_refusal.rs` (new). Drive an exact bound gateway row with finish_reason content_filter and a separate Codex failed-stderr fixture with the listed diagnostic. Feed a mismatched gateway tag, quoted answer diagnostic and unstructured prose as negatives. Assert reason, subtype, exact head, one report count under the recorded leg, no health demotion or outage booking and needs_input projection accepted by the existing Keeper class contract.

- X2. E1, changed. cargo target review_provider_refusal_cli::review_dispatch_reports_provider_refusal_without_fallback. Asserts B1's observable outcome. File `rust/plangraph-cli/tests/review_provider_refusal_cli.rs` (new). Drive the public review command and check the saved report and launch calls. Require a terminal refusal with the subtype, one launch and zero queued replacements.

## Non-goals

Provider refusal is terminal for this automated review request. Keep regular transport and quota failure cases in their existing policies.

## Open questions

- Q1. Where should a refusal be handed off? A. Existing attended run report. B. The report plus the existing operator alert sink. Default A. The proposed alternate-provider redispatch requires a revised item contract.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A terminal provider refusal retains model_refusal with its content_filter subtype, leaves leg availability unchanged and ends automated review of the refused request. | X1 X2 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / Capture a real refusal reason through normal operation, or record seven deployed days with zero unclassified refusals. Use passive observations. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/tests/review_provider_refusal.rs`, `rust/plangraph-cli/tests/review_provider_refusal_cli.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
