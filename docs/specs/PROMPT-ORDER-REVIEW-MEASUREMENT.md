# PROMPT-ORDER-REVIEW-MEASUREMENT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V9, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V9.
base commit: require an updated pushed head of PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS containing the native review renderer and scope preparation on main 9b942c361cfe597f91bce5c4d73be8ab06c5d430, or green main after that S2 update lands. S2 historical query reference 8d1104679f8de7f0f79c85e53847d208b39c6a39.
card SHA-256: f4a4a5060f30d1b92972785dbb16a261a3217a9b07ab057557aca1dc062f3746
tree SHA-256: 7a9d9603034a71df959121875b6cb112c307e70f5123eb04e5b1d80c5e16f442
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure whether objective-and-acceptance-first review briefs reduce constraint misses at equal cached-input cost.

## V9 prospective trial amendment

The reviewed historical measurement below remains a separate baseline control. Its historical date range and report-only check do not complete the proposed two-week V9 trial. The trial extends the same attested report, query and receipt with prospective arm, paired constraints and cache-cost metrics. The prospective objective is the card outcome.

### Decision sources

- Accepted plan §4 V9, §7, D-7251 and plan review r1 V7/V9. Require available V1 evidence and S3186 `PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS`. The latter's reviewed query lineage ends at `8d1104679`. Its inline prompt construction at `8d1104679:rust/pg-spawnd/src/native_writer_review.rs:280` predates the main review renderer. Require the refreshed S2 head specified above, with both predecessor passes and review against its own delta if stacked. Keep `native_writer_prompt.rs` as the existing quoting helper on the refreshed head. Scope implementation to the renderer and final delivered review carriers. The older evidence spec was design-reviewed at `d01b3ed59`. Control layout is in `docs/operations/spawner-prompt-rules.md:3–5`. Reuse the actual versioned review-role prefix from `writer_families.rs::render_review_brief` as called by `native_writer_review.rs:502–511` and preserve route-specific fixed bytes and the review skill. `role_header.rs:45` composes implementation instructions.
- Dispatch accepts an attended-issued private arm receipt. It binds the attested worker, UTC bounds, frozen seed, approved reusable criteria IDs, prompt and prefix digests, serving leg/rate table revision and append-only assignments keyed by exact part/generation (ordinary review uses its bound full scope). A per-item objective comes from the enrolled card's structured `outcome` and acceptance from the admitted done criteria (`native_writer_review.rs:246–254`) plus required-test inventory. Bind those exact blocks with the expanded writer brief and criteria digest before composing either layout. Missing or mismatched assignment selects ordinary control outside the prospective cohort.

### State and ownership

- The attended owner freezes 14 days of treatment and control cohorts before execution and attests the same worker. Keep the existing identity-bound UUID receipt, exposed query placeholders, private inputs and host-alias convention below. Blind adjudicators mark misses against numbered acceptance constraints in the private bundle. Missing plan assignment, serving provenance, unpriced usage and mixed-leg logs are exclusions with counts, not success. Store layout and digests before dispatch so retries use the original arm. Leave no acting lock in a read-only replay. A crash or retry retains the same logical attempt group and is charged once per actual provider call.

### Call paths and reuse

- Opt in at native review brief composition using the attested scope. Keep the production prefix byte-for-byte, including the review-role text, pre-review prefix and carrier-specific inline or split envelope. Put objective and acceptance first in the variable body under treatment. Both arms carry the same constraint content and closing checklist, including exact-head, files, test-gaming and final-verdict syntax. Render that checklist once at the end of the actual delivered prompt, after inline diff rewriting or split patch prefix at `review_part_scope.rs:305–349`. Reuse `review_split.rs:121–140`'s output-marker boundary. Check and attest those final bytes in `runs.rs::start_prepared` after scope attachment and before prompt storage/send at lines 224–248. Retry or reopen uses the original exact assignment and criteria. ENTRY E09/E11/E14/E16/E18 retain admission and verdict owners.
- Extend S2 `review_order.rs::{execute,compare,usage}` with `health review-order --bundle DIR`. Prospective classification is determined only by the protected assignment keyed by exact scope and generation, with worker, content, layout, attempt and serving receipts checked. Two arms can interleave and both retain the same closing checklist. A control after a treatment stays control and no arm is inferred from prompt markers. Preserve S2's no-bundle historical rollout inference and its post-rollout leading-layout exclusion (`8d1104679:rust/pg-spawnd/src/review_order.rs:201–252`). Keep prospective and historical output populations distinct.

### Tests

- `review_order_trial_preserves_prefix_and_all_constraints` captures the final ordinary, inline-only and split patch-carrier prompts through the real native review launch, verifying each fixed prefix, objective/criteria placement, stable checklist IDs, one final checklist and exact criteria across arms and resume. Missing grant uses ordinary control. `review_order_trial_replays_attested_pairs_and_exclusions` drives the query with interleaved treatment then control sharing the closing checklist, wrong digest/worker, mixed leg, missing constraints and usage, and verifies historical-mode exclusions still hold. `review_order_trial_applies_equal_cached_cost_and_escape_bounds` drives the report calculation with paired rows and failed denominator/cost cases. All assert prospective behavior absent on the base. `review_order_attested_cli_replay` is the mandatory independent E3 check below.

### Acceptance

- Draw matched items over 14 consecutive UTC days on the same attested worker. Block by serving leg, task role, scope complexity, input size band, delivery carrier and unchanged prefix. Preassign arms by seed, alternating order in matched blocks. Require at least 30 eligible pairs. Adopt when constraint misses per 100 applicable constraints fall by at least 20% relative, cached-input token cost per qualified run stays within 2% of control using single-leg provider usage multiplied by frozen prices, and overall input cost and no-verdict rates grow by at most 5% relative with zero additional confirmed critical misses. Use the independent adjudication, S2 query and provider receipts. Zero baseline misses, missing pricing, inadequate input balance/sample or mixed evidence means inconclusive and keep current layout. Drop on harm or complete no-benefit. The card tests use synthetic inputs. An independent attended replay of the retained private bundle must match the published aggregate before adoption.

### Non-goals

- Verdict requirements, family selection, common instruction content and spender policy remain with their current owners.

## Reviewed historical cohort and attestation contract

The original report-only card and check are archived at `d01b3ed59`. References below to those checks describe the original contract. The prospective card adds Rust coverage and retains this independent replay.

### Objective

Measure review verdict completion and cache reuse for matched cohorts on the same attested coding worker around prompt-order rollout. Publish the aggregate JSON at `docs/evidence/PROMPT-ORDER-REVIEW-MEASUREMENT.json`.

### Decision sources

- Explicit dependency `plangraph:PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS`. D-6847 assigns the cohort query to S2 (`router/docs/decisions-log.md:323` in the plan-data checkout). The local S2 candidate `b161-measurement-s2` at `8d1104679f8de7f0f79c85e53847d208b39c6a39` is an interface reference. Its recorded historical sample lacks coding-worker attestation; it supplies the initial interval, not completion evidence.
- Base conventions are `docs/operations/spawner-prompt-rules.md:3`, `docs/spawner-reliability.md:85` and `rust/pg-spawnd/src/health_cli.rs::timestamp`. The S2 reference `rust/pg-spawnd/src/review_order.rs::compare` owns cohorts, exclusion reasons and usage interpretation, and its `execute` owns the read-only command.

### State and ownership

The attended operator attests the worker and rollout, binds the saved run collection to the receipt and supplies its private path for replay. Use an operator-issued canonical UUIDv4 as `attestation_ref`. It identifies the private receipt holding the real worker, exact timestamps, full invocation and saved attested inputs. Aggregate reports use the literal alias `attested-worker` for that same source in both cohorts. The report and mechanical check do not by themselves establish where records came from; mandatory replay checks the binding.

### Call paths

- E1. Use the S2 `pg-spawnd health review-order` binary on the attested state. Use the historical reference interval from November 11 inclusive to November 25 exclusive in UTC, or a separately approved expanded interval if the matched sample is insufficient. Record `window` as `since` and `until` integer UTC epoch seconds and `cohort_windows` as adjacent half-open `before` and `after` pairs cut at the attested rollout. The public `query` is the argv list `["pg-spawnd","health","review-order","--state","<state>","--since","<since>","--until","<until>","--host","<host>"]`. The private invocation substitutes the attested state, UTC timestamps and one worker exactly. Preserve the original S2 result under the private receipt.
- E2. Preserve S2 `strata` keys, `matched` booleans, all before/after tally fields and `excluded` counters. Publish `provenance.hosts` in each stratum as `{"before":{"attested-worker":N},"after":{"attested-worker":M}}` using the two cohort review counts. First confirm S2 raw host provenance has exactly the attested worker and that its count is the sum of those two cohorts. Unmatched rows remain visible outside `matched_total`. Each matched stratum requires reviews in each period. Add each matched count field into the total; compute ratios from the summed numerators and denominators. Preserve null shares for zero row denominators. Both aggregate denominators must be positive. Preserve mixed-leg exclusions separately from missing usage. Report input-size imbalance as a limitation when the prerequisite supplies only the serving-leg strata.
- E3. The independent replay uses `PG_REVIEW_MEASUREMENT_RECEIPT` pointing to the operator-supplied private JSON with `attestation_ref`, `worker`, `state_dir`, `since`, `rollout`, and `until`. Run with the installed or locally built S2-capable `pg-spawnd` on PATH and the attested saved inputs. Re-execute E1, compare the raw windows, exclusions, totals, and both cohort rows for every stratum, and verify raw single-worker provenance before comparing its public alias. A missing receipt, missing S2 verb, absent state, failed query or mismatch fails replay. Keep this mandatory check on the attended read-only evidence runner.

### Reuse

Consume S2 output, including its explicit counters for unlaunched, no prompt, unknown layout, post-rollout unreordered, no rollout evidence and missing start time. Reuse its usage-counting and output schema. This slice writes a report, with no second query implementation. Existing read-only evidence conventions are in `docs/spawner-reliability.md:85`.

### Tests

- T1. `review_order_public_report_checks_cohort_arithmetic` exercises the historical report verifier with synthetic reports during the card's main check. The same verifier must read the published historical report during E3 and fail if it is absent. Exercise excluded counts, usage and ratios, matched flags, aggregate counts, worker aliases, query placeholders and UUIDv4. Require positive aggregate review and input-token denominators.
- T2. The card's heldout command runs the explicitly ignored Rust integration test `review_order_attested_cli_replay` on the attended runner. Require exactly one executed test and the independently supplied receipt. It launches the installed S2-capable binary from protected PATH with E1's exact args and verifies the attestation, report schema and replay through E3. A missing receipt, substituted worker, changed interval or unrelated record collection fails.

### Non-goals

Keep the collector, rollout, route, verdict parsing and usage interpretation with their current owners. Preserve only approved aggregate data in the public report. The comparison reports associations, sample coverage and imbalance without inferring causality.

### Acceptance

T1 confirms the parameterized query, opaque reference, adjacent UTC windows, one attested-worker alias, complete count and exclusion structure, all denominator arithmetic and matched aggregates. T2 verifies the worker and rollout receipt and reproduces the figures from the saved input using the real query. A missing or empty attested sample leaves acceptance open.

### Review r1 dispositions

- R1-H2 accepted. T1 checks excluded counts, positive review counts on both matched sides, matched totals, and consistent worker aliases. T2 checks the real source identity.
- R1-M1 accepted. The held-out check is a mandatory report-specific attested replay rather than a Cargo filter.
- R1-M2 accepted. T1 checks exact placeholders and canonical UUIDv4; T2 binds the public reference to the private receipt.
- R1-L2 accepted. T1 names the actual inline card command.

Ship with: none (requires the separately reviewed attested-cohort producer)
