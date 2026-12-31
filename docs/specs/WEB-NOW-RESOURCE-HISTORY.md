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

Writer counts include verified hand-started batch writers. If process discovery fails, a positive count from the recorded agents remains available and the frame marks it with `writers_partial`. When no writer is verified, a missing process scan or run directory leaves a gap.

## Writer counts
Each frame also holds, per computer, the listed agents with the role `implement`, `fix` or `writer` in the state `running`, `waiting` or `blocked`. A computer that is unreadable, has no agent list or could not read its run records has a gap in the count. Telemetry shows the hourly means.

## Harness observations

The host scanner collects bounded Codex and Claude transcript summaries while the inventory reads runs and processes. The role join gets a fresh reply budget when the inventory hands over its recorded evidence. Recorded roles take precedence over a batch branch, and a timestamped role change preserves earlier writer evidence. Sessions from an identified checkout can also carry an ordinary or unknown role. The wire includes digests, allowlisted attribution, timestamps and counts.

The host sends a digest for each eligible batch branch. A controller can use the same digest to compare a verified landing branch. The `turn_ended` timestamp records a completed Codex turn and clears when the session resumes. A completed Codex turn does not close a session. Once a transcript has been read through its complete lines and has been idle for an hour, the inbox records its last sign as the inferred end. The inbox chooses the freshest transcript across hosts and applies newer recorded role evidence independently. It retains the largest cumulative token packet and its model across partial observations. Claude child messages contribute to the parent's usage, and inherited message IDs count once. A total that spans distinct models uses the label `mixed`.

The collector rotates offers and tracks backlog by changed or previously unoffered revisions. Each page reserves space for open sessions and replays unchanged rows. The host keeps offers available for up to seven days after their transcripts age out of discovery. A coverage reason identifies a rebuilt checkpoint, a checkpoint limit or an interrupted sweep. When the private inbox has invalid JSON, incoming host pages rebuild it and the affected poll reports the recovery.

## Call paths
The existing five-minute read in deploy/systemd/plangraph-agents-view.service records the numbers before agent carry-forward. Once per release live_page/web_history.rs projects them into resource-history.json, which Now opens on its own route and Telemetry opens when a short resource range can use it. The projection uses computer names from the same published agents.json and disk indices within those computers. Now accepts the host index from older releases of the file.
The connection audit reads `last_observed_at`, the newest included frame's Unix timestamp, to check history freshness.

## Card and Details

Now draws each track beside its current reading and shows a bar when history is absent. Each memory or disk amount uses GiB below 1,024 GiB and TiB from 1,024 GiB on, dividing by 1,024. A listed drive uses its capacity for the bar and warns from 90 percent of capacity. When the computer reports only a disk summary, the reading and bar use the smaller of the positive drive total and the recorded allowance, or whichever limit is known. A zero allowance remains the limit and positive use fills the bar and triggers the warning. For a positive limit the warning starts at 90 percent. Memory uses its allowance for the bar and warns from 90 percent of the allowance.

Details uses cores for processor extents and the same GiB and TiB rule for memory and disk extents, machine totals and free space. Readings use the signed-in reader’s profile language or the browser’s default locale.

## Reuse

Use worker-core's private lock and atomic record replacement. Use the existing agent view's host contact and resource fields. Now keeps processor and memory colours by metric. Both pages use the disk ordinal for colour and line pattern and share the gap-aware trend component. Isolated readings use a marker matched to the line pattern.

## Tests
resource_history::tests checks missing slots, unreachable hosts, bounds, retention and concurrent writers. The live-page release test reads the resource store under the fixture HOME and checks the switched release. ui/tests/resource-history.spec.ts checks the named computer join, a gap, bounds and the disk summary with a present, missing or exhausted allowance.

## Non-goals
New host probes or synthetic readings. Legacy numbers carried for the current card never become history observations.

## Acceptance
At four computers and four disks each the projected file is under 300 KB. CPU, memory and disk tracks visibly break at missing slots and statistics use observed values. UI-FLOW-SCALE holds.

Resource history never answers for admission; a missing reading stays missing.

The harness inbox tests pass their host slice by reference.
