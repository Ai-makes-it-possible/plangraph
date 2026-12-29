# ROUTE-RECORDS-BENEFIT-COST-AND-TIME-PER-CANDIDATE

- plan_source. SHA-256 6ca52f6334fa760925b00217aa458b17aa219b7753c69f7b9d1bcea7ab254772 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 0c14e35b494b4e9f6422880c1a04c29055e5209e8082abe2c5b58f6e6fe8c536
- tree SHA-256. cea548aa3cdacb09bbd35254decfee85750860385a98fbee631cd90e98c66a3e
- evidence_after_deploy. Read a seven-day shadow report with one populated candidate cell and one named missing term.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Report measured benefit, cost and elapsed time for observed candidate cells in route-shadow.

## Decision sources

Source summary. December 26 O18. Step 1 is telemetry only, before a separately approved production utility chooser.

route_shadow/input.rs::attempts already enriches Keeper attempts with verified run receipts. store_card_updates.py returns started_at and ended_at. The CLI already accepts fixture files and publishes reports.

## State and ownership

Add candidate_metrics_v1 to the existing JSON report. Use started_at to select the report window and require a known end at or before its upper bound. Group completed implement, review and research attempts in the requested UTC window by role, task class, chosen leg, effort and harness. Count exclusions for missing identity or end time. Deduplicate by attempt ID, refusing conflicting copies. Report verified successes over observations with resolved verification, mean USD over finite nonnegative costs and mean seconds from valid end minus start timestamps. Use the existing sample floor per term. Record window, source and sample count, or null with no_observations or insufficient_samples. Zero is valid. Decode ended_at as optional on older rows. Preserve the benchmark scorer.

## Call paths

- E1. route_shadow/mod.rs::run reads route_shadow/input.rs::attempts and calls candidate_metrics.rs for the aggregation and includes its result through the existing JSON entry point.

## Reuse

Map candidate_metrics.rs to docs/routing.md.
Review: rejected, remote cache retrieval follows this report. hosts.rs::Role has no Keeper variant. The retrieval item must expose and reuse fleet_collect.rs::has_deploy_role with the keeper token in env.PG_HOST_ROLES, select a unique non-inventory match and include fleet_collect.rs in its write set.

## Tests

- X1. E1, changed. cargo target plangraph-cli::route_shadow::report_groups_candidate_measurements_with_independent_sample_floors. Asserts B1's result. Drive the CLI with fixture attempts covering independent denominators, zero, absent cost, invalid timing, duplicate attempts and legacy rows. Assert existing JSON fields and shadow choice.

## Non-goals

Fleet distribution, per-route candidate projection before top-five truncation and terminal joins follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The shadow report exposes measured terms or named missing reasons for observed candidate cells. | X1 |
