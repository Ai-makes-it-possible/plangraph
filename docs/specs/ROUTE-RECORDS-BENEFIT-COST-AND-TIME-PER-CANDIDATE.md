# ROUTE-RECORDS-BENEFIT-COST-AND-TIME-PER-CANDIDATE

- plan_source. SHA-256 6ca52f6334fa760925b00217aa458b17aa219b7753c69f7b9d1bcea7ab254772 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 1a77829ffee41c58fb8a953f58d790c64e1402ee44934123b320c7064c17c2e1
- tree SHA-256. 96626e3fa9163309f17dc3d7838765f8bbcdc4a55431a41f938f8fb1c703f3b5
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

Extend the existing attempt route projection with one typed row per eligible leg/effort/harness before top-five truncation. Keep rejected rows and their reasons. Record expected verified success, USD per attempt and elapsed seconds from comparable finished role/class/leg cells with sample count and window. Use the configured route-shadow sample floor independently for each measured term. Record verified outcomes as a fraction where verification was actually resolved, cost as the arithmetic mean of populated USD observations, and elapsed seconds as the arithmetic mean of recorded finish minus start (exclude negative or missing durations). Keep benchmark score and benchmark cost as distinct inputs. Never read a benchmark score as a success probability. Historical elapsed seconds is missing when neither observation nor a same-unit benchmark is available. Each metric records source, window and sample count or a null with explicit reason. The shadow scorer remains benchmark-only: `Bench::utility` requires both score and USD cost, computes score minus ten times USD, and does not use time or measured success. Record its version, candidate inputs and choice, breaking equal scores by leg and effort. Where no candidate can be scored, record a null shadow choice and why. Preserve pins, actual selections and fallback order exactly.

## State and ownership

Persist additive optional `candidate_metrics_v1` in the existing route and attempt record. Upgrade the Keeper reader first and verify a fixture attempt with the new field is accepted by its `attempt_outcome.rs` validator and embedded `store_card_updates.py` path. Deploy new spawner emission only after the Keeper accepts the field; roll emission back before rolling Keeper back. Old rows decode with the versioned block absent. Bind at the final route projection and join real selection and terminal outcome by existing run and attempt IDs plus generation. Update through the existing terminal projection so retry neither duplicates rows nor rewrites historical estimates. Retain old top-five consumers and expose telemetry completeness in the existing route-shadow reader.

## Call paths

- E1. Extend `rust/pg-spawnd/src/placement.rs::route`, `runs.rs::start_prepared` and `attempt_outcome.rs::route` and `project`. Include native runs with captured route results and legacy outcomes normalized by the existing Rust attempt projector. Use `rust/plangraph-cli/src/route_shadow/input.rs::attempts` and the existing Keeper attempts plus run-evidence queries as the cache producer input. Extend `route_shadow/mod.rs::run` with `--export-candidate-metrics FILE` for the existing scheduled shadow collector and refresh it hourly. Produce a fleet-distributable aggregate only: UTC window and as-of, keyed by role, task class, leg, effort and harness, including matching benchmark terms. Use the previous seven complete UTC days, a 60-second refresh deadline, and refuse incomplete query coverage or a truncated export. Run the exporter hourly on the existing Keeper-host telemetry principal, using the current route-shadow service and timer. Preserve the daily report by writing it on the first successful hourly cycle after its existing scheduled time. Export to `route-candidate-metrics.json` in the existing route-shadow state directory by staging then atomic rename. Spawners refresh a private local cached copy hourly through the configured controller route using the existing bounded fleet SSH transport and a Rust `route-shadow --serve-candidate-metrics` command that serves only the fixed aggregate file. Keep the aggregate pull off the admission path and use the existing spawner owner poll loop for scheduling. The pull has a 10-second budget and 1 MiB cap. Retain the previous complete cache on refresh failure. Configure the pull only where the controller route is already authorized.

## Reuse

Extract the pure shared scorer and candidate metric types to `rust/worker-core` from `route_shadow/input.rs::Bench::utility` and the existing route projection. Load the local versioned aggregate once per cache revision, with a 1 MiB limit, a 50 ms reads-and-decode budget and a two-hour freshness limit. Resolve candidate rows locally in `placement.rs::route` and the chosen-attempt projection, before top-five truncation, from the eligible legs and their resolved model/harness/effort. Record `cache_missing`, `cache_stale`, `cache_unreadable`, `insufficient_samples` or `no_compatible_cell` by term as applicable. Route time makes no per-card Keeper reads. Expose complete, incomplete and legacy-missing route counts and missing reasons in the existing route-shadow report.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/worker-core/src/route_candidate_metrics.rs` maps to `docs/SPAWNER.md`.

Register the source mapping `rust/plangraph-cli/src/route_shadow/candidate_export.rs` to `docs/SPAWNER.md` in its own fragment.

Register the source mapping `rust/pg-spawnd/src/route_candidate_cache.rs` to `docs/SPAWNER.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_tools::route_candidate_metrics_are_additive_and_join_once. Asserts B1's all eligible candidates including beyond five, per-metric source, explicit missing vs zero, shadow/real choice, unchanged routing and one terminal join after retry.
- X2. E1, changed. cargo target plangraph-cli::route_shadow::route_shadow_reads_legacy_and_candidate_metric_rows. Asserts B1's one legacy route with the block absent, one fully populated route and one route with a null term and named reason. Assert the CLI reports one of each coverage classification and the exact missing reason and identical benchmark scorer output. X3 owns export aggregation and refresh failure.

- X3. E1, changed. cargo target plangraph-cli::route_shadow::candidate_export_preserves_complete_cache_on_refresh_failure. Asserts B1's aggregate values and missing terms from fixture Keeper attempts and per-card evidence, and preserves the previous cache on timeout or truncated input.

## Non-goals

ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION remains gated by ROUTE-UTILITY-PROPOSAL-TO-THE-OWNER.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Record benefit, cost and time for every eligible route candidate beside the shadow choice and observed outcome. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI.

## Open questions

None.
