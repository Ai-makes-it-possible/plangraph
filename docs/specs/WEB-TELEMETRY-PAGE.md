# WEB-TELEMETRY-PAGE

- plan_source. Batch brief ui-16, item WEB-TELEMETRY-PAGE.
- base commit. 43c4ad831f0e75bd7fd4c31be07b090abd4db2f5
- card SHA-256. 4b0189c0aa8d749da3f36a1bbcfc75558f044b007906394cac7b7064efbf7317
- tree SHA-256. 9314a5d8f63b617fd512a0434a452a74aaf10d58dced85df0ffafbccbf12d728
- evidence_after_deploy. The route fetches a bounded file only on entry. Failed sources yield a reason, and all charts expose their observed dates and missing coverage.

## Objective
A lazy Telemetry page reads existing stores for seven measurements with UTC today, seven and thirty calendar-day spans.

## Decision sources
Batch ui-16 item B and docs/throughput-telemetry.md. Installed collector schedules describe intended cadence. The controller's database, run roots and history are unavailable in this seat, so actual current coverage is unverified. The publisher reports coverage and observation dates from the data it finds.

| Number | Store and reader | Age and availability |
| --- | --- | --- |
| Merged pull requests | Throughput merge ledger, throughput/landings.rs::report, distinct proved forge PR numbers | Hourly collector, last captured hour. Legacy landing parts are not PR observations. |
| Items done | throughput_hourly.items_closed, throughput/page.rs::read | Hourly collector, last captured hour. Source counts Keeper closures for the configured project. |
| Start to merge | Proved merge ledger joined to Inputs::load native writer accepted final heads and started timestamp | Hourly merge cohort with retained run records, exact matches only. |
| Review rounds | Inputs::load native writer review_rounds for the same proved merged heads | As of matched runs in the merge cohort. A review seat or Keeper review-passed event is not a round. |
| CI minutes | weekly_five_numbers, written by throughput/weekly.rs::publish, reads completed GitHub job attempts with weekly_ci::collect | Weekly UTC cohort. No daily CI minute total is persisted. Report the covered intervals without distributing a weekly total across days. |
| Tokens | Throughput accept parts from run attempt ledgers, using the same accepted part source as Db::report | Hourly cohort, only complete recorded usage. |
| Computer load | worker-core resource_history from agents-view --write | Five minutes, new history starts on deployment. Seven days of full readings with hourly thinning afterward. |
| Time to merge | throughput_pr_time from the queue's pull request lookup and the old landing table, throughput/page_merge_time.rs | Hourly collector. One value per pull request. |
| Writers at work | writer counts in resource_history frames, live_page/web_telemetry_load.rs | Hourly means per computer for the last seven days, from five-minute samples. Only agents with a recorded writer role. Tokens of these sessions are not measured. |
| Keeper context | pg-telemetry::report_client | Reads current PostgreSQL events, gives event counts and weekly seat evidence, which cannot supply missing per-day PRs, proof of rounds or CI minutes. |

## State and ownership
One 300 KB projection uses the existing telemetry stores with fixed metric labels, UTC time data and numeric results. Project labels require current published plan membership and the private-word mask. Model values must match the shipped catalog and pass the current private-word and credential masks before aggregation. Load and writer rows use the computer names in the published agent inventory. Disks use numbered labels within a computer.

## Missing sources
Every chart can carry a `reason`: its source is not set, empty, unreadable or older than its limit (`last record of DATE`). The page shows it in place of an empty chart and its table, or beside data that is old. Load and writer charts take it from the agent samples, old after `agents_stale_seconds` of configuration/settings-page.toml. The other charts take it from the states the collector stores (docs/throughput-telemetry.md).

Empty throughput charts distinguish an empty hourly store, a store with hourly readings for other repositories only, and a span with no readings for the selected repository. The message includes no repository names.

## Call paths
live_page/web_telemetry.rs puts telemetry.json beside plan.json. App lazily opens the page at #/telemetry. Each chart carries its own age and coverage, offers a table and downloads the selected data as CSV.
The connection audit reads the projection's `generated_at` Unix timestamp. Individual sources report their own freshness on the charts.
The release test checks that this timestamp falls within the publication run.

The throughput charts use `PLANGRAPH_THROUGHPUT_REPO` from the collector environment file. If the override is absent or blank, they use the publisher's repository.

## Reuse
The throughput ledger and native writer records own measurements. The CI week stays a week. The resource history store is shared with Now. Partial observations are labeled and missing values remain gaps.

## Tests
`throughput/page_tests.rs` checks a hand-counted daily fixture, sparse and empty observations, repository-specific empty text, weekly CI intervals and masking at projection. `live_page/web_telemetry_release_tests.rs` checks collector repository selection and the publisher fallback. `ui/tests/telemetry.spec.ts` exercises data, gaps, empty data, chart table and CSV at both widths. UI-FLOW-SCALE bounds the lazy visit.

## Non-goals
Polling GitHub or a database from the browser, per-day estimates from weekly values, and publication of raw source records.

## Acceptance
The route fetches a bounded file only on entry. Failed sources yield a reason, and all charts expose their observed dates and missing coverage.
