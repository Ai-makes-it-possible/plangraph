# WALL-CLOCK-ASSERTIONS-CONVERT-TO-INJECTED-CLOCK

plan_source: Supplied WALL-CLOCK-ASSERTIONS-CONVERT-TO-INJECTED-CLOCK digest, D-7292, D-7304 and the skipped-writer incident. D-7207 controls the Rust migration.
base commit: 00bd13543
card SHA-256: 375a0e109f926ba795c48ab52d5005479c2fdd8429d1faadfca19bf01208e882
tree SHA-256: dd6d1f8fd21b006539426bfce9235e53d38a6c21b0ea530b42b3edb5671f41c6
evidence_after_deploy: No deploy needed for the guard and test changes. Retain a 22-row retirement manifest and ordinary CI evidence from the guard's cutover, including failure on an injected bound violation.

## Objective

Replace the 22 legacy short wall-clock assertions with deterministic timing or work-count assertions and finish with an empty guard allowlist.

## Decision sources

The prior Python guard is the authoritative inventory at tests/test_spawner_base_fresh.py::test_no_sub_five_second_wall_clock_assertions. Preserve its expression and comparator semantics and also cover newly written Rust test timing assertions through the owning language policy as approved. The two redaction assertions have no meaningful wall time to inject: count input inspected or charged work in the actual scanner, including repeated suffix work, and require a documented linear bound at multiple lengths. A count of public API invocations is insufficient. For actual deadlines, use explicit fake monotonic time and advance beyond the original bound. Use separately scheduled port items for legacy features that still have only a Python production entry point. The incident names two redaction gaps and the pinned base still lists all 22, so inventory all 22 before cutting over.

## State and ownership

Use the numbered source inventory below for parity review. Each checked-off conversion requires a Rust regression driving the active production entry point and evidence of the intended failure when its clock or work limit is broken. Carry the legacy guard until the last assertion and its Python inventory are retired under an approved deletion-only cutover with a live Rust guard. Until then the Rust guard snapshot verifies the current inventory in migration mode and fails if the observed and declared identities differ. At final cutover switch to strict zero mode. Scope the scanner to tracked tests and fail closed on unreadable input. D-7207 forbids editing assertions in place.

## Call paths

E1 is the Rust policy command and the existing Python guard's scan surface at migration time. E2 is public worker-core output/source redaction through rust/worker-core/src/redact.rs::redact and redact_source, plus fixture parity against the legacy policy before retirement. The twenty other behavior ports must name their Rust owners and caller cutovers before the parent is writer-ready. Every L row is source inventory, and X rows are tests for the Rust guard/redaction patch described here.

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
| L9 | `tests/test_keeper_review_jev_shadow.py::test_a_failing_jev_never_changes_the_verdict_result` | Count bounded parser work on adversarial sizing while preserving the clause verdict. |
| L10 | `tests/test_keeper_seat_clause_tier.py::test_adversarial_length` | Advance time through a burst of writes and require publication within the configured interval. |
| L11 | `tests/test_keeper_snapshot_writer.py::test_a_steady_stream_cannot_starve_the_file` | Hold an index build and observe reads serving a complete prior snapshot. |
| L12 | `tests/test_keeper_snapshot_writer.py::test_show_answers_during_a_fleet_build_of_7000_records` | Advance the total response budget during a drip even when each individual read succeeds. |
| L13 | `tests/test_kg_export.py::test_slow_drip_response_hits_total_budget` | Advance the read deadline on a silent service and verify cancellation. |
| L14 | `tests/test_m2b_anchor.py::test_silent_service_times_out_quickly` | Complete success, timeout and error cases with independently controlled fixture time. |
| L15 | `tests/test_planner_jev_shadow.py::test_guarded_ok_timeout_and_error` | Advance each named kind past its timeout bound before recording the result. |
| L16 | `tests/test_planner_jev_shadow.py::test_timeout_is_bounded_and_reported_for_every_kind` | Advance the detached log-read deadline and verify output/count cutoff. |
| L17 | `tests/test_prod_audit_detached.py::test_stalled_log_runtime_count_is_capped` | Spend the entire budget in interpreter startup and verify the audit does not proceed. |
| L18 | `tests/test_prod_audit_safety.py::test_interpreter_startup_is_inside_deadline` | Advance the audit deadline while the worker remains stalled. |
| L19 | `tests/test_prod_audit_safety.py::test_stalled_audit_is_bounded` | Inject review observer failure and verify matching production decision inputs and output. |
| L20 | `tests/test_redact_output_rules.py::test_unterminated_pem_scan_is_linear` | Double unterminated block input and count scan work while asserting complete masking. |
| L21 | `tests/test_review_jev_hook.py::test_a_bad_jev_never_blocks_plan_actions_or_changes_the_plan` | Fail the observer across supported plan commands and verify the same production state. |
| L22 | `tests/test_spawn_cli.py::test_cli_wait_returns_after_the_dispatcher_died` | Simulate dispatcher death and the scheduled next check that releases the waiter. |

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/pg-policy/src/wall_clock_assertions.rs -> docs/TESTING.md`
- `rust/pg-policy/tests/wall_clock_assertions.rs -> docs/TESTING.md`
- `rust/worker-core/src/redact_work_tests.rs -> docs/TESTING.md`

## Reuse

Use the tree-sitter Python grammar already used by rust/pg-policy/src/test_sources.rs. Reuse the Rust production redaction modes and their existing parity fixtures. Preserve fail-closed masking and actual selected output on malformed inputs. Keep the fake monotonic pattern used by the budget regression at the base.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/pg-policy/tests/wall_clock_assertions.rs` | new | `detects_short_elapsed_assertions_and_rejects_stale_inventory` | Drive the guard with short, long, reversed, nested and timestamp-subtraction cases and require exact source identity and stale row refusal. |
| X2 | E2 | B2 | `rust/worker-core/src/redact_work_tests.rs` | new | `hostile_lines_charge_only_linear_work_and_keep_masking_parity` | Invoke the production scanner on increasing hostile input families. Assert output parity and bounded work, with a deliberately rescanning fixture to prove the bound can fail. |
| X3 | E2 | B2 | `rust/worker-core/src/redact_work_tests.rs` | new | `unterminated_pem_charges_only_linear_work_and_masks_all_modes` | Exercise truncated fake blocks through the active redaction modes at increasing lengths, asserting masking output and deterministic work bounds. |
| X4 | E1 | B1 | `rust/pg-policy/tests/wall_clock_assertions.rs` | new | `strict_guard_accepts_zero_and_refuses_one_short_wall_clock_assertion` | Drive strict mode on clean and dirty trees and exercise missing or unreadable input. Final production invocation requires an empty inventory. |

## Non-goals

Duration microbenchmarks, retry/quarantine and weakening the guard remain outside the change.

## Acceptance

Run the card checks. Final item completion additionally requires all 22 Rust parity and failure receipts, a strict whole-tree guard reporting zero assertions and zero exemptions, the legacy guard retirement and one accepted review. Keep the item blocked pending the approved port/cutover decision. The supplied evidence does not authorize silently deleting the Python checks.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-policy --test wall_clock_assertions detects_short_elapsed_assertions_and_rejects_stale_inventory; one pg-worker-core --lib hostile_lines_charge_only_linear_work_and_keep_masking_parity; one pg-worker-core --lib unterminated_pem_charges_only_linear_work_and_masks_all_modes; one pg-policy --test wall_clock_assertions strict_guard_accepts_zero_and_refuses_one_short_wall_clock_assertion'
```

## Open questions

- Q1. May the conversions land as dependency slices with a deletion-only legacy cutover after active callers and coverage move to Rust, or must the parent remain blocked for one coordinated port? Default: stage the Rust scanner and the two counted redaction regressions, then separately approve each remaining behavior port and the final deletion-only cutover.
- Q2. May counted work replace elapsed time for the two redaction fixtures? Options: deterministic production-path work count with output parity, or retain both current exemptions pending a different owner-approved complexity measure. Default: counted work with parity, with no exemption removed before the Rust proof is active.
