# NATIVE-REVIEW-PLACEMENT-REMOTE-SWITCH

plan_source: Keeper digest for plangraph:NATIVE-REVIEW-PLACEMENT-REMOTE-SWITCH, D-6854, reviewed spec d01b3ed59.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: f490c57cafaa5b62b19c5595e4a26922959558f629d2b934253ee92800f5b8cb
tree SHA-256: 2ac0b31e03456c5c3177c4f4a12bb7d69f5ad98d15a491443c063e3e900301cb
evidence_after_deploy: After separately authorized rollout, retain the placement and exact-head receipts for an ordinary transfer and an owner-bound conflict.

## Objective

Place native writer reviews before leg preflight and verify that the reviewer process runs in the detached checkout at the exact reviewed head.

## Decision sources

- `plangraph:HOSTS-REGISTRY-OVERFLOW-FIX` is the keeper prerequisite. Both B154 fix commits `04e3fa35` and `e978bd3f` are ancestors of the pinned base. Keep their exact-diff checkout and transport checks. D-6854 records the follow-up split in the plan-data `router/docs/decisions-log.md` row for that ID. The B154 stop is incident history. Current fix-round and landing procedures come from router rule 3.100(4) and D-7266.
- A valid native repository-review card uses the same workspace/run identity recognized by `src/plangraph/spawner/item_key.py::native_writer_review`. The writer record supplies the owner and exact head. Current or rebased at that exact head permits placement by the normal switch. A conflict or missing/mismatched basis keeps the owner pin. `rust/pg-spawnd/src/native_writer_review.rs:472–487` already implements that pin for both preflight and ordinary launch. If a legacy writer record lacks a usable owner, refuse a conflict or unproved basis rather than dropping the pin. Keep `src/plangraph/spawner/base_fresh.py::_native_review_base` as the proof authority.
- D-7207 freezes Python. Move the native writer's preflight ordering and response assembly to Rust without editing the Python adapter. Reuse the existing admission and leg planner as input authorities while those adapters remain installed. Router rule 3.65 keeps production admission on the existing spawner door.

## State and ownership

Preflight is advisory. It borrows the same card, state, family exclusions and owner pin as the subsequent spawn. It starts no reviewer, creates no checkout, sends no bundle and makes no booking. A selected receiver owns actual leg eligibility after spawn rechecks placement and safety. A conflict proof stays on the writer owner. Preserve the base/head and late-review bindings, admission mismatch handling and override auditing from `rust/pg-spawnd/src/native_writer_review.rs:395–435,447–465,489–498,542–570`. Record preview refusal using the existing CLI error contract without creating a live run.

## Call paths

- **E1. Preview.** Replace the native `Host::review_preflight` placement step with `plangraph repository-review-preview` (`rust/pg-spawnd/src/native_writer_review_route.rs:17–48`). The base Python adapter routes first and previews overflow only after an empty local plan (`src/plangraph/spawner/cli.py:440–456`). The new command takes the original card, state, exclusions and optional reviewed-run selector as bounded JSON on stdin. The command uses the existing embedded adapter pattern (`rust/plangraph-cli/src/apply_batch_dry_run/policy.rs::validate_in`), with the trusted installed spawner package and no evaluated Python source. Pass the existing trusted interpreter context and owner environment from the writer's review command across the handoff. The existing explicitly configured review command remains a controlled fixture/compatibility front. Pass only a local route request to that front after placement chooses local. For production default use the same adapter API and the benchmark defaults in `src/plangraph/spawner/bench_entry.py::benchmark_options`.
- In the Rust preview handler pass the original card to `SeatSpawnMixin::admit_spawn` with `dry_run=true` before invoking `SpawnService::route` for a native workspace card. A remote choice returns an empty `legs` array, a null first leg and the existing `placement.overflow_remote` marker. Skip origin leg lookup. A local choice takes the existing route and per-leg causes, including its empty review plan. Ordinary adapter diagnostic invocations keep their route path, including non-native, non-JSON, seat-admission metadata and catalog scores. Placement errors and malformed plans propagate through the existing retry/error contract. Scope this preview command to the native writer preflight so an empty remote marker cannot be misread as the leg plan of a local MCP spawn.
- **E2. Execute.** Actual ordinary `spawn --seats` still runs fresh workspace admission before planning on the placed worker (`src/plangraph/spawner/cli.py:505–535`, `seat_spawn.py:248–310,620–657`). Leave the remote switch, allowlist and exact bundle verification in the common path. A local owner pin bounds both the preview and actual launch, including a missing or mismatched saved basis. Keep audited explicit leg handling and the current split-part dispatcher (`native_writer_review.rs:489–529,542–570`). Neither preflight nor fixture output authenticates a live review verdict.
- **E3. Documentation.** Add the item's fragment under `docs/spawner/` and link it from the repository-review section in `docs/SPAWNER.md`. Give the Rust preview capability a registry entry and map the new Rust paths through `docs-map.d/`, whose canonical fragment filenames come from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Record the behavior change in the item changelog.

## Reuse

Reuse `SeatSpawnMixin::admit_spawn` and `seat_spawn.admit` with dry-run placement, `overflow.decide`, `SpawnService::route`, and the existing bundle and checkout helpers in `src/plangraph/spawner/prompt_input.py::checkout_review`. The Rust route consumer already accepts an empty array paired with the remote marker. Preserve the caller-visible shape. Receiver checkout creation and release are exercised in `tests/test_spawner_review_tools_inline_launch_boundary.py::test_worker_review_releases_exact_checkout_and_build_target`. That Python fixture patches the runner, so use it as compatibility coverage for cleanup and refusal.

## Tests

- **T1.** Add `native_review_places_before_origin_route` to the Rust preview command integration target. Drive the native Rust preflight command with the real embedded adapter using a temporary registry. Observe zero origin leg reads even when the origin's planner is configured to refuse. Require empty legs and a selected receiver, with no transfer, checkout or booking during preview. Re-run with the switch off and with a true local choice, exercising local leg reads and per-leg deferral. A corrupt response or refusal still follows the normal failure contract. Include opt-in diagnostic and unrelated route controls.
- **T2.** Extend `native_writer_reviews_and_publishes_when_main_moves` through its real `Host::review` path (`rust/pg-spawnd/src/native_writer_moving_main_tests.rs:196`). Use a ready remote lacking the owner conflict proof. Assert both probe and execution honor the owner for conflict, missing or mismatched basis, and that attempted transfer fails the fixture. Add positive remote placement for an exact current/rebased basis and preserve the existing moving-main cases.
- **T3.** Keep the exact-bundle, unchanged receiver repository and switch-off cases in `repository_review_overflow_launches_at_the_unpublished_head` (`rust/pg-spawnd/src/native_writer_placement_tests.rs:64`). Add `native_remote_reviewer_process_uses_exact_checkout` in Rust. Configure an offline harness fixture that is a spawned Rust process through the production receiver's actual runner, using the provided cwd and environment. Its receipt records process cwd, exact Git HEAD, remote list and the unpublished file. Verify the child observed the disposable checkout and was reaped before cleanup. Drive a wrong-cwd negative control with the same target repository and fixture: the process sees the mismatch and refuses, and no verdict counts. Preserve the existing Python tests verbatim. Their parameter list already exceeds the older nine-case expectation.
- **T4.** Keep `native_writer_pushed_base_handshake_review_resume_and_record` (`rust/pg-spawnd/tests/native_writer.rs:170`) as an independent Rust compatibility test. Its fake CLI receipt checks the protocol. T3 supplies process execution evidence.

## Non-goals

Changing host-selection policy, moving private owner proof, changing witness rules, or enabling live remote placement is outside scope. Serialize the existing moving-main fixture with `LE-PG-SPAWND-TESTS-FAIL-ON-THE-WORKSTATION-IN-FULL-FAST-CHECK-RUNS` if those writers hold the shared paths. Rebase and verify the affected tests before integration.

## Acceptance

Run the Rust command integration target and the three named existing Rust tests from the card using a Linux fixture with Git and the installed adapter interpreter. Each exact regression must execute unignored. Positive remote placement bypasses origin routing, switch-off stays local, and owner-only conflicts never enter transfer. The process receipt proves the receiver launched at the exact disposable checkout. Preserve the full existing Python checkout suite. Current repository review and merge-queue policy replaces the imported document's bespoke seat gate.

## Review r1 dispositions

- R1-H1 accepted. E3 and the write set name the mapped spawner fragment and item changelog.
- R1-L1 accepted. The Rust route consumer is in the read set, and E1 keeps its existing remote decision.
