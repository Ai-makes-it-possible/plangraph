# LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 111e7da49ac204882d550f7a17ff295a324e851f8470063bc440a19ba8c1da99.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. b87e56e8275f7f6cf14db6fbeacdda72a4e6924aae57b45cc985237ba1a3f257
- tree SHA-256. fcc5169da38d7da2e679f4b81439b7dcf183020daf9ada6ba1d21ece1c09bbea
- evidence_after_deploy. No deployment required by the item.

## Objective

Bind each counted seat to an item before launch and require a delivered Keeper review before counting the seat.

## Decision sources

Use D-5809, D-6006, D-6346 and D-7078 as cited by the item. The authority is a valid explicit `item_key` or legacy `item`, otherwise an unambiguous qualified `Plan-Item` trailer on the resolved head. Conflicting explicit fields, malformed keys and ambiguous inference refuse. An explicitly scoped part can carry the set authorized by the existing part publication contract. Judge refusals retain role `review`.

## State and ownership

Save the resolved key with the launch, attempt and refusal. Missing keys found on legacy delivery produce a durable run-addressed alert with an idempotent delivery event. Store its retry state separately from proof of verdict delivery. Use a positive Keeper readback matched to item, exact head, family and run or supported review identity. A marker with skipped, terminal or ambiguous contents supplies no approval.

Sequence this item after REVIEW-LAUNCH-USES-RUST-SEAT-POOL and before LE-REVIEW-BRIEF-ITEM-CONTEXT-EMPTY-COUNTED-AS-MED. Rebase the reviewed scope onto the settled launch and run-module boundaries before dispatch. The new Keeper and spawner area fragments carry the documentation instead of expanding their parent pages. Keep the landing-train edit to a short replacement of its existing GO-gate paragraph, with no net added lines.

The production Keeper alert ingress is a blocking prerequisite for E2 and its integration check. The keyless run and pending alert remain durable if the ingress is unavailable. No implicit Keeper schema edits are included.

## Call paths

- E1. Validate once in Rust before spawning a counted review, including the shared adapter route and part dispatch. In `rust/pg-spawnd/src/spawn.rs` keep the existing refusal-record path. Explicit diagnostic and pre-Keeper native modes stay outside the counted GO path. Split the prepared-start and finish implementations out of `rust/pg-spawnd/src/runs.rs`, and move validation and its fixture tests together out of `rust/pg-spawnd/src/spawn.rs`. Preserve the existing public run entry points.

- E2. Expose `pg-spawnd deliver-review-verdict` through `rust/pg-spawnd/src/cli.rs::execute`. Its stdin envelope carries the run directory, saved record identity and existing Keeper transport configuration by reference. The command reloads and checks the persisted record, serializes with legacy outbox files, and owns the verdict, retry and alert effects. Replace the body of `src/plangraph/spawner/notify.py::_deliver_verdict` with deletions and one line invoking the Rust command. Use the existing json and subprocess imports. Keep the call in a gate-recognized form: `return subprocess.run(["plangraph", "deliver-review-verdict", os.fspath(directory), getattr(keeper, "url", ""), getattr(keeper, "token_file", "")], input=json.dumps(record, default=str), capture_output=True, text=True, check=True, timeout=30)`. The plangraph bridge in `rust/plangraph-cli/src/port_commands.rs` forwards the bounded request to the Rust outbox command. The Keeper authorization file reference travels in argv. Read PG_REVIEWER_TOKEN_DIR from the inherited environment in the delivery process for both a new verdict and replay of a saved payload. Preserve that variable across the plangraph forwarding step, including when it filters other environment entries. Use the Keeper authorization file for item lookup or authorized alerts, and the bound verdict's canonical reviewer-family file from that directory for verdict binding and submission. `tools/seat_backfill.py::dispatch_verdict` defines the existing reviewer filename convention, and `src/plangraph/spawner/notify.py:386` and `src/plangraph/spawner/notify.py:407` are the two legacy reads. Missing reviewer transport retains its bounded retry result and leaves delivery unacknowledged. Reopening a saved payload uses its original verified family. Keep both credential contents out of argv, logs and journals. Preserve ordinary success and deferral handling through the existing wrapper. A transport/start failure stays inside `src/plangraph/spawner/notify.py::deliver_verdict`'s existing exception boundary. The Rust command owns persisted retry, alert and acknowledgement state. In Rust, check the pre-Keeper native-writer exemption before the missing-key alert. For other legacy reviews, reconcile both undelivered keyless rows and old skipped journals with reason missing item key, even when the outer marker already exists. Use the independent Rust outbox retry sweep for the latter so the legacy marker cannot suppress the alert. Expose an explicit bounded Rust replay mode on the same verb, using `rust/pg-spawnd/src/health_report_rows.rs::read_rows` as its candidate input. At cutover, the operator runs replay on each affected run-state owner and waits for the delivery receipt. Ordinary health reporting stays read-only.

- E3. Enforce the positive Keeper readback at `rust/plangraph-cli/src/land/finish_close.rs::check_go`. The external Keeper command uses the grammar in `src/plangraph/keeper/store_runs.py::go_row_check`. Bind the readback to the same item, exact head, family and run or Keeper review identity before the GO result can authorize effects. A skipped, terminal-only or ambiguous marker supplies no positive evidence.

Keep moved launch logic within 400 lines by placing item binding and dispatch glue in the owned delivery module. Before cutting over, prove the one-line call preserves the existing wrapper's error handling and that replay uses the same journal lock as single-run delivery.

## Reuse

Keep the item-key grammar in `src/plangraph/spawner/item_key.py` as the compatibility oracle. Reuse immutable scope and authenticated family bindings from `docs/specs/PART-REVIEWS-POST-PER-ITEM-KEEPER-VERDICTS.md`. Preserve the saved-payload identity and retry semantics in `src/plangraph/spawner/notify.py` while moving the affected verdict path to Rust.

Use the two new docs-area fragments recognized by `rust/worker-core/src/writer_docs_map.rs` for shared page coverage. The delivery transport question governs which Keeper alert surface the operator authorizes. Keep the delivery verb and durable local retry contract fixed in either case.

## Tests

- X1. E1, changed. cargo target review_item_delivery::review_spawn_binds_item_before_start. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Cover missing and conflicting keys, head-trailer inference, legacy item, implement parity and a saved review-role judge refusal.

- X2. E2, changed. cargo target review_item_delivery::keyless_legacy_delivery_raises_one_alert. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Drive the deployed Python delivery entry through its Rust verb against a fixture Keeper sink. Check fresh keyless delivery, sweep of an old skipped keyless journal, restart and repeated delivery, and the intentional native-writer deferral. Require one run-named Keeper alert for each actual keyless run, no alert for the native-writer deferral and no approval in either case. Simulate a missing or failed Rust verb at the live wrapper and verify it leaves no terminal marker or false acknowledgement, keeps completion persisted and leaves the pending delivery replayable. Verify the admitted implementation diff contains one Python delegation and deletions only.

- X3. E3, changed. cargo target review_go_delivery::go_rejects_skipped_verdict_and_requires_keeper_readback. Asserts B3's observable outcome. File `rust/plangraph-cli/tests/review_go_delivery.rs` (new). Use text ACCEPT with skipped, terminal-only and ambiguous markers. Mutate item, head, family and run or review identity independently with every other field matching. Require rejection for each mismatch and each marker-only case. Accept the fully matching delivered review.

- X4. E2, changed. cargo target review_delivery_compat::forwarding_preserves_identity_and_failure_outcomes. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_delivery_compat.rs` (new). Run the actual Rust forwarding command with a private saved run and a loopback Keeper fixture. Cover writer alias attribution, unauthenticated or overlapping family rejection, absent or malformed binding, missing or superseded verified evidence, non-verdict and missing key, explicit rejection, and ambiguous POST acknowledgement. A failed launch or lock cannot spend a send attempt. A missing reviewer directory or missing family file cannot acknowledge or substitute the spawner credential. A valid family file authorizes both the fresh and saved-payload paths against the fake Keeper. Check retry accounting before a payload exists and retry then successful replay of a saved payload, followed by no further POST on repeated invocation.

- X5. E2, changed. cargo target review_delivery_compat::backfill_and_forward_share_outbox_across_processes. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_delivery_compat.rs` (new). Exercise the unchanged historical backfill CLI with a fixture snapshot and PR cache and the real forward command in separate processes. Use the same run directory, real journal and payload locks and loopback transport. Prove lock contention, then prove exactly one authenticated bound POST across backfill-first and forward-first executions, terminal marker handling and saved-payload replay. Keep the protocol retained by `tools/seat_backfill.py`.

- X6. E2, changed. cargo target review_delivery_compat::remaining_python_verdict_suites_pass_with_built_commands. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_delivery_compat.rs` (new). Run pytest over the remaining cases in `tests/test_spawner_runner_verdict.py`, `tests/test_seat_verdict_record.py`, `tests/test_seat_backfill_replay.py` and `tests/test_seat_backfill_round2.py`, plus `tests/test_spawnd_tools_fixture.py` and the three seat-CWD suites in the read set. Run the complete surviving files with no per-test exclusions. Use `rust/test_support/python.rs::command` and `rust/test_support/python.rs::use_cargo_binary` to put the current Cargo-built plangraph and pg-spawnd ahead of installed commands in the pytest subprocess PATH. Require both resolved artifacts and a successful, nonempty pytest run. Use the checkout's src and tools imports. The existing exact-tree staging at `.github/actions/fleet-helper/action.yml:97` supplies both commands in ordinary Python CI.

Port and delete these in-process cases after their matching Rust fixture coverage is present. Each cited span identifies the test or its starting definition on the pinned base. Retain shared helpers and every other Python case.

| Delete only these cases or parameterized groups | Replacement coverage |
| --- | --- |
| `tests/test_spawner_runner_verdict.py:19`, `tests/test_spawner_runner_verdict.py:79`, `tests/test_spawner_runner_verdict.py:124`, `tests/test_spawner_runner_verdict.py:145`, `tests/test_spawner_runner_verdict.py:175` and `tests/test_spawner_runner_verdict.py:188` | X2 and X4. Carry forward the alias matrix, rejection and crash intent, verified-head ordering, lock accounting and retry-budget assertions. |
| `tests/test_seat_verdict_record.py:64` and `tests/test_seat_verdict_record.py:101` | X4. Preserve fresh delivery, stored retry and replay, terminal skip and no-send assertions. |
| `tests/test_seat_backfill_round2.py:280` | X5. Replace the mocked nested forward call with an actual cross-process lock and one-post check. |

Keep the backfill-first marker test at `tests/test_seat_backfill_replay.py:147` unchanged. Its successful backfill sets the terminal marker through `tools/seat_backfill.py:181`, and the unchanged Python entry returns at `src/plangraph/spawner/notify.py:320` before starting any Rust process. X5 independently asserts the number of real transport calls.

## Non-goals

Keep implement admission and existing Python compatibility coverage. Keep source and test files within the repository file budget.

The only Python addition is the one-line delegation in notify.py. Delete the migrated Python body and only the superseded test functions identified under Tests, in the same implementation change as their Rust coverage. Record Python-Edit: port deliver-review-verdict and keep all remaining Python tests and fixtures verbatim.

## Open questions

- Q1. Which Keeper alert surface will the operator authorize for a keyless run? A. A verified existing run-scoped alert endpoint that accepts the spawner principal and an idempotency key independent of item identity. B. An operator-approved Rust Keeper ingress as a separate prerequisite. Default B because the current run event transport in `src/plangraph/spawner/notify.py::deliver` requires an item and the existing alert route is read-only. Before dispatch, record the authorized endpoint and scope in the card. It must accept a normalized missing-item code and run identity, deduplicate that pair, and expose a Keeper alert readback; no item or fake verdict is created.

- Q2. How should the external gate callers pick up the enforced Rust readback? A. Cut over to the maintained landing entry point. B. Port the gate itself as a separate prerequisite with operator-approved scope. Default A pending confirmation of the external callers.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A missing key refuses before child spawn and supported keys are persisted. | X1 |
| B2 | E2 | Legacy keyless delivery emits one run-addressed Keeper alert. | X2 X4 X5 X6 |
| B3 | E3 | Only matching Keeper review evidence satisfies the GO check. | X3 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_item_delivery.rs`, `rust/pg-spawnd/src/runs_prepared.rs`, `rust/pg-spawnd/src/runs_finish.rs`, `rust/pg-spawnd/src/spawn_validation.rs`, `rust/pg-spawnd/src/spawn_validation_tests.rs`, `rust/pg-spawnd/tests/review_item_delivery.rs`, `rust/plangraph-cli/tests/review_go_delivery.rs` and `rust/pg-spawnd/tests/review_delivery_compat.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
