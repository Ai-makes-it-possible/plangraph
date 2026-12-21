# WALL-CLOCK-ASSERTIONS-CONVERT-TO-INJECTED-CLOCK

plan_source: Supplied WALL-CLOCK-ASSERTIONS-CONVERT-TO-INJECTED-CLOCK digest, D-7292, D-7304 and the skipped-writer incident. D-7207 controls the Rust migration.
base commit: 00bd13543
card SHA-256: 91ce121f35d340d327ec496ee4803a04ffa81d007e80a94bc8eb8ca5698f6362
tree SHA-256: 3fc7e1146a64f0db8c4f1a2fa7415a73706cf85065ef73350866099746131737
evidence_after_deploy: No deploy needed for the guard and test changes. Retain a 22-row retirement manifest and ordinary CI evidence from the guard's cutover, including failure on an injected bound violation.

## Objective

Replace the 22 legacy short wall-clock assertions with deterministic timing or work-count assertions and finish with an empty guard allowlist.

## Decision sources

The prior Python guard is the authoritative inventory at tests/test_spawner_base_fresh.py::test_no_sub_five_second_wall_clock_assertions. Preserve its expression and comparator semantics and also cover newly written Rust test timing assertions through the owning language policy as approved. The two redaction assertions have no meaningful wall time to inject: count input inspected or charged work in the actual scanner, including repeated suffix work, and require a documented linear bound at multiple lengths. A count of public API invocations is insufficient. For actual deadlines, use explicit fake monotonic time and advance beyond the original bound. Use separately scheduled port items for legacy features that still have only a Python production entry point. The incident names two redaction gaps and the pinned base still lists all 22, so inventory all 22 before cutting over.

## State and ownership

Use the numbered source inventory below for parity review. Each checked-off conversion requires a Rust regression driving the active production entry point and evidence of the intended failure when its clock or work limit is broken. Carry the legacy guard until the last assertion and its Python inventory are retired under an approved deletion-only cutover with a live Rust guard. Until then the Rust guard snapshot verifies the current inventory in migration mode and fails if the observed and declared identities differ. At final cutover switch to strict zero mode. Scope the scanner to tracked tests and fail closed on unreadable input. D-7207 forbids editing assertions in place.

## Call paths

E1 is the Rust policy command and the existing Python guard's scan surface at migration time. E2 has two production doors. For L20 extend the worker-core scanner called by rust/worker-core/src/redact.rs::redact and redact_source and reproduce the three legacy modes from src/plangraph/spawner/env_redact.py.

For L1 port the hook masking contract at tools/hooks/redact_common.py:131. Put the Rust hook adapter in rust/pg-hook/src/hook_mask.rs behind the existing pg-hook binary in rust/pg-hook/src/main.rs. Share worker-core primitives where their output agrees. Preserve caller-provided replacement, empty and nontext behavior, and remaining hook masking rules. Drive the Rust command in X2.

Legacy consumers in tools/hooks/fleet_report.py:149, tools/hooks/pre-push:350 and tools/autoos_refs_core.py:41–51 enter through a separately approved caller migration. Keep L1 in the inventory until those production paths consume the Rust door with parity. The twenty other behavior ports must name their Rust owners and caller cutovers before the parent is writer-ready. Every L row is source inventory, and X rows are tests for the Rust guard and masking this patch covers.

| Source row | Existing assertion | Replacement requirement |
| --- | --- | --- |
| L1 | `tests/hooks/test_redact_common.py::test_scans_stay_linear_on_hostile_lines` | Count work on hostile input families at multiple sizes and preserve output parity. |
| L2 | `tests/test_devstack_sh.py::test_dying_start_dev_child_fails_fast` | Advance the injected startup monitor past its scheduled child-exit observation. |
| L3 | `tests/test_e2e_teardown_reap.py::test_term_ignorer` | Advance a fake grace timer after TERM and verify KILL ordering and final reap. |
| L4 | `tests/test_fleet_msg.py::test_prober_answers_unreachable_peers_within_budget` | Exhaust the shared probe budget across multiple unreachable peers. |
| L5 | `tests/test_jev_attempt_thread.py::test_hanging_jev_does_not_delay_production_decisions` | Advance background evaluation past the production decision and verify the decision publishes. |
| L6 | `tests/test_jev_client.py::test_timeout_is_recorded_and_bounded` | Advance the request clock past its deadline and assert the timeout record. |
| L7 | `tests/test_keeper_bus_fatal.py::test_fatal_before_on_fatal_wiring_exits_75` | Drive startup failure before handler registration and assert exit 75. |
| L8 | `tests/test_keeper_ready_scale.py::test_cold_read_builds_in_the_request_expired_read_serves_the_old_index` | Cross the freshness threshold through the cold and expired index paths. |
| L9 | `tests/test_keeper_review_jev_shadow.py::test_a_failing_jev_never_changes_the_verdict_result` | Inject observer error and timeout using a fake clock. Keep the accepted and changes-requested verdicts identical to production and record observer status without an answer. |
| L10 | `tests/test_keeper_seat_clause_tier.py::test_adversarial_length` | Count work on adversarial clause text while requiring the same parser verdict. |
| L11 | `tests/test_keeper_snapshot_writer.py::test_a_steady_stream_cannot_starve_the_file` | Advance fake monotonic time through a steady write stream. Require the first rebuild by the maximum delay and preserve the later flush. |
| L12 | `tests/test_keeper_snapshot_writer.py::test_show_answers_during_a_fleet_build_of_7000_records` | Block the 7,000-record fleet build. Require the independent show request to return its item while the build remains blocked, then verify the build completes. |
| L13 | `tests/test_kg_export.py::test_slow_drip_response_hits_total_budget` | Exhaust the total response budget on a slow drip even when each individual read succeeds. |
| L14 | `tests/test_m2b_anchor.py::test_silent_service_times_out_quickly` | Advance the read deadline while the service accepts but never answers. Require the submission to fail and release the lock. |
| L15 | `tests/test_planner_jev_shadow.py::test_guarded_ok_timeout_and_error` | Control the clock for success, a timed-out wait and a raised error. Require the three guarded result classes. |
| L16 | `tests/test_planner_jev_shadow.py::test_timeout_is_bounded_and_reported_for_every_kind` | Exhaust the deadline for each observer kind and require its timeout result in the report. |
| L17 | `tests/test_prod_audit_detached.py::test_stalled_log_runtime_count_is_capped` | Advance the detached log-read deadline. Require the runtime count to be capped and preserve the usable audit output. |
| L18 | `tests/test_prod_audit_safety.py::test_interpreter_startup_is_inside_deadline` | Charge interpreter startup to the audit deadline. With a stalled interpreter require the checkout to finish and the helper process to exit. |
| L19 | `tests/test_prod_audit_safety.py::test_stalled_audit_is_bounded` | Advance the audit deadline while the worker remains stalled. Require the caller to finish within its budget and verify descendant cleanup. |
| L20 | `tests/test_redact_output_rules.py::test_unterminated_pem_scan_is_linear` | Double unterminated block input and count scan work while asserting complete masking. |
| L21 | `tests/test_review_jev_hook.py::test_a_bad_jev_never_blocks_plan_actions_or_changes_the_plan` | Fail the observer across supported plan commands and verify the same production state. |
| L22 | `tests/test_spawn_cli.py::test_cli_wait_returns_after_the_dispatcher_died` | Simulate dispatcher death and the scheduled next check that releases the waiter. |

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/pg-policy/src/wall_clock_assertions.rs -> docs/TESTING.md`
- `rust/pg-policy/tests/wall_clock_assertions.rs -> docs/TESTING.md`
- `rust/worker-core/src/redact_work_tests.rs -> docs/TESTING.md`
- Register the new pg-hook scanner command in capabilities.toml and document it in docs/rust-hooks.md. The existing rust/pg-hook/** map covers both new hook paths.

## Reuse

Use the tree-sitter Python grammar already used by rust/pg-policy/src/test_sources.rs. Reuse the Rust production redaction modes and their existing parity fixtures for L20. For L1 derive expected outputs from the existing hook masking fixtures and count work in the hook port's actual production scan, including work delegated to shared primitives. Preserve fail-closed masking and actual selected output on malformed inputs. Keep the fake monotonic pattern used by the budget regression at the base.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/pg-policy/tests/wall_clock_assertions.rs` | new | `detects_short_elapsed_assertions_and_rejects_stale_inventory` | Drive the guard with short, long, reversed, nested and timestamp-subtraction cases and require exact source identity and stale row refusal. |
| X2 | E2 | B2 | `rust/pg-hook/tests/hook_mask.rs` | new | `hostile_lines_charge_only_linear_work_and_keep_masking_parity` | Invoke the Rust hook command on increasing hostile input sizes and all legacy families. Require exact hook output for the default and caller-supplied masks and an upper bound on total work. A deliberately rescanning input adapter must fail that bound. |
| X3 | E2 | B2 | `rust/worker-core/src/redact_work_tests.rs` | new | `unterminated_pem_charges_only_linear_work_and_masks_all_modes` | Exercise truncated fake blocks through the active redaction modes at increasing lengths, asserting masking output and deterministic work bounds. |
| X4 | E1 | B1 | `rust/pg-policy/tests/wall_clock_assertions.rs` | new | `strict_guard_accepts_zero_and_refuses_one_short_wall_clock_assertion` | Drive strict mode on clean and dirty trees and exercise missing or unreadable input. Final production invocation requires an empty inventory. |

## Non-goals

Duration microbenchmarks, retry/quarantine and weakening the guard remain outside the change.

## Acceptance

Run the card checks. Final item completion additionally requires all 22 Rust parity and failure receipts, a strict whole-tree guard reporting zero assertions and zero exemptions, the legacy guard retirement and one accepted review. Keep the item blocked pending the approved port/cutover decision. The supplied evidence does not authorize silently deleting the Python checks.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-policy --test wall_clock_assertions detects_short_elapsed_assertions_and_rejects_stale_inventory; one pg-hook --test hook_mask hostile_lines_charge_only_linear_work_and_keep_masking_parity; one pg-worker-core --lib unterminated_pem_charges_only_linear_work_and_masks_all_modes; one pg-policy --test wall_clock_assertions strict_guard_accepts_zero_and_refuses_one_short_wall_clock_assertion'
```

## Open questions

- Q1. May the conversions land as dependency slices with a deletion-only legacy cutover after active callers and coverage move to Rust, or must the parent remain blocked for one coordinated port? Default: stage the Rust scanner and the two counted redaction regressions, then separately approve each remaining behavior port and the final deletion-only cutover.
- Q2. May counted work replace elapsed time for the two redaction fixtures? Options: deterministic production-path work count with output parity, or retain both current exemptions pending a different owner-approved complexity measure. Default: counted work with parity, with no exemption removed before the Rust proof is active.
