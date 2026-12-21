# LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections b9210ec6b2f8e11c21b384756fd09b13148e8222a032c4dd6d4fe06ec528ea04.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. c2492d7445f0288487503fbc936810e1e9531b489702ee584d4bb16ee4ff6380
- tree SHA-256. 8b2f3f02e7738bd3730c201ea2d607bb81a87785530ff3982e41062a36d92d78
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

- E2. Expose `pg-spawnd deliver-review-verdict` through `rust/pg-spawnd/src/cli.rs::execute`. Its stdin envelope carries the run directory, saved record identity and existing Keeper transport configuration by reference. The command reloads and checks the persisted record, serializes with legacy outbox files, and owns the verdict, retry and alert effects. Replace the body of `src/plangraph/spawner/notify.py::_deliver_verdict` with deletions and one line invoking the Rust command. Use the existing json and subprocess imports. Keep the call in a gate-recognized form: `return subprocess.run(["plangraph", "deliver-review-verdict", os.fspath(directory), getattr(keeper, "url", ""), getattr(keeper, "token_file", "")], input=json.dumps(record, default=str), capture_output=True, text=True, check=True, timeout=30)`. The plangraph bridge in `rust/plangraph-cli/src/port_commands.rs` forwards the bounded request to the Rust outbox command. Only the reference to the authorization file travels in argv. Its contents stay in the delivery process. Preserve ordinary success and deferral handling through the existing wrapper. A transport/start failure stays inside `src/plangraph/spawner/notify.py::deliver_verdict`'s existing exception boundary. The Rust command owns persisted retry, alert and acknowledgement state. In Rust, check the pre-Keeper native-writer exemption before the missing-key alert. For other legacy reviews, reconcile both undelivered keyless rows and old skipped journals with reason missing item key, even when the outer marker already exists. Use the independent Rust outbox retry sweep for the latter so the legacy marker cannot suppress the alert. Expose an explicit bounded Rust replay mode on the same verb, using `rust/pg-spawnd/src/health_report_rows.rs::read_rows` as its candidate input. At cutover, the operator runs replay on each affected run-state owner and waits for the delivery receipt. Ordinary health reporting stays read-only.

- E3. Enforce the positive Keeper readback at `rust/plangraph-cli/src/land/finish_close.rs::check_go`. The external Keeper command uses the grammar in `src/plangraph/keeper/store_runs.py::go_row_check`. Bind the readback to the same item, exact head, family and run or Keeper review identity before the GO result can authorize effects. A skipped, terminal-only or ambiguous marker supplies no positive evidence.

Keep moved launch logic within 400 lines by placing item binding and dispatch glue in the owned delivery module. Before cutting over, prove the one-line call preserves the existing wrapper's error handling and that replay uses the same journal lock as single-run delivery.

## Reuse

Keep the item-key grammar in `src/plangraph/spawner/item_key.py` as the compatibility oracle. Reuse immutable scope and authenticated family bindings from `docs/specs/PART-REVIEWS-POST-PER-ITEM-KEEPER-VERDICTS.md`. Preserve the saved-payload identity and retry semantics in `src/plangraph/spawner/notify.py` while moving the affected verdict path to Rust.

Use the two new docs-area fragments recognized by `rust/worker-core/src/writer_docs_map.rs` for shared page coverage. The delivery transport question governs which Keeper alert surface the operator authorizes. Keep the delivery verb and durable local retry contract fixed in either case.

## Tests

- X1. E1, changed. cargo target review_item_delivery::review_spawn_binds_item_before_start. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Cover missing and conflicting keys, head-trailer inference, legacy item, implement parity and a saved review-role judge refusal.

- X2. E2, changed. cargo target review_item_delivery::keyless_legacy_delivery_raises_one_alert. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Drive the deployed Python delivery entry through its Rust verb against a fixture Keeper sink. Check fresh keyless delivery, sweep of an old skipped keyless journal, restart and repeated delivery, and the intentional native-writer deferral. Require one run-named Keeper alert for each actual keyless run, no alert for the native-writer deferral and no approval in either case. Simulate a missing or failed Rust verb at the live wrapper and verify it leaves no terminal marker or false acknowledgement, keeps completion persisted and leaves the pending delivery replayable. Verify the admitted implementation diff contains one Python delegation and deletions only.

- X3. E3, changed. cargo target review_go_delivery::go_rejects_skipped_verdict_and_requires_keeper_readback. Asserts B3's observable outcome. File `rust/plangraph-cli/tests/review_go_delivery.rs` (new). Use text ACCEPT with skipped, terminal-only and ambiguous markers. Mutate item, head, family and run or review identity independently with every other field matching. Require rejection for each mismatch and each marker-only case. Accept the fully matching delivered review.

## Non-goals

Keep implement admission and existing Python compatibility coverage. Keep source and test files within the repository file budget.

The only Python source change authorized by this card is deletion of the migrated delivery body and its one-line call into the literal plangraph command. Record Python-Edit: port deliver-review-verdict for the existing committed-range port guard. Preserve the existing Python compatibility suites verbatim.

## Open questions

- Q1. Which Keeper alert surface will the operator authorize for a keyless run? A. A verified existing run-scoped alert endpoint that accepts the spawner principal and an idempotency key independent of item identity. B. An operator-approved Rust Keeper ingress as a separate prerequisite. Default B because the current run event transport in `src/plangraph/spawner/notify.py::deliver` requires an item and the existing alert route is read-only. Before dispatch, record the authorized endpoint and scope in the card. It must accept a normalized missing-item code and run identity, deduplicate that pair, and expose a Keeper alert readback; no item or fake verdict is created.

- Q2. How should the external gate callers pick up the enforced Rust readback? A. Cut over to the maintained landing entry point. B. Port the gate itself as a separate prerequisite with operator-approved scope. Default A pending confirmation of the external callers.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A missing key refuses before child spawn and supported keys are persisted. | X1 |
| B2 | E2 | Legacy keyless delivery emits one run-addressed Keeper alert. | X2 |
| B3 | E3 | Only matching Keeper review evidence satisfies the GO check. | X3 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_item_delivery.rs`, `rust/pg-spawnd/src/runs_prepared.rs`, `rust/pg-spawnd/src/runs_finish.rs`, `rust/pg-spawnd/src/spawn_validation.rs`, `rust/pg-spawnd/src/spawn_validation_tests.rs`, `rust/pg-spawnd/tests/review_item_delivery.rs`, `rust/plangraph-cli/tests/review_go_delivery.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
