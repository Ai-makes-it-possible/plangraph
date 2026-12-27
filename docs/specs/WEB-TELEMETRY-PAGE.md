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
| Start to merge | Proved merge ledger joined to accepted spawner heads and identifiable writer sessions | A stored session from the published repository supplies a start when one branch or item joins one PR and one unmatched writer. |
| Review rounds | Exact-head review witnesses and recorded review histories joined to merged PRs | Distinct reviewed heads per PR with a writer record. Incomplete and missing history name the affected PRs. |
| CI minutes | weekly_five_numbers, written by throughput/weekly.rs::publish, reads completed GitHub job attempts with weekly_ci::collect | Weekly UTC cohort. No daily CI minute total is persisted. Report the covered intervals without distributing a weekly total across days. |
| Tokens | Accepted-part attempt ledgers and the landing database’s daily harness totals by role | Accepted tokens follow landing time. Unmatched session totals accumulate on their first observed closed day. |
| Computer load | worker-core resource_history from agents-view --write | Five minutes, new history starts on deployment. Seven days of full readings with hourly thinning afterward. |
| Time to merge | The legacy `landing` table matches the repository key without regard to case and measures build start to landing. Queue lookups in `throughput_pr_time` measure ready for review to merge. | Hourly collector. One value per pull request in the window, with the legacy measurement taking precedence. |
| Writers at work | Writer counts in resource-history frames | Hourly means per computer from five-minute samples. Hand-started processes on batch writer branches count alongside recorded implement and fix roles. |
| Keeper context | pg-telemetry::report_client | Reads current PostgreSQL events, gives event counts and weekly seat evidence, which cannot supply missing per-day PRs, proof of rounds or CI minutes. |

## State and ownership
One 300 KB projection uses the existing telemetry stores with fixed metric labels, UTC time data and numeric results. Project labels require current published plan membership and the private-word mask. Model values must match the shipped catalog and pass the current private-word and credential masks before aggregation. Load, writer and session rows use the computer names in the published agent inventory. Disks use numbered labels within a computer.

## Missing sources
An empty chart shows its reason in place of the plot and table. The page distinguishes an unset source, an unreadable store and a collector without observations. The page follows a configured former name once the store has collected under the new name. The repository lookup and chart queries use the same SQLite snapshot. Collector-source freshness uses the clock after that snapshot opens. A chart with old data shows the last record date beside the plot. Tokens and Start to merge show the stored harness source state even when the other sources supply values. Load and writer charts use `agents_stale_seconds` from `configuration/settings-page.toml`. Other charts use the source states described in `docs/throughput-telemetry.md`.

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
