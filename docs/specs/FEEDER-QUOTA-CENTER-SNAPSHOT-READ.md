# FEEDER-QUOTA-CENTER-SNAPSHOT-READ

Outcome. Read fresh center quota on workers without local Codex observations while preserving affirmative floor evidence and stale-quota diagnostics.

- plan_source. Keeper card FEEDER-QUOTA-CENTER-SNAPSHOT-READ and D-6826, slice 5 of the FEEDER-LIVE-ALL-HOSTS replan.
- base commit. d948affa1da9565f12c58fb981bbf2dbc04974ad
- implementation commit. d174689f7
- card SHA-256. f15eaf9c1319dd11667517c85a58a847268e7475be981be9d89fa14edfef93a4
- tree SHA-256. ddc3d52220ffe677510b82d4df1979a4dd85830a98662e5ed8acaa32637cd00e
- evidence_after_deploy. Deploy the rebuilt CLI and policy under the feeder rollout GO. Provide the center snapshot at the configured path before enabling worker timers.

## Decisions

- D1. Workers without local quota observations need an admission input. A fresh envelope alone does not establish that the observations are usable.
- D2. Keep local Codex observations authoritative when present. Otherwise apply both freshness limits in `feeder/quota/center.rs::center_rows`. D-7462 records unavailable quota as a notice with both ages when available. Use the lowest fresh window per account, then the best eligible account. A window at or below the floor excludes its account even when a sibling is unusable. Refuse only when every account with fresh evidence is below the floor or booked, or an active unscoped limit covers the native leg. Keep writer count and RAM reservations in the capacity line. `feeder/notices.rs::observe` stores notice totals, and `oversight/checks/feeder_notice.rs::evaluate` warns after 24 hours of repeated observations on the same host.
- D3. `feeder/quota/booked.rs::active_limits` reads active Codex limit events scoped to their account or leg. A real success clears an older booking in the same scope, including harness rows fanned out to other Codex aliases. A routine probe leaves it active. The verified recovery path in `src/plangraph/spawner/leg_probe.py::probe` retires captured bookings. The feeder uses that evidence for older harness aliases within the same scope. A store read failure records its own notice.

## Entry points

- E1. Center quota reader and facts outcome in rust/plangraph-cli/src/feeder/quota.rs and sources.rs.
- E2. Live feeder decision in rust/plangraph-cli/src/feeder/runtime.rs.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A worker without local rows uses a fresh center snapshot. A host with local Codex observations keeps its local reader. | X1 |
| B2 | E1 E2 | Missing, malformed, expired or unusable snapshots record `quota_stale` with the two ages or unknown values. One fresh low window excludes its account even with unusable sibling windows. An eligible healthy account still admits. A booking for another account or combo leaves remaining capacity usable. | X2 |
| B3 | E2 | A stale-quota decision retains the writer count and RAM reservation reported by a fresh tick. | X3 |

## Verification

- X1. `a_host_without_codex_rows_reads_the_center_file_and_never_gets_null_quota` and `aliases_exhaustion_freshness_and_account_isolation`.
- X2. `center_snapshot_is_used_while_fresh_and_names_its_age_when_stale`, `a_fresh_envelope_around_old_or_empty_observations_is_stale_quota_with_ages` and `dry_tick_refuses_fresh_low_windows_even_when_siblings_are_unusable` cover the decoder and incomplete-account decision. `dry_tick_applies_the_account_quota_decision_table` covers the account, combo and recovery cases through both readers. `dry_tick_reads_codex_booking_aliases_and_applies_recovery` covers the native and routed aliases. `dry_tick_counts_notices_across_recorded_ticks` and `feeder_notice_alarms_at_twenty_four_hours_only_for_current_streaks` cover persisted counts and oversight.
- X3. `a_stale_quota_notice_keeps_the_writers_and_ram_reservation_of_a_fresh_tick` and `center_quota_drives_live_admission_and_preserves_capacity_when_stale`.

## Scope and reuse

- R1. Reuse the current account and window evaluation. Snapshot publishing and delivery are separate work.

## Open points for design approval

None.
