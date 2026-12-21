# REVIEW-SILENT-LEG-STREAK-S2

- plan_source. Operator item A review leg that stays silent several runs in a row is suppressed for 24 h, with a correct, deduplicated streak SHA-256 1a00039cfb23c5e34f66d2e4f97db1b7d35a7ec78fde158d5dddb88695870497
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. d582317580f16a0703e88b43a0df44f2d084fc796bba66609b56123fa8b428c4
- tree SHA-256. e7420b360bfbf93a7723d3e1888821428c073d7ebbe21f5260021ddb45a69740
- evidence_after_deploy. The item needs a green implementation lane and ACCEPT by another model family. No deployment is specified.

## Objective

Suppress a reviewer leg for 24 hours after a deduplicated streak of silent terminal runs.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “A review leg that stays silent several runs in a row is suppressed for 24 h, with a correct, deduplicated streak”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- The historical Python head is `30e84240e` and the removal is `ff3ec3e18`. The off-main Rust branch splices the four fixes at `a43e06c83` and `622c6b08f`. Main's `rust/pg-spawnd/src/review_health.rs::demote` has a different 4-of-10 health rule.
- Use structured terminal reason/result, terminal time, run ID and the last started leg. An integer attempt count uses the chosen leg. An actual verdict resets a streak. Infrastructure failure, refusal and cancellation are excluded unless the authoritative outcome class actually denotes silence. Ignore nonterminal and non-review rows.

## State and ownership

- Use the durable run records available before the first route as the source of truth. Derive from a full history window sufficient for a 24-hour lookback and an unexpired 24-hour suppression. Sort by terminal time with deterministic ties, deduplicate by run ID inside the applicable time window without a count cap, and consider only each leg's relevant consecutive outcomes.
- Suppression expires 24 hours after the terminal event that completes the streak. Apply consistently to first leg, alternates, review seats, coverage, and skip reasons. An incomplete route cannot masquerade as covered.

## Call paths

- E1. `rust/pg-spawnd/src/placement.rs::route` reads `records::list_runs` for automatic review routes. Feed it terminal records from the same source on first use, later route calls and alternate selection.

## Reuse

- Adapt the record-backed approach in `a43e06c83`. `rust/pg-spawnd/src/review_health.rs::answer` loads seat text and `::classify` classifies it. The existing `::report` builds the health report. Keep the rolling streak policy distinct from the report's health-rate calculation.

## Tests

- X1. E1, changed. cargo target review_silence_route::duplicate_after_205_outcomes_does_not_complete_streak. Asserts B1's a replay after 205 other outcomes counts once and a genuinely distinct run completes the streak
- X2. E1, changed. cargo target review_silence_route::terminal_save_before_first_route_uses_old_history. Asserts B2's the first route sees older records after the newest terminal save has already happened
- X3. E1, changed. cargo target review_silence_route::record_23_hours_old_counts_then_suppression_expires. Asserts B3's the 23-hour-old outcome participates and the leg returns at the 24-hour suppression boundary
- X4. E1, changed. cargo target review_silence_route::integer_attempts_falls_back_to_chosen_leg. Asserts B4's attempts set to 1 is accepted and contributes to the chosen leg without an error

## Non-goals

- Keep the existing reviewed Python files read-only. Do not revive a second mutable review-silent.json store when durable records already provide the evidence.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies a replay after 205 other outcomes counts once and a genuinely distinct run completes the streak. | X1 |
| B2 | E1 | The fixture verifies the first route sees older records after the newest terminal save has already happened. | X2 |
| B3 | E1 | The fixture verifies the 23-hour-old outcome participates and the leg returns at the 24-hour suppression boundary. | X3 |
| B4 | E1 | The fixture verifies attempts set to 1 is accepted and contributes to the chosen leg without an error. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_silence_route`

Update `docs/spawner-seats.md` for the affected entry points and committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- The supplied How ends mid-sentence and says 'several' runs. Should the threshold be three, as in the historical Rust branch, or an explicitly configured count? Default to the historical three with the same consecutive-outcome semantics, pending confirmation.
