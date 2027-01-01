# WEB-TELEMETRY-PAGE

- plan_source. Batch brief ui-16, item WEB-TELEMETRY-PAGE.
- base commit. 43c4ad831f0e75bd7fd4c31be07b090abd4db2f5
- card SHA-256. 4b0189c0aa8d749da3f36a1bbcfc75558f044b007906394cac7b7064efbf7317
- tree SHA-256. 9314a5d8f63b617fd512a0434a452a74aaf10d58dced85df0ffafbccbf12d728
- evidence_after_deploy. The route fetches a bounded file only on entry. Failed sources yield a reason, and all charts expose their observed dates and missing coverage.

## Objective
The Telemetry page starts with joined 24 h, 7 days, 30 days and Own range controls. Own accepts UTC dates and times. Range, grouping and available project, computer and model filters are in the address. Cards form two columns from 1,100 pixels. Kind groups tracks in one card per chart, with per-computer disk pictures. Computer and Project group the same series into their sections and put unassigned series last.

## Decision sources
Batch ui-16 item B and docs/throughput-telemetry.md. Installed collector schedules describe intended cadence. The controller's database, run roots and history are unavailable in this seat, so actual current coverage is unverified. The publisher reports coverage and observation dates from the data it finds.

| Number | Store and reader | Age and availability |
| --- | --- | --- |
| Merged pull requests | Throughput merge ledger, throughput/landings.rs::report, distinct proved forge PR numbers | Hourly collector, last captured hour. Legacy landing parts are not PR observations. |
| Items done | throughput_hourly.items_closed, throughput/page.rs::read | Hourly collector, last captured hour. Source counts Keeper closures for the configured project. |
| Start to merge | Verified merge membership joined to an accepted native writer start or an unambiguous stored harness writer | The native start takes precedence when it yields a measurement. When both sides report a branch, the publisher computes the digest of the verified landing branch and compares it with the session tag. A mismatch rules out that part. With missing branch evidence, the session must match exactly one part by item. |
| Review rounds | Distinct whole-head review results per verified landed pull request | Historical results require the same GitHub repository and PR number. A scoped seat contributes through validated evidence for the whole head. Two recorded reviews of the same head count as one round. Witness-only results use the verified landing project when it is unique. |
| CI minutes | weekly_five_numbers, written by throughput/weekly.rs::publish, reads completed GitHub job attempts with weekly_ci::collect | Weekly UTC cohort. No daily CI minute total is persisted. Report the covered intervals without distributing a weekly total across days. |
| Tokens | Measured accepted parts and admitted closed harness sessions | Daily sums use the UTC landing day for accepted parts and each settled harness increment's original UTC day and attribution. Older sessions without increments use the UTC last activity day. A surviving accepted transcript charge or native measurement replaces writer increments while non-writer increments remain. Unknown usage and unresolved coverage are shown beside the totals. |
| Computer load | worker-core resource_history from agents-view --write | Five minutes, new history starts on deployment. Seven days of full readings with hourly thinning afterward. |
| Time to merge | The legacy `landing` table matches the repository key without regard to case and measures build start to landing. Queue lookups in `throughput_pr_time` measure ready for review to merge. | Hourly collector. One value per pull request in the window, with the legacy measurement taking precedence. |
| Writers at work | writer counts in resource_history frames, live_page/web_telemetry_load.rs | Hourly means per computer for the last seven days, from five-minute samples. Only agents with a recorded writer role. Tokens of these sessions are not measured. |
| Keeper context | pg-telemetry::report_client | Reads current PostgreSQL events, gives event counts and weekly seat evidence, which cannot supply missing per-day PRs, proof of rounds or CI minutes. |

## State and ownership
One 300 KB projection uses the existing telemetry stores with fixed metric labels, UTC time data and numeric results. Project labels require current published plan membership and the private-word mask. Model values must match the shipped catalog and pass the current private-word and credential masks before aggregation. Load and writer rows use the computer names in the published agent inventory. A short range covered by the public resource history uses the five-minute processor, memory and disk rows. If the history is unavailable, the daily rows state the reason. Disks use the exact published computer and disk ordinal to recover the published name and capacity where available.

## Missing sources
Empty charts are counted under one closed disclosure, with each name, source reason or unsupported filter inside. The page distinguishes an unset source, an unreadable store and a collector without observations. The page follows a configured former name once the store has collected under the new name. The repository lookup and chart queries use the same SQLite snapshot. Collector-source freshness uses the clock after that snapshot opens. A chart with old data shows the last record date beside the plot. Load and writer charts use `agents_stale_seconds` from `configuration/settings-page.toml`. Other charts use the source states described in `docs/throughput-telemetry.md`.

Empty throughput charts distinguish an empty hourly store, a store with hourly readings for other repositories only, and a span with no readings for the selected repository. The message includes no repository names.

## Call paths
live_page/web_telemetry.rs puts telemetry.json beside plan.json. App lazily opens the page at #/telemetry. A single series shows its latest reading in the heading area. Multiple series put their latest readings in the legend. Daily sums mark the current day as “today so far”. A range with one reading per series shows readings without a plot. Plots start at zero and drop a leading gap longer than a quarter of the selected range, labelling the first reading date. Merge times display in hours and disks with a known capacity in percent, with used and total storage beside the latest value. Disk names and capacities come from agents.json, matched by computer and disk index. Point at a reading or use the arrow keys on the plot. Legend entries switch individual series and keep their colours when filtering. The info button shows the source, age and coverage. The export dialog opens with the page range and publishes CSV or JSON with the same fields as its preview. It follows the selected series and includes rows whose start is at or after From and before To. The dialog bounds the range to the published 30 daily days, seven hourly days or one day of five-minute readings, and shows the resolution and publication times. Plotted and spoken memory and disk amounts use GiB below 1,024 GiB and TiB from 1,024 GiB on. Exported storage values stay in GiB, named in the preview header and the CSV column `value_gib`. Other exported values keep their recorded units. A stored weekly CI interval retains its original start and end.
The connection audit reads the projection's `generated_at` Unix timestamp. Individual sources report their own freshness on the charts.
The release test checks that this timestamp falls within the publication run.

Telemetry orders computer, project, model and label identities from the full publication before grouping, filtering or swapping in five-minute history. The processor, memory and writer charts share the computer positions. Project-only series use the Telemetry palette in every grouping. A disk uses its published ordinal, shared with Now, and disk plots separate computers and separate percentage and absolute scales. Six colours and four line patterns give 24 distinct styles. Isolated readings use a distinct marker for each pattern, and the legend shows the same strokes and markers as the plot. The legend says “Line styles repeat.” when its entries reuse a style. Memory and disk headings omit the unit because each reading carries its own. When a daily series has only one reading in the selected range, the card suggests seven days only if the range is shorter.

The throughput charts use `PLANGRAPH_THROUGHPUT_REPO` from the collector environment file. If the override is absent or blank, they use the publisher's repository.

The publisher reads stored sessions and landing membership in one snapshot. Only chart aggregates, approved dimensions, and aggregate coverage notes reach the projection. It preserves immutable landing receipts and stores newly verified branch evidence alongside them. Review counts are a lower bound when records are unavailable. A repository move rebuilds session totals from surviving rows and checks linked replacement markers against surviving accepted usage.

## Reuse
The throughput ledger and native writer records own measurements. The CI week stays a week. The resource history store is shared with Now. Partial observations are labeled and missing values remain gaps.
The [H8 batch proof projection](ONE-PIPELINE-BATCH-PAGE.md#internal-proof-projection) reads typed batch receipts and is exercised through Rust fixtures.

## Tests
`throughput/page_tests.rs` checks a hand-counted daily fixture, sparse and empty observations, repository-specific empty text, weekly CI intervals and masking at projection. `throughput/page_evidence_tests.rs` exercises the read path with stored sessions, unusable native starts, overlapping usage, malformed input and independent pull request review history. `live_page/web_telemetry_release_tests.rs` checks collector repository selection and the publisher fallback. `ui/tests/telemetry.spec.ts` exercises range and grouping, disk scales by computer, legend strokes and markers, gaps, empty data, chart previews, keyboard dismissal and downloaded files. UI-FLOW-SCALE bounds the lazy visit.

## Non-goals
Polling GitHub or a database from the browser, per-day estimates from weekly values, and publication of raw source records.

## Acceptance
The route fetches a bounded file only on entry. Failed sources yield a reason, and all charts expose their observed dates and missing coverage.

Review rounds of a landed pull request are counted from stored split outcomes; a missing historical witness or an unknown train membership is reported as a gap.

The repository-move test follows the same rule: its fixture sessions carry shipped model names.
