# WEB-NOW-RESOURCE-HISTORY

- plan_source. Batch brief ui-16, item WEB-NOW-RESOURCE-HISTORY.
- base commit. 43c4ad831f0e75bd7fd4c31be07b090abd4db2f5
- card SHA-256. 4384027a558e1bd8e8ff9cd2b77cf8c00bb49abe8f82e9b75c601db726721697
- tree SHA-256. 76fcf65e5c078a693ec1788d424dda61c04c627eb19348183e6bd357b5321369
- evidence_after_deploy. At four computers and four disks each the projected file is under 300 KB. CPU, memory and disk tracks visibly break at missing slots and statistics use observed values. UI-FLOW-SCALE holds.

## Objective
Show used processor cores, used memory in GiB and used GiB of each disk over the last 24 hours on Now.

## Decision sources
Batch ui-16 item A. The current projection is described in WEB-NEXT-NOW.

## State and ownership
The controller's agents-view --write owns one private resource-history.json beside agents-view.json. Keep every reading from seven days, then the latest frame per UTC hour through day 30. Retain explicit empty frames. A four MiB hard cap drops oldest frames first. A private lock serializes writers and atomic replacement leaves the previous store readable if interrupted.

## Writer counts
Each frame also holds, per computer, the listed agents with the role `implement` or `fix` in the state `running`, `waiting` or `blocked`. Hand-started processes on batch writer branches receive the implement role. An unreadable inventory or process table gives a gap. A missing run directory can still yield a count of proven hand-started writers, with an empty observation left unknown. The adjacent harness summaries carry a checkout repository digest for matching to the telemetry collector. Telemetry shows the hourly means; `resource-history.json` as published does not change.

## Call paths
The existing five-minute read in deploy/systemd/plangraph-agents-view.service records the numbers before agent carry-forward. Once per release live_page/web_history.rs projects them into resource-history.json, which Now opens on its own route and Telemetry opens when a short resource range can use it. The projection uses computer names from the same published agents.json and disk indices within those computers. Now accepts the host index from older releases of the file.
The connection audit reads `last_observed_at`, the newest included frame's Unix timestamp, to check history freshness.

## Card and Details

Now draws each track beside its current reading and shows a bar when history is absent. Used and total storage each use TB from 1,000 GB and GB below it, as in “861 GB of 1.01 TB”. A reading at or above 90 percent of allowance uses the warning colour.

Details labels each track's lowest, median and highest values in cores for processor use and GiB for memory and disk use. Disk totals and free space in Details also use GiB. Details formats the extents using the signed-in reader's profile language, with up to two fractional digits. If the profile has no supported language, the browser's default locale supplies the number format.

## Reuse

Use worker-core's private lock and atomic record replacement. Use the existing agent view's host contact and resource fields and the same palette of metric kinds and gap-aware trend component as Telemetry.

## Tests
resource_history::tests checks missing slots, unreachable hosts, bounds, retention and concurrent writers. The live-page release test reads the resource store under the fixture HOME and checks the switched release. ui/tests/resource-history.spec.ts checks the named computer join, a gap, bounds and the summary.

## Non-goals
New host probes or synthetic readings. Legacy numbers carried for the current card never become history observations.

## Acceptance
At four computers and four disks each the projected file is under 300 KB. CPU, memory and disk tracks visibly break at missing slots and statistics use observed values. UI-FLOW-SCALE holds.
