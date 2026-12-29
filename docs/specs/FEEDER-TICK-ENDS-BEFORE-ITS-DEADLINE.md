# FEEDER-TICK-ENDS-BEFORE-ITS-DEADLINE

- plan_source. SHA-256 c47c1e7631d37391572c12b5e3cfac796cdf42589ee800441f658a0d200bc9ec of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. bb649729d4e59a4dc057cd9a1a315daff946dca491b6f435af4b04d2f783946d
- tree SHA-256. 144e5a232d8002af313a07084534f45dffb9f2e764afa2b4c976465d4ea92f74
- evidence_after_deploy. For each of three hosts retain a complete 24-hour shadow window with under 1 percent of ticks ending with either named refusal combined and median CPU under 10 seconds. Record peak memory and before/after profiles.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Cap the recurring work of the full feeder tick and meet its existing deadline on all three shadow hosts.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The feeder reads current writer state and the landing backlog, then records a bounded decision.

Takes in. Due tick, cached run fingerprints and live reconciliation.

Gives. A decision or a named unreadable source within the existing deadline.

Replaces. Repeated reads of terminal records on warm ticks.

## Decision sources

Source summary. December 25 shadow measurements. Part 725bf094b cached ended records and added source diagnostics. The full-tick bound and fleet window remain.

The landed `rust/plangraph-cli/tests/feeder_safety/records.rs::ended_runs_cost_a_tick_no_reads_and_no_programs_however_many_they_are` caps cached warm record reads at eight and child programs at twenty in its fixture. Its implementation report still traces one open per old record to landing backlog. Profile the real tick including that query under `skills/profiling/SKILL.md`. Use the same fixture before and after, record CPU, wall time, RSS, reads and child processes, and require decision parity on identical inputs.

## State and ownership

Use `feeder/records.rs` and `worker-core/src/run/ended_runs.rs` for closed-record fingerprints. Invalidate on change and retain mandatory live-writer reconciliation. Attribute `writers_unreadable` to the failing source. Keep the deadline and fail-closed behavior.

## Call paths

- E1. Drive `feeder/runtime/command.rs::run_mechanical_tick` through `feeder/runtime/judge.rs::judge`, `feeder/places.rs::writers` and `land/waiting.rs::report`. Wire a bounded local inventory snapshot through `feeder/backlog.rs::sample` and its `land-train waiting` child invocation and the waiting branch of `land/cli.rs` into `land/waiting.rs::report`. Have the parent pass a reference to its per-tick snapshot over a private input, retain standalone CLI inventory reads, and reject incomplete or stale inventory under the same deadline. Feeder paths overlap open PR #1809. Coordinate at these functions.

## Reuse

Reuse `feeder/runtime/judge.rs`'s `unreadable_source`. Add the optional inventory argument to `oversight/checks/ready.rs::observe`, carry it through `oversight/mod.rs::landing_waiting`, and pass the tick snapshot from `land/waiting.rs::report`. Update `land/review_retry.rs::run` at its `landing_waiting` call to pass `None`, preserving the standalone discovery path. The separate `waiting.rs::evaluate` probes Keeper waiting state. Use the evidence-acquisition skill for the fleet comparison.

## Tests

- X1. E1, changed. cargo target plangraph-cli::feeder_safety::records::full_tick_work_stays_bounded_with_landing_backlog. Asserts B1's full tick with 500 aged records then a larger warm fixture with fixed read/program caps, unchanged decisions and precise source errors.

## Non-goals

Keeper snapshot latency stays with LE-KEEPER-SNAPSHOT-OVER-20S-REFUSES-FEEDER-TRIALS.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Cap the recurring work of the full feeder tick and meet its existing deadline on all three shadow hosts. | X1 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
