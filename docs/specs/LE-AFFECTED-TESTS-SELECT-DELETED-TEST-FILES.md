# LE-AFFECTED-TESTS-SELECT-DELETED-TEST-FILES

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 9c8e7ffc0039cded545f298b66cc499f4f24b3e4539408a4b52347e634295938
tree SHA-256: 9598244fe9cf42e080c123d6bd8461fa2c26dfb36f53ff9552d05fef719d86b6
evidence_after_deploy: Capture the deleted-path diagnostic and passing affected-test result from a committed-head preflight. Record the AutoOS hook disposition separately.

## Objective

Report deleted test paths in committed-head preflight while running only surviving affected tests.

## Decision sources

`tools/hooks/pre-push:621` prunes lane and receipt refs before the preflight test path. A lane receipt already proves a separate fast-check run. The remaining full preflight invokes the selector in a checkout of the pushed commit (`tools/hooks/pre-push:631`, `tools/preflight.py:681`). `tools/affected_tests.py::select_tests` already drops absent local test leaves and retains surviving consumers of deleted modules. It does not report the deleted leaves. Keep that existing exclusion and prove it through the committed-head path. Add the report to the same preflight, in Rust under D-7207.

## State and ownership

Keep the pinned head and push binding from `rust/plangraph-cli/src/ci_select/preflight_session.rs::Binding::resolve`. For the notice, match the selector's ordinary branch baseline in `tools/preflight.py:445`: resolve the remote-tracking main commit when available and otherwise use the binding's base. Compare its merge base with the pinned head as in `tools/affected_tests.py::changed_files`. Use a NUL-delimited, no-rename Git delta and check absence in the head tree, equivalent to `git cat-file -e <head>:<path>`. A rename reports its old test path when absent at head. A path restored at head has no deletion notice. Use pytest's test file naming convention, including incident paths outside the normal collection roots. Keep shared fixtures such as conftest on their existing fallback. Distinguish path absence from a Git read error and leave the existing preflight refusal in force for invalid revisions. The report is transient and has no writes to the checkout or Git refs.

## Call paths

The installed hook runs the current pushed-head preflight door. Its existing `preflight-begin` JSON call reaches `rust/plangraph-cli/src/ci_select/preflight_session.rs::begin`. Emit one deterministic stderr line per distinct deleted test path with the literal suffix `deleted, not run` once the comparison resolves and the checkout equals the pinned pushed head. The notice describes net deletions from the ordinary branch baseline even when the selector uses its verified pushed-parts union (`tools/affected_tests.py:662`). It omits a path introduced and removed solely within intermediate parts if that path is absent from both trees. Keep the existing pushed-parts selection unchanged and document the notice's range. Keep the first selector output line as plan JSON and the existing AFFECTED status protocol. Verify the selector still chooses the changed module's surviving tests. The notice is informational and contributes no test result.

## Reuse

Use existing `Binding::resolve` and the selector's existing branch for deleted tests. Keep the selector's limit, full-suite fallback, and fail-on-unresolved-importers rules. The receipt path keeps its existing division between check production and push verification. Reuse the interpreter fixture pattern in `rust/plangraph-cli/tests/pre_push_open_pr/preflight_context.rs::test_hook_preflight_keeps_policy_context` to reach the binding and selector from a real hook invocation. Use existing Python sources unchanged as fixture inputs and a Rust fixture driver for new control and observations.

## Tests

- E1, changed file `rust/plangraph-cli/tests/pre_push_open_pr/full_hook.rs`, new test `preflight_reports_deleted_tests_and_selects_live_consumers`. Drive the real hook with `run_hook_with_remote` for an affected phase ref (`tools/hooks/pre-push:238-241`). The fixture preflight invokes the real binding API and selector with the hook arguments and the same baseline policy as `tools/preflight.py::test_baseline`. Keep remote-tracking main at the original base. Delete a test on a first pushed commit, then use that commit as the received old tip for a second push that changes a module and renames another test. Include a surviving importer and a path restored by the final head. Verify the detached worktree is at the pushed head. Assert both net-deletion lines appear once on the second push, the JSON remains parseable, and pytest receives only surviving paths. Assert no notice for the restored path. Base reaches preflight and emits neither deletion line.
- Also in E1, exercise the verified pushed-parts union on a separate phase push. Use the main tip as the received old tip because `tools/affected_tests.py:595-613` requires a base in main history and fetched refs containing every merged part tip. Set up a local bare origin with main and the part refs so the real refresh succeeds (`tools/hooks/pre-push:79-83`, `tools/hooks/pre-push:624-652`). Use first-parent merges of published parts that add and then delete an intermediate-only test. Include a net deletion and a surviving consumer. Require the selector's `mode=pushed-parts` diagnostic and the expected part count (`tools/affected_tests.py:674-677`), then assert the surviving test is selected and only the net deletion is reported.
- E2, changed file `rust/plangraph-cli/tests/preflight_failures.rs`, new test `preflight_reports_deleted_tests_with_received_base_fallback`. Drive `plangraph ci data preflight-begin` using the existing `ci_data` fixture helper. Use a fresh local repository with no remote-tracking main ref. Make one deletion before the supplied received base and one between that base and the pinned head, then check out the pinned head detached. Pass `[root, received_base, pinned_head, {}]` as JSON on stdin. Assert successful, parseable binding output and one notice for the second deletion only. Base emits no notice. The direct command covers the fallback because the hook's commit gate requires the tracking ref before it invokes preflight (`tools/hooks/pre-push:244-249`, `tools/hooks/pre-push:538-539`).

## Non-goals

Python changes, lane receipt policy, and any change to AutoOS in this repository.

## Acceptance

Run E1 and E2 and retain the pushed-head preflight output. Verify the AutoOS selector and hook only if AutoOS still carries them. If active, attach its own deletion and surviving-test proof before closing the cross-repository part.

**Question Q1. Which AutoOS follow-up applies?** Default: have the AutoOS owner inspect its current hook and, if active, approve a scoped Rust change and regression there. Option: record the hook's retirement with the owning commit and close with the plangraph proof. This clone cannot establish the AutoOS disposition.
