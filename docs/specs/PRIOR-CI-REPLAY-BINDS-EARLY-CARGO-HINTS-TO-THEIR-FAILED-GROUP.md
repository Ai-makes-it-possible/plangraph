# PRIOR-CI-REPLAY-BINDS-EARLY-CARGO-HINTS-TO-THEIR-FAILED-GROUP

- plan_source. Keeper plangraph:PRIOR-CI-REPLAY-BINDS-EARLY-CARGO-HINTS-TO-THEIR-FAILED-GROUP, priority 8, high review. SHA-256 c712d5b280e69f45df8607ffee7b74fb744ec89539ed060bda7190fa78e1b9e2 of Objective through Open questions.
- base commit. fa9d92c36b4fb7ffc500447476d9ee47dfdb637a
- card SHA-256. 0a721845acd00725143293049f148ef8b8b4c1d33e19f7e787e3ca34917269cf
- tree SHA-256. b418544a88ca300583789b70fab44d9142b337c2e720d3cf16e24773eb83b2ff
- evidence_after_deploy. Retain the corrected tool revision, candidate heads, normal replay output and separate hosted service results for the four deliveries.

## Objective

Replay the exact failed Rust cases when Cargo prints the rerun hint before the failure summary. An open job with incomplete or conflicting evidence must prevent execution of the entire selection. Keep the existing late-hint behavior and verify the replay result on the candidate head.

## Scope after the replan of 2027-01-02

This section replaces every narrower or broader rule below where they differ. The general log reader (`replay.rs::named`) is kept as it is on main and is asked first with the whole log; whatever it names is the result. Only when it names nothing, `replay/early_hint.rs::bind` is asked, and it names selectors only for one shape: one program with its `Running` line (its target fits the hint, a `--bin` is compared with the executable's name), one plain hint before the result, its own failed cases, one `test result: FAILED` line after the last case with the same count, and Cargo's list of failed targets, where present, naming exactly that target. Passing programs before it are ignored. A compile error, a killed program, a nextest run, a second failed program or any other doubt names nothing, so the refusal of main stays. Failed-step binding and captured child lines in the general reader are faults of main, not of this item. X1 to X4 read the six recorded logs of the table and the two recorded service failures, kept under `prior_ci/fixtures`.

## Decision sources

The Keeper item above gates `plangraph:FULL-CI-ONLY-AFTER-EVERY-EARLIER-RED-PASSES-ON-THE-HEAD`. The original claim was refused because reference draft #1449 carries its trailer. Leave that draft unchanged pending #1539. This item owns the parser correction only. The admission contract is in `docs/landing-train.md:330-363`. The implementation shipped through #1483 and #1714.

The six failure logs below each name `tests/executable_fixtures.rs` with 17 passes and one failure. In each docs job the rerun hint precedes the failed case and summary. In Linux it follows the summary. Preserve each order independently. Verify failed-step metadata from the actual attempt, including #1866.

| PR | Failed SHA | Run / attempt | Docs job | Linux job | Aggregate gate |
| --- | --- | --- | --- | --- | --- |
| #1866 | fab850c06e4472e082badd4cb2b04ac3220f9729 | 52740343833 / 2 | 163240510250 | 163240510373 | 163272506387 |
| #1877 | 5119b67bbdd486dccfa9990a0f8ad515d73cc43f | 52707659686 / 1 | 163124946076 | 163124946077 | 163160025151 |
| #1882 | eb4b74fd90c2259cc13500e714eb7d2ca91043d8 | 52708512421 / 2 | 163170388548 | 163170388815 | 163185390237 |

### Reproduction data

Each row above has the following three failed steps. Each job has one unpassed step, with conclusion `failure`. For the fake forge, populate the full run, attempt, failed head, ID, job name, step number, name and conclusion. Represent the other completed steps as successful controls. Do not infer the failed step from the job name.

| Job column | Job name | Step | Step name |
| --- | --- | --- | --- |
| Docs | Changelog fragment and docs | 7 | `Run if [ -n "$DOCS_ONLY_BASE" ]; then` |
| Linux | Rust workspace on Linux: fmt, clippy, tests | 18 | Affected Rust tests |
| Aggregate gate | ci-gate | 6 | Gate |

The following excerpts retain the ordered runner records for X1. Build six independent strings, excluding headings. Preserve the timestamps, target stem, hint and summary. For X2 wrap these lines with the matching job and step prefixes in the pinned failed-step response. The corresponding full-log control contains only timestamps.

Job 163240510250, step 7

```text
2026-12-30T11:57:41.6636063Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T11:57:41.6637191Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T11:57:41.6657705Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T11:57:41.6665054Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s
```

Job 163240510373, step 18

```text
2026-12-30T12:40:29.0033302Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T12:40:29.3997665Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T12:40:29.4002710Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.40s
2026-12-30T12:40:29.4003535Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
```

Job 163124946076, step 7

```text
2026-12-30T08:39:40.1102717Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T08:39:40.1104209Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T08:39:40.1118007Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T08:39:40.1122508Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s
```

Job 163124946077, step 18

```text
2026-12-30T08:59:22.0698301Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T08:59:22.3759234Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T08:59:22.3761376Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s
2026-12-30T08:59:22.3762170Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
```

Job 163170388548, step 7

```text
2026-12-30T09:47:58.1844165Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T09:47:58.1845072Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T09:47:58.1851473Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T09:47:58.1854595Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.37s
```

Job 163170388815, step 18

```text
2026-12-30T09:59:47.9777329Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T09:59:48.4545927Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T09:59:48.4551929Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s
2026-12-30T09:59:48.4552967Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
```

## State and ownership

Keep state local to one job, failed step and target invocation. In `rust/plangraph-cli/src/fast_check_red.rs:17-38`, the failed summary completes a group. In `rust/plangraph-cli/src/land/prior_ci/replay.rs:42-87`, a hint consumes a group only if it exists already. An early hint disappears. Pair the two records in either order before binding names. Keep the failed job IDs in the existing receipt even when the runner deduplicates selectors. Only `rust/plangraph-cli/src/land/prior_ci.rs::record_with` may publish after a successful replay and a second matching history read. Keep receipt format, branch, candidate SHA, failed SHA, run, attempt and job identity unchanged.

## Call paths

- E1. In `rust/plangraph-cli/src/land/prior_ci/replay.rs::named`, distinguish complete selection, absence of named tests and invalid evidence. Preserve job and step boundaries before `log_line` strips prefixes. Keep ANSI and timestamp handling and the existing full-log to failed-step fallback. Scope libtest observations to the failed step. Require one matching Running target for an early hint. Compare package, target kind and binary where supplied, including the executable stem before its build hash. A bare source filename alone cannot resolve conflicting package identities. Preserve the proven late-hint format without a Running line in `replay_tests.rs::affected_worker_replays_every_failed_case_from_one_target`.

  Collect distinct failed case names and verify the completed group's failure count. Match exactly one rerun hint to that group. A final list of failed targets corroborates identity and cannot substitute for a hint. Preserve multiple cases in a group and multiple fully paired invocations. Close the scope at a step, invocation or binary boundary and at EOF. Reject unresolved state, duplicate hints or groups, mismatched targets or counts, nested ambiguity and invalid selectors, even alongside valid results. Never use a later hint to consume an unrelated earlier group. Keep ordinary nextest and pytest output working. Child diagnostics inside a nextest failure cannot independently prove another test ran.
- E2. In `rust/plangraph-cli/src/land/prior_ci/replay.rs::run_with`, validate every job before invoking either platform runner. Invalid evidence returns an error naming the run and job. Only genuine absence may enter the existing pinned Windows build-step fallback. Keep `one_failed_step`, dependency-only Gate handling and Windows routing. Preserve the separate platform sets. In `execute` and `reported`, require a successful command and an actual nextest PASS record for the exact binary and case. A skip, ignored case, missing output, different selector, substring containing PASS or zero matches cannot count.

### Attribution and completeness

For E1, bind each log to the pinned run, attempt, job and unique failed step. If a full log lacks reliable step boundaries, even when it contains timestamps, use `rust/plangraph-cli/src/ci_watch/github.rs:267` to fetch that attempt's failed-step output. Require matching job and step prefixes before normalization or equivalent unambiguous step attribution. Reject missing, empty, truncated, mixed or unscoped evidence after fallback. A legitimate Windows build step with complete attribution but no named tests retains its pinned workflow lookup. A retrieval error cannot trigger that fallback.

Separate the runner's records from captured stdout, child invocations, panic text and repeated summaries before invoking either name collector. Preserve indentation and runner framing until that distinction is made. Treat an unambiguous final nextest summary repeating its own case as corroboration. Never promote a child line to an independent selector or use one to satisfy a parent's count. Reject uncertain boundaries. When Cargo lists failed targets, require its declared count, distinct entries and all completed pairs to agree exactly within the same invocation. Reject duplicate, missing, surplus and cross-invocation entries.

For E2, a dependent `ci-gate` may follow the other failed jobs only when `Gate` is the sole unpassed step. Require complete step metadata and `one_failed_step` before skipping it. Reject missing rows, gaps, cancellation or another unresolved step. Keep all other gate and history rules intact.

## Reuse

Reuse `rust/plangraph-cli/src/fast_check_red.rs::RustFailures::observe` and `cargo_target` within each scope. Preserve `rust/plangraph-cli/src/ci_watch/logs.rs::named_failures` and validate with `rust/plangraph-cli/src/ci_watch/train_reds.rs::rust_case`. Validate the complete hint before calling `cargo_target`. Require exactly one package and one target choice, with values for each argument that takes one. Reject unknown flags, repeated arguments, missing values, conflicting kinds, extra words or a selector that fails `rust_case`. The decoder alone discards these distinctions. Keep log text out of shell commands. Use the existing fake forge in `rust/plangraph-cli/src/land/prior_ci_tests.rs::History` and the recording runner pattern in `rust/plangraph-cli/src/land/prior_ci/coverage_tests.rs::a_red_the_replay_cannot_run_blocks_and_says_why`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::land::prior_ci::replay::tests::cargo_hints_bind_only_inside_one_target. Asserts B1's observable result. In `replay_tests.rs::cargo_hints_bind_only_inside_one_target`, drive `named` with six timestamped fixtures from the table. Preserve each job's order and its Running, case, summary and hint lines. Assert exactly `pg-worker-core::executable_fixtures executable_fixtures_use_the_shared_writer` for each. Show the early cases failing on the base, keep late cases as positive controls, then pass all six. Retain the existing two-case timeout test. Vary ANSI, failed-step prefixes and a hint between case and summary.
- X2. E2, changed. cargo target plangraph-cli::land::prior_ci::tests::paired_job_replay_keeps_both_jobs. Asserts B2's observable result. In `prior_ci_tests.rs::paired_job_replay_keeps_both_jobs`, drive `record_with` through `run_with`. Extend the fake's attempt metadata to override the fixed head and previous conclusion in `prior_ci_tests.rs::History`. Use the actual attempt, SHA and steps above. For each pair require a failing base regression and then one Linux invocation containing one selector. Retain all three IDs, including Gate, in the receipt. Leave outstanding history in the branch-mismatch control so that receipt verification actually runs. Assert one distinct selector execution per platform, including a separate Windows fixture. Preserve the cancelled first attempt of #1882 and existing interrupted-rerun coverage. Repeat with changed history, head or branch and verify stale evidence cannot be used.
- X3. E2, changed. cargo target plangraph-cli::land::prior_ci::tests::incomplete_replay_runs_nothing. Asserts B3's observable result. In `prior_ci_tests.rs::incomplete_replay_runs_nothing`, combine a good pair with unmatched, truncated, conflicting, duplicate, interleaved, wrong-binary and cross-step samples. Include a second failed or interrupted step, independent gate failure and ambiguous Windows case. Assert error, zero runner calls and no receipt. In `replay_tests.rs::only_a_reported_pass_proves_a_named_test`, extend exact result checks with non-PASS and wrong-target controls. Exercise the actual `execute` status and output handling with a private injected capture function that returns controlled process output. Keep production capture unchanged. Under `record_with`, test exit zero with no PASS, ignored, child-only or wrong-binary PASS and nonzero with the correct PASS. None may publish. Include exact success as a control. Also cover Gate plus a cancelled or absent step, malformed hint flags, inconsistent final lists, ambiguous child summaries and failed log retrieval.
- X4. E2, changed. cargo target plangraph-cli::land::prior_ci::tests::service_replay_requires_both_target_identities. Asserts B4's observable result. In `prior_ci_tests.rs::service_replay_requires_both_target_identities`, reproduce #1868 run 52703056411 attempt 1 job 163110395835 and gate 163138613239. The failed SHA was `7e98f806dccc2e939a144f2a159bbd442a64c69c`, Linux step 18 above. Both cases were in `rust/plangraph-cli/tests/keeper_pg_send_timeout.rs:147,263` at that SHA. Keep two failed names, repeated child failures, the two one-case child summaries, the two-case parent summary and late hint. Also reproduce run 52733677666 attempt 2 job 163219548779 and gate 163251800688 with the nested nextest service failure. That failed SHA was `fd95ca62b4ea3fb13e0af336fd41c1880de8bf46`, job `Build PostgreSQL integration fixtures`, step 17 `Keeper integration fixture on PostgreSQL`. Both gate jobs have the single failed Gate step 6. At this revision and the reported repair `3a8620a6ce357c915bbcc7a1fe4b0d2ac06f26af`, the DSN test stays in `keeper_pg_send_timeout.rs` and the socket implementation is in `tests/keeper_snapshot_cache/pg_send_timeout.rs` under the storage schema binary. X4 is historical parsing and refusal coverage at the pinned base. Neither delivery test is available there. Require separate proof of `every_keeper_postgres_connector_preserves_dsn_override` in `plangraph-cli::keeper_pg_send_timeout` and `connected_keeper_sockets_have_the_kernel_send_timeout` now in `plangraph-cli::keeper_storage_schema`. An old target, renamed test or repeated child line cannot prove the other case. Reject ambiguous parentage or missing coverage before execution. Retain the live PostgreSQL check on GitHub. Never synthesize a receipt for the moved case.

Run the card command on a build host. Require all four named tests to appear in the results. Record per-test results before and after the change, including the exact test count, and retain strict Clippy output. The focused Cargo test filter is `-p plangraph-cli --lib land::prior_ci`.

## Non-goals

Leave history selection, full-green clearance, aggregation, receipt storage, hooks, workflow files, other branches and service configuration unchanged. Limit Rust edits to `replay.rs`, the new `early_hint.rs` and the tests named in the card. Update the existing replay paragraph and add one changelog fragment. Keep the four deliveries separate. A refusal for #1868 must leave the single-case parser regression independently testable.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All six inputs select the same exact case. Existing multi-case and late-hint behavior survives. | X1 |
| B2 | E2 | Both jobs remain recorded, unique checks run once per platform, and history and head still bind the receipt. | X2 |
| B3 | E2 | Invalid input runs nothing. Unproven execution produces no receipt. | X3 |
| B4 | E2 | Separate service and original target evidence is required. Incomplete proof refuses. | X4 |

Require independent review, strict Clippy, green CI and merge. With the corrected tool, each delivery owner runs `plangraph land-train replay-prior-ci --repo . --branch BRANCH --head SHA` on the verified repair branch and exact current head before publication. Record run, attempt, failed job IDs, platform, exact selector and result. Require successful normal replay for the three unambiguous cases. Keep #1868 blocked until both identities and complete service coverage are proven through the existing admission rules. A new head requires new evidence.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None. The implementer must hold the new item's own claim before editing. The existing claim refusal on the parent and the reference draft remain separate.
