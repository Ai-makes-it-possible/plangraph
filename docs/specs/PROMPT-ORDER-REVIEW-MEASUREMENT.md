# PROMPT-ORDER-REVIEW-MEASUREMENT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V9, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V9.
base commit: stacked on PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS, pushed reference head 8d1104679f8de7f0f79c85e53847d208b39c6a39, or main after it lands. Native renderer cross-check at main 9b942c361cfe597f91bce5c4d73be8ab06c5d430.
card SHA-256: 9c27907212ad1bbcee29da49dc1294de269b42a13fce5612af10a77c709cc424
tree SHA-256: a73e4144c3b0adc436cc8cb490486ae25692858a840e0be7acf55e09c20df19a
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure whether objective-and-acceptance-first review briefs reduce constraint misses at equal cached-input cost.

## V9 prospective trial amendment

The reviewed historical measurement below remains a separate baseline control. Its historical date range and report-only check do not complete the proposed two-week V9 trial. The trial extends the same attested report, query and receipt with prospective arm, paired constraints and cache-cost metrics. The prospective objective is the card outcome.

### Decision sources

- Accepted plan §4 V9, §7, D-7251 and plan review r1 V7/V9. Require available V1 evidence and S3186 `PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS`. The latter's reviewed query lineage ends at `8d1104679`. Start stacked on that prerequisite's pushed head if still unlanded, with both predecessor passes and review against its own delta. If landed start from main. Do not copy the cohort implementation. The older evidence spec was design-reviewed at `d01b3ed59`. The current control layout is in `docs/operations/spawner-prompt-rules.md:3–5`; `role_header.rs::compose` and `native_writer_review.rs::review_prompt` supply the byte boundary for the fixed role prefix and native review scope. Reconfirm against those entry points.
- Dispatch accepts an attended-issued private arm receipt. It binds the attested worker, UTC start/end, frozen trial seed, approved reusable criteria IDs, prompt and prefix digests, array of append-only assignments keyed by part and generation, and serving leg/rate table revision. Neither arbitrary prompt content nor a missing assignment can opt into treatment.

### State and ownership

- The attended owner freezes 14 days of treatment and control cohorts before execution and attests the same worker. Keep the existing identity-bound UUID receipt, exposed query placeholders, private inputs and host-alias convention below. Blind adjudicators mark misses against numbered acceptance constraints in the private bundle. Missing plan assignment, serving provenance, unpriced usage and mixed-leg logs are exclusions with counts, not success. Store layout and digests before dispatch so retries use the original arm. Leave no acting lock in a read-only replay. A crash or retry retains the same logical attempt group and is charged once per actual provider call.

### Call paths and reuse

- Opt in only at the native review brief builder with treatment receipt and exact cohort. Following the immutable fixed prefix, put objective then acceptance first in the variable body. Leave one short closing checklist last. Keep constraint content and existing source bindings identical. Review fallback/reopen uses saved arm and content for the same scope. Existing routes retain their policy, seat counts and verdict grammar. Reuse S2 `review_order.rs::{execute,compare,usage}` for `health review-order`, adding `--bundle DIR` to consume attestation, per-run constraint outcomes and price evidence. Keep historical invocation and its attribution controls intact.

### Tests

- `review_order_trial_preserves_prefix_and_all_constraints` drives native prompt composition and resumed review on synthetic briefs: compare prefix bytes and constraint IDs across arms; missing grant selects control. `review_order_trial_replays_attested_pairs_and_exclusions` drives the query with digest/worker mismatch, mixed leg, missing constraints, missing usage, and matching paired rows. `review_order_trial_applies_equal_cached_cost_and_escape_bounds` drives the report calculation with paired rows and failing denominator/cost cases. All assert prospective fields absent on the base. Maintain the reviewed historical E1–E3 controls below.

### Acceptance

- Draw matched items over 14 consecutive UTC days on the same attested worker. Block by serving leg, task role, scope complexity, input size band and unchanged prefix; preassign arms by seed, alternating order in matched blocks. Require at least 30 eligible pairs. Adopt when constraint misses per 100 applicable constraints fall by at least 20% relative, cached-input token cost per qualified run stays within 2% of control using single-leg provider usage multiplied by frozen prices, and overall input cost and no-verdict rates grow by at most 5% relative with zero additional confirmed critical misses. Use the independent adjudication, S2 query and provider receipts. Zero baseline misses, missing pricing, inadequate input balance/sample or mixed evidence means inconclusive and keep current layout. Drop on harm or complete no-benefit. The card tests use synthetic inputs. An independent attended replay of the retained private bundle must match the published aggregate before adoption.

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

- T1. The card's `check_cmd` reads the public report, which is absent at the base. It rejects missing or invalid exclusions, unbalanced usage or ratios, empty or incorrectly flagged matched strata, incorrect aggregate counts, mismatched worker aliases, malformed or real-value query arguments and noncanonical references. It also checks all matched and unmatched rows and requires positive aggregate review and input-token denominators.
- T2. The card's `heldout_check` runs the real E1 query and compares the result against the deliverable. The operator supplies the trusted receipt independently of the writer. Removing the receipt or substituting an unrelated worker, interval or record collection must fail. The S2 binary must implement the verb before this check runs; a zero-test Cargo filter cannot substitute for replay.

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
