# ROUTE-RECORDS-BENEFIT-COST-AND-TIME-PER-CANDIDATE

- plan_source. SHA-256 6ca52f6334fa760925b00217aa458b17aa219b7753c69f7b9d1bcea7ab254772 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. a9554c12a8f85c5dcba3fac995cf1b8c89fe9e400dfc0a8205b8d7705a83cb86
- tree SHA-256. 155b3b36a88479f6ffe33c12dc2f3cd32aa7f0933afed02e1987d12545a077d5
- evidence_after_deploy. Over seven complete days verify every implement, review and research route has the candidate fields or missing reasons and at least 95 percent of ended runs join by attempt ID.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Record benefit, cost and time for every eligible route candidate beside the shadow choice and observed outcome.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Spawner records the route choice and inputs. Terminal projection joins the outcome.

Takes in. Eligible candidates, historical measurements, benchmarks and attempt identity.

Gives. Per-candidate metrics and a shadow comparison.

Replaces. A route record that omits the evidence behind candidates.

## Decision sources

Source summary. December 26 O18. Step 1 is telemetry only, before a separately approved production utility chooser.

Extend the existing attempt route projection with one typed row per eligible leg/effort/harness before top-five truncation. Keep rejected rows and their reasons. Record expected verified success, USD per attempt and elapsed seconds from comparable finished role/class/leg cells with sample count and window. Below the existing route-shadow sample floor, use a matching benchmark cell when present. Each metric independently records source or an explicit unavailability reason and a missing value. Reuse the existing shadow function, record its inputs/version and exempt missing terms according to the existing scorer. Where no candidate can be scored, record a null shadow choice and why. Preserve pins, actual selections and fallback order exactly.

## State and ownership

Persist the additive versioned data in the existing route and attempt record, with old-row read compatibility. Bind at the final route projection and join real selection and terminal outcome by existing run and attempt IDs plus generation. Update through the existing terminal projection so retry neither duplicates rows nor rewrites historical estimates. Retain old top-five consumers and expose telemetry completeness in the existing route-shadow reader.

## Call paths

- E1. Extend `rust/pg-spawnd/src/placement.rs::route`, `runs.rs::start_prepared` and `attempt_outcome.rs::route` and `project`. Include native runs with captured route results and legacy outcomes normalized by the existing Rust attempt projector. Extend `rust/plangraph-cli/src/route_shadow/input.rs::Bench` and its report reader so the online observer and offline comparison use the same scorer.

## Reuse

Extract the pure shared scorer and candidate metric types to `rust/worker-core` from `route_shadow/input.rs::Bench::utility` and the existing route projection. Use cache or bounded lookups for metrics and keep telemetry failures out of the launch decision.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/route_candidate_metrics.rs` maps to `docs/SPAWNER.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_tools::route_candidate_metrics_are_additive_and_join_once. Asserts B1's all eligible candidates including beyond five, per-metric source, explicit missing vs zero, shadow/real choice, unchanged routing and one terminal join after retry.
- X2. E1, changed. cargo target plangraph-cli::route_shadow::route_shadow_reads_legacy_and_candidate_metric_rows. Asserts B1's old and new record compatibility and identical scorer output.

## Non-goals

ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION remains gated by ROUTE-UTILITY-PROPOSAL-TO-THE-OWNER.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Record benefit, cost and time for every eligible route candidate beside the shadow choice and observed outcome. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI.

## Open questions

None.
