# LE-FEEDER-AUTHORIZED-HOST-ROLL-OUT

- plan_source. Supplied item contract in spec batch sb6. SHA-256 of the supplied title 9f3d47d8bb2cb79f5a2e6d867b82098e2b4d22c3e2a245681e343aee32acb145
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. f32a4f8a21600e52f784982486abc729a598ce8b69aa89e3c583f4b53d5e3850
- tree SHA-256. 04d07440b4901756163199d6298c5499a8c911f15c1f867b66f5700a1b0a116c
- evidence_after_deploy. One scoped GO and before/after baseline per host. Publish hourly resource admission, idle gaps, overlap checks and fix continuity plus main commits per day and writer active share.

## Objective

Produce an authorized rollout and 24-hour observation for each approved production feeder host while preserving existing writer ownership.

## Decision sources

The operator's scoped GO names one host, release and live step. The plan names the Linux desktop and workstation WSL, and preserves the existing coding worker's ownership. Verify each canonical host identity in private deployment records before action. The checked-in pg-feeder unit is shadow by default. Use the existing live drop-in procedure from deploy/systemd/README.md and the installed release from merged main. THROUGHPUT-TELEMETRY supplies counting and writer-time definitions through docs/throughput-telemetry.md:30–46.

## State and ownership

The host owner keeps the timer, active release receipt and scoped GO. Collect baseline first for comparable workload mix, available host capacity and telemetry coverage. Observe 24 consecutive covered hourly buckets per host after enablement. Report missing sample intervals and extend until there is a complete window. Join writer runs by stable session and item, and check concurrent leases and intersecting file scope over their overlap intervals. Measure idle per observable writer while eligible work and admission headroom exist, retaining causes and durations for every gap. An authorization or liveness failure remains visible in the rollout record, and any revert to shadow follows the host owner's recorded GO conditions.

## Call paths

- E1. Run the documented release verification and installed feeder readback before enabling the existing unit on each authorized host. The driver preserves existing claims and sessions when applying the drop-in.
- E2. Use the scheduled feeder decision rows and plangraph throughput report through throughput.rs::execute. Cross-check run and reservation evidence, including a fix continuing the original session, before accepting the hourly record.

## Reuse

Reuse the shipped units, host release receipts, feeder readback and THROUGHPUT-TELEMETRY. The tracked runbook change holds the repeatable evidence checklist and schema. Store operational logs and host identities in the private release record.

## Tests

This operational item is verified on the approved host scope through recorded GO, native readback and the production evidence below.

## Non-goals

New units, a feeder implementation change, and migration of ownership are outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `plangraph feed --once --readback --live-facts`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | matching per-host GO and release receipt precede enablement | judged: live host authority / matching per-host GO and release receipt precede enablement / release verification and timestamped unit readback |
| B2 | E2 | 24 complete hourly rows per approved host with resource admission, no idle gap over 15 minutes, zero concurrent overlapping paths, and a fix observed in its original session | judged: requires a production observation / 24 complete hourly rows per approved host with resource admission, no idle gap over 15 minutes, zero concurrent overlapping paths, and a fix observed in its original session / joined feeder, run and throughput evidence with commits per day and writer active share against baseline |

## Open questions

- Which comparable baseline period should be used? Default: the immediately preceding complete 24 hours with recorded mix and capacity. Option: a comparable earlier weekday window when predecessor telemetry is incomplete.
- How should no observed fix be handled within the first day? Default: keep observing until a natural fix is joined to its original session. Option: use a separate approved representative fix on the same host.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
