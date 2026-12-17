# EXPERIMENT-SCOPED-MEMORY-RECALL-YIELD

- plan_source: Accepted pipeline plan v1.1, §5 F4, §§7 and 12; MAP2 F4, R4, R6 PG-US-03 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after F1; F1 orders delivery only; adopt listed memory commits if still missing).
- card SHA-256: 5726ad5e74d386615f73c7a079c5678595882df17f30b4d7f4e3954704554a4a
- tree SHA-256: 7dbac95114a53902048ed1bc765e115872693cd1a07a58ec3ec023aab878b6cd
- evidence_after_deploy: Attach blinded paired pass counts, recall latency quantiles, attempt cost, adverse cases and the preregistered adopt, drop or inconclusive result.

## Objective

Measure whether scoped pull memory improves verified task completion over a fixed spec-only control.

## Decision sources

R4 §§3 and 7 describe limited recall-use evidence. The existing pull boundary is `rust/pg-spawnd/src/memory_legs.rs::block` and the command producer is `rust/og-memory/src/commands.rs`. Use the rollout's existing memory applicability and project selection. Emit one timing event per actual lookup with role, closed outcome (ok, empty, unavailable, refused), and elapsed milliseconds. Join experiment rows to the existing attempt ID on the runner side. No content, snippet, query, project label, path, provider text or raw error belongs in this telemetry.

Freeze 40 eligible tasks and their exact approved spec bytes, checkout, pinned model and effort, tool allowlist, attempt limits and verifier before the first run. Seed AB/BA ordering, one isolated checkout per arm, and pin the same allowed memory revision for all B attempts. A uses the spec only, B uses that spec plus the existing scoped pull. Neither arm changes graph state during the trial. A blind verifier records first-attempt acceptance per task. Analyze the first 40 complete pairs within 14 UTC days; failures after admission are observations, while missing receipts remain missing. Report matched differences and paired 95% intervals.

Adopt only if B improves first-attempt acceptance by at least 10 percentage points, the paired interval excludes zero, no B attempt adds confirmed HIGH or reuses revoked guidance, B p95 recall is at most 2 seconds, and paid cost per verified success is at most 5% above A. Drop if complete comparable evidence shows nonpositive benefit, any such harm case, p95 above the limit, or cost overrun. Other outcomes are inconclusive. Use existing acceptance receipts for benefit, blind finding and canonical revocation rows for harm, recall timings for p95 and admitted attempt ledgers including failures/retries for costs. Missing required costs or fewer than 40 pairs by day 14 prevents adoption. Use a preauthorized budget or a no-charge cohort. Paid execution otherwise waits on F2 and owner approval.

## State and ownership

Trial manifests and receipts live in the private evidence bundle. The CLI verifier validates version, exact cohort and one row per arm/task before reporting. Retry preserves identity and a duplicate observation refuses. Timing follows the existing launcher's event ownership. Dry analysis performs no model calls. Exit on failed publication leaves only the previous completed summary.

## Call paths

Instrument the native and general launcher at their existing memory pull, including resume/retry when a lookup actually occurs. The analysis command reads a sealed bundle and returns a typed result. A policy-inapplicable role performs no recall and has no recall event.

## Reuse

Use `memory_legs::block` and existing scoped `og-memory brief` handling. MAP2 identifies public graph transport `583d55b6b` and its native child `46e16fc1d`. When absent from the writer base, take the transport first and the native hook second, using the tree's complete union. Preserve their existing test and docs changes, the public-graph credential boundary and the feature flag. Add telemetry and trial logic only after the pull is present.

## Tests

- `memory_telemetry_contains_role_outcome_and_duration_only` drives actual launcher memory calls via fixture transport for success, empty and outage and checks one event each, no content and no record for the control arm.
- `native_memory_trial_arms_pin_the_same_inputs` drives the native writer prompt fixture and verifies byte-identical spec, tool allowance, checkout and model across arms and only the B arm calling scoped recall.
- `memory_trial_uses_paired_thresholds_and_stops_on_harm` drives the analysis CLI for adopt, drop and inconclusive, missing/duplicate receipts, revoked advice, budget cost and high findings. Main does not produce the telemetry or command.

## Non-goals

Ranked recall, memory writes, extra review seats or a change to standing memory authority.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd memory_legs && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd native_writer && cargo test --manifest-path rust/Cargo.toml -p og-memory --lib && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test memory_trial`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: RESEARCH-GRAPH-SOURCE-CLAIM-LINKS (shared evidence CLI and Omnigraph code; neither item needs the other's runtime output)
