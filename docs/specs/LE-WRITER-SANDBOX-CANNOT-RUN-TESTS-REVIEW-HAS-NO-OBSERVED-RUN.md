# LE-WRITER-SANDBOX-CANNOT-RUN-TESTS-REVIEW-HAS-NO-OBSERVED-RUN

- plan_source. Keeper item `plangraph:LE-WRITER-SANDBOX-CANNOT-RUN-TESTS-REVIEW-HAS-NO-OBSERVED-RUN`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `d075cfabd8cd4f62f67b7ecae8ede9e6fcf67b1feaccdc787e7aa62ece9270bb`.
- tree SHA-256. `c9d73168246c1a7ae906b46e38c4612d96bf49a4f2b2f0f7f54172975692f5ad`.
- evidence_after_deploy. Record a native writer and an isolated split review on the affected platform, including interpreter and Git-write probes, exact reviewed head and identical receipt ID on every part.

## Objective

Run the batch's affected tests on its pinned review head and attach one bounded, attributable result to every review input.

## Decision sources

- Native writers already resolve Git directories and construct sandbox roots at rust/pg-spawnd/src/native_writer_host.rs:221–230. Use the host registry's selected repository `RepoEntry.python` (rust/worker-core/src/hosts.rs), including supported host path normalization, as the interpreter source. Use rust/worker-core/src/env_check.rs::run with that absolute path. A missing or foreign-platform interpreter is an infrastructure refusal for a repo whose policy needs Python. A Rust-only repo needs no Python probe.
- Resolve the exact base/head through review_part_scope.rs::resolve and review.rs::execute_range. In the clean isolated checkout pinned to that head, select existing Python tests via `<interpreter> tools/affected_tests.py --root <checkout> --base <full-base> --head <full-head> --files-only`. Parse its first JSON plan from tools/affected_tests.py::select_tests and pass its bounded paths to the existing pytest worker execution with the checkout's pytest.ini, without inherited shard/options. A foreign repo must explicitly configure the supported selector and pytest config or produce `unavailable`. Treat selected empty as an observed empty result. Never derive commands from review prose.
- For Rust use the existing `plangraph fast-checks --rust-test-plan --base <full-base>` in the same verified detached head (rust/plangraph-cli/src/fast_checks.rs, rust/plangraph-cli/src/fast_check_selector.rs::print_rust_test_plan). Feed its named targets to nextest with the pinned rust/.config/nextest.toml profile and the witness machinery below. Preserve any stricter explicit expected-test check. D-7207 keeps Python source unchanged.

## State and ownership

Use one run-record field, `review_check_receipt`, and the producing owner in rust/pg-spawnd/src/review_check_receipt.rs. Extend the existing object with `schema_version`, `repo_id`, `base_sha`, `head_sha`, `selection_id`, `outcome` (passed, failed, empty, unavailable), and `commands` with selector, bounded test IDs, exit code and redacted output. Preserve the established top-level exact-test tuple and timing/count fields when `review_expected_test` is present. The explicit request continues to require a passing exact witness from `Attempt::admit` and `observe`. Derive its evidence from the same replay when it includes the exact required selection or run the existing isolated exact-test probe, then attach its fields to the same receipt.

The worker owns one receipt per repository, exact range and selector inputs for the review group. Reuse a receipt across all parts and retries only after validating its binding. A changed head or policy causes replay. Verify the checkout before and after execution, persist atomically in existing private run/group state and include failure as a typed observation. No preview execution, no trusted client-supplied receipt, and no pass evidence from interrupted execution.

## Call paths

In rust/pg-spawnd/src/native_writer_host.rs::Host::writer_command, resolve the configured repo interpreter and call env_check::run after resolving the exact Git dirs and before starting the fresh or resumed Codex turn. Reject failed host interpreter/toolchain validation before launch with an explicit preflight cause. Check effective Git-dir access with a create/release probe in the linked worktree's exact Git dir, using the existing sandbox fixture to prove the real Rust invocation admits that root. Use the verified interpreter path through the existing native command environment and host replay for reviewers. No broad Git or interpreter directory write grant.

Direct daemon review, split and whole CLI review converge on admission via runs.rs and review_part_executor.rs. Have review_part_scope and executor bind the existing receipt to the resolved group range and pass it to runs.rs before rendering or storing the prompt. Keep review_retry.rs on Attempt and bind retries to the original range and receipt. Budget the identical redacted block into the common prompt before part-local bytes so every part carries the observed outcome and identity. A borrowed or stale witness cannot substitute. If the output cannot fit, refuse with a replay-specific cause.

## Reuse

Extend review_check_receipt.rs::Attempt and ::observe and preserve verify_review_head, isolated checkout ownership, explicit tuple validation and private nextest report parsing. Use the same field written by runs.rs:296–298 and review_retry.rs:491–493 throughout. Reuse review_split.rs::format_review_prompt, the bounded host command runner, exact root builder and env_check::run. No parallel receipt module.

## Tests

- Send split and single requests through the worker. Instrument a deterministic Rust test runner fixture and assert one replay, identical receipts in all prompts, stale and forged claims refused, and a changed head causing another replay. The card's `observed_tests_run_in_verified_worktree` requires nextest list and run calls in a clean linked worktree before admission returns a receipt for that head. `review_check_receipt_binds_native_retry_to_head_and_identity` covers the exact-test retry binding.
- Test selector-empty success, nonzero test exit, timeout and unreadable interpreter, plus no execution on preview. Verify redaction and a bounded prompt. The card's `review_check_receipt_refuses_empty_or_wrong_selection` exercises failure and empty selection for a required exact witness. `dry_run_defers_binary_evidence_to_split_review` covers preview dispatch.
- Drive native admission with a linked Git worktree, assert a disposable index write beneath its exact Git dir and refusal outside allowed writable roots. Include a foreign-platform interpreter path and existing shell adapter output. The card's `review_check_receipt_refuses_unisolated_start` covers refusal when exact-test admission has no isolated checkout.

## Non-goals

Replacing repository test suites, global sandbox exceptions and verdict policy changes are outside scope.

## Acceptance

Run both Rust targets in the card and verify the end-to-end scenarios above.
Obtain an observed run for a changed-test range on the affected platform, verify
the Git and interpreter probes, and confirm every seat receives its receipt.
The stopgap owner can retire the external script after this readback.
