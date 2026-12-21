# LE-FEEDER-AUTHORIZED-HOST-ROLL-OUT

- plan_source. Supplied item contract in spec batch sb6. SHA-256 of the supplied title 9f3d47d8bb2cb79f5a2e6d867b82098e2b4d22c3e2a245681e343aee32acb145
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 57909aa36ea5dfe253e81a74d1c0f773969d9869543852810f891c851eee6fb3
- tree SHA-256. c288300a674fef3567f0db2b27033ca7f5f933c2251d0f89a0affb28014caaea
- evidence_after_deploy. One scoped GO and before/after baseline per host. Publish hourly resource admission, idle gaps, overlap checks and fix continuity plus main commits per day and writer active share.

## Objective

Produce an authorized rollout and 24-hour observation for each approved production feeder host while preserving existing writer ownership.

## Decision sources

This is the attended rollout and observation slice of FEEDER-LIVE-ALL-HOSTS. The operator must explicitly lift D-7220 for live feeder use and approve a separate scoped GO naming each host, merged release and live step. Require the installed binary to reflect that freeze lift. Keep the local feeder.off hold and shadow posture through installation and readback, and clear the hold only under that GO immediately before live enablement. The plan names the Linux desktop and workstation WSL, and preserves the existing coding worker's ownership. Verify each canonical host identity in private deployment records before action. The checked-in pg-feeder unit is shadow by default. Use the existing live drop-in procedure from deploy/systemd/README.md and the installed release from merged main. THROUGHPUT-TELEMETRY supplies counting and writer-time definitions through docs/throughput-telemetry.md:30–46.

## State and ownership

The host owner keeps the timer, active release receipt and scoped GO. Collect baseline first for comparable workload mix, available host capacity and telemetry coverage. Take the common window from the latest authorized activation. Observe the same 24 consecutive covered UTC hours for all approved hosts and retain each individual activation timestamp. Record gaps and extend together until the same complete window is available. Join writer runs by stable session and item, and check concurrent leases and intersecting file scope over their overlap intervals. Measure idle per observable writer while eligible work and admission headroom exist, retaining causes and durations for every gap. An authorization or liveness failure remains visible in the rollout record, and any revert to shadow follows the host owner's recorded GO conditions.

## Call paths

- E1. With feeder.off still in place, verify the current release, freeze-lift decision and each scoped GO, then run installed feeder readback. Clear the hold only for that host under the GO and verify the admitted live unit. The driver preserves existing claims and sessions when applying the drop-in.
- E2. Use the scheduled feeder decision rows and plangraph throughput report through throughput.rs::execute. Cross-check run and reservation evidence, including a fix continuing the original session, before accepting the hourly record.

## Reuse

Reuse the shipped units, host release receipts, feeder readback and THROUGHPUT-TELEMETRY. The tracked runbook change holds the repeatable evidence checklist and schema. Store operational logs and host identities in the private release record.

## Tests

This operational item is verified on the approved host scope through recorded GO, native readback and the production evidence below.

## Non-goals

New units, a feeder implementation change, and migration of ownership are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `plangraph feed --once --readback --live-facts`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | recorded D-7220 lift, matching per-host GO and release/readback under feeder.off precede its authorized removal and live enablement | judged: live host authority / recorded D-7220 lift, matching per-host GO and release/readback under feeder.off precede its authorized removal and live enablement / release verification and timestamped unit readback |
| B2 | E2 | one common 24-hour covered window starting at or after the latest activation, with hourly rows per approved host with resource admission, no idle gap over 15 minutes, zero concurrent overlapping paths, and a fix observed in its original session | judged: requires a production observation / one common 24-hour covered window starting at or after the latest activation, with hourly rows per approved host with resource admission, no idle gap over 15 minutes, zero concurrent overlapping paths, and a fix observed in its original session / joined feeder, run and throughput evidence with commits per day and writer active share against baseline |

## Open questions

- Which comparable baseline period should be used? Default: the immediately preceding complete 24 hours with recorded mix and capacity. Option: a comparable earlier weekday window when predecessor telemetry is incomplete.
- How should no observed fix be handled within the first day? Default: keep observing until a natural fix is joined to its original session. Option: use a separate approved representative fix on the same host.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
