# LE-KEEPER-SNAPSHOT-OVER-20S-REFUSES-FEEDER-TRIALS

- plan_source. `plangraph:LE-KEEPER-SNAPSHOT-OVER-20S-REFUSES-FEEDER-TRIALS`, incident of 2026-12-24. SHA-256 e506c36486a0504899bec564246f4a9cab7f9ed7109499824d93f0c58fa5fc83 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. dfbe2554535e4b5cdd63336ea266873bd94a6d8e26a836ec5649dbc6d2722214
- tree SHA-256. 869c9667fb0fec6b92a6d09e528c7ecd8e9f64ef7835e7bbbc74ce68e85de88f
- evidence_after_deploy. One hour of the live Keeper journal before and after: no `snapshot_serve_timing` line has `serve_ms` above 20000 and no feeder line has `curl_exit=28`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A snapshot request answers within the 20 s the feeder waits (`KEEPER_CALL_SECONDS`), also while events arrive all the time.

What stands on `main`: KEEPER-SNAPSHOT-SERVE-COST builds one generation per committed head and shares it. It reached `main` on 2026-12-24 03:29 UTC (#1694), after the measurement of the item. Do not build a second cache.

What is missing, read in `snapshot_cache/cache.rs`:

1. `Build::finish` keeps a generation only when no newer head was seen during its build. Under steady commits nothing is kept.
2. `Cache::completed` gives a waiting request only the exact head. It retries, waits again and can then start a build of its own, so one request can cost the 12 s wait plus a whole build.
3. A reader that can use data some seconds old cannot say so.

## Decision sources

- Decided: keep the newest successful generation by event number, also when it is already behind. An exact-head hit still compares the whole head.
- Decided: a request keeps the first head it saw as `required` over all its retries. It accepts a finished generation with the whole required head, with a higher event number, or with the same number and hash and a `reader_start` after the request read `required`. `reader_start` is taken before the reader pins its database snapshot, and a generation keeps it. Deployment marks have no order of their own, so a mark pinned earlier is never taken. The file writer's retry loop follows the same rule.
- Decided: a new query argument `max_age`, whole seconds from 1 to 600. With it, a kept generation whose `reader_start` is at most that long ago is served at once, with no wait and no build. Any other value, or the argument twice, is HTTP 400 naming `max_age`. An older Keeper ignores the argument.
- Decided: without `max_age` the contract stays: a request that starts after a commit sees that commit.
- Decided: the feeder sends `max_age=60` where it only chooses or counts work: `feeder/sources.rs`, the ready-review count in `feeder/runtime.rs`, `related_ready` in `feeder/batch_admission.rs`. The reads after a claim, the rival read, the claim heartbeat and card admission stay strict. A stale choice is still refused by the Keeper at the claim.
- Decided: the graph builder stays the Python `snapshot_filter._full`. If `build_ms` of the live Keeper is still above 9000 after this change, a request without `max_age` can need two builds and pass 20 s. Then file the Rust port of the builder as its own item and leave this one open.

## State and ownership

- One cache per server process, as today. The only new state is `reader_start` on a generation and `required` on the running request.
- Head lineage and regression checks stay as they are.

## Call paths

- E1. `snapshot_cache.rs` `read` parses `max_age` in `views::selectors`, then `resolve` passes `required` and `max_age` to `Cache::admit` and `Cache::completed`.
- E2. The three feeder reads use one constant, `DISCOVERY_SNAPSHOT = "snapshot?fmt=json&max_age=60"` in `feeder/adapters.rs`.

## Reuse

- `Cache`, `Flight`, `Build`, `views::Selectors`, the `Request` record in `snapshot_cache/timing.rs` and the fixture in `tests/keeper_snapshot_cache`.
- Add `max_age` to `docs/contract/keeper-contract-v1.json` (query list), the routes document and `docs/keeper-snapshot-staleness.md`.

## Open points

- O1. Should a request without `max_age` also get a generation some seconds old? Options: (a) no, the contract stays; (b) yes, 30 s for every reader, which also bounds readers on other computers. Default (a).

## Tests

X1 to X3 are in the new `snapshot_cache/cache_tests.rs`, X4 and X6 in `tests/keeper_snapshot_cache`, X5, X7 and X8 in the tests of `feeder/batch_admission.rs`, `sources.rs` and `runtime.rs`. All fail today, except X6, which holds the contract that stands.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::snapshot_cache::cache::tests::a_generation_overtaken_by_a_commit_is_kept. Asserts B1's kept generation.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::snapshot_cache::cache::tests::a_waiter_accepts_a_newer_generation_and_never_an_older_one. Asserts B2's rule, with one event number: a generation with the older deployment mark is refused also when that builder pinned before the request's read and captured after it; one whose reader started after the read, with the newer mark, is taken.
- X3. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::snapshot_cache::cache::tests::max_age_is_counted_from_the_reader_start. Asserts B3's bound at 59 s and 61 s.
- X4. E1, changed. cargo target plangraph-cli::keeper_storage_schema::keeper_snapshot_cache::max_age_is_served_and_validated. Asserts B3's answer with no second build after a commit, and the 400 replies. Needs the PostgreSQL fixture.
- X5. E2, changed. cargo target plangraph-cli::feeder::batch_admission::tests::related_ready_reads_a_bounded_age_snapshot. Asserts B5's query.
- X6. E1, changed. cargo target plangraph-cli::keeper_storage_schema::keeper_snapshot_cache::a_request_without_max_age_sees_its_own_commit. Asserts B4's answer. Needs the PostgreSQL fixture.
- X7. E2, changed. cargo target plangraph-cli::feeder::sources::tests::the_runs_read_uses_a_bounded_age_snapshot. Asserts B5's query.
- X8. E2, changed. cargo target plangraph-cli::feeder::runtime::tests::the_ready_review_count_reads_a_bounded_age_snapshot. Asserts B5's query.

## Non-goals

- The time the Keeper holds its lock during named closes (the incident of 13:41 UTC). It shows in `hold_ms`.
- A change of the graph builder, the 12 s follower wait, the feeder's 20 s limit or the signed file format.

## Acceptance

Commands: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- snapshot_cache batch_admission feeder::sources feeder::runtime` and, with the fixture database, `plangraph host-sync --run-writer-test-postgres -- cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_storage_schema -- keeper_snapshot_cache`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A build that a commit overtakes is kept. | X1 |
| B2 | E1 | A waiting request is answered by the next finished build that is new enough. | X2 |
| B3 | E1 | A reader with max_age is answered at once within the bound. | X3 X4 |
| B4 | E1 | A reader without max_age still sees its own commit. | X6 |
| B5 | E2 | The feeder's choosing reads send max_age. | X5 X7 X8 |
| B6 | E1 | No live request passes 20 s and no feeder decision ends with curl_exit=28. | judged: needs one hour of the live Keeper / no line above the limit in either journal / `journalctl --user -u plangraph-keeper -u pg-feeder --since '1 hour ago'` filtered for `snapshot_serve_timing` and `curl_exit=28` |
