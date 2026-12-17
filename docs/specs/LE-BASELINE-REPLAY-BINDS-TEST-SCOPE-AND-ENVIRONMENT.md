# LE-BASELINE-REPLAY-BINDS-TEST-SCOPE-AND-ENVIRONMENT

- plan_source: Accepted pipeline plan v1.1, §5 F10, §§7 and 12; MAP2 F10, D1b I-01–05, §12 D-z and plan reviews r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main inspection; stack on V5, T1 and COMBINED-RANGE-REVIEW-GATE-ON-ALPHA if unlanded, under D-7251; F1 orders delivery).
- card SHA-256: e9c67e6d0f91edf7f1b3fcd884bc676f61407e0e5c455aa641ec88aa70260dcf
- tree SHA-256: a88db290b49e1151d15f921b711664954ef7dca3398bb20770bb7c7eba255df8
- evidence_after_deploy: Attach four authority rows, three executed CI fixtures and unrelated fast-path control, the V5 consumer stamp and T1 trace summary, plus the independently reviewed exact-tier I-05 replay.

## Objective

Bind the roadmap's decisive change replay to executed suite evidence and the effective protected review tier.

## Decision sources

- I-01 reads the four conflicts in the integrated roadmap §2 (lines 69–78), corroborated by D1b. Record current behavior for piecewise, batch and repair wherever applicable. Each row binds both instruction sources and revisions, effective rule, owning role, pinned command, execution receipt and smallest needed correction. Keep an unresolved authority row visible and refuse I-05 until it is resolved.
  - Language. `AGENTS.md` and the coding principles now require Rust ports for frozen Python behavior. Run the existing protected Rust language gate against a synthetic Python addition, a permitted delegation/deletion with the applicable authority, and a Rust control.
  - Specification depth. Compare compact inline specs and full approved packets under the keeper/feeder entry and the attended operating model. Exercise missing, valid compact and full packet cases. A testable unspecced claim under F1 and a launched approved packet are separate outcomes.
  - First review and repair. Compare native batch green-stamp preflight against the attended route's verified readiness. Capture review admission after selected tests and a repair that first runs the previously failing IDs and then the applicable selection. Verify selected checks really execute before the gate requiring them.
  - Approval and privacy. Exercise route authorization before any review material is prepared, followed by witnessed family and effective per-part tier at the current review gate. Test a requested/served discrepancy and an ineligible private route with zero material handed off. Record the observed hold or authorization without changing eligibility rules.
- I-02 reads the protected changed-path selector and real CI job result. The source fixtures are in roadmap §6 (lines 201–207). Use malformed and duplicate header metadata, a role relabel with a still-valid skill path, and a root-instruction-only change. Use the existing header check in `tools/skill-rules.py` and role checks in `rust/pg-spawnd/src/role_header.rs`. Record the selected job and a receipt proving that check actually ran at the intended candidate. Use lost header, wrong role, AGENTS-only change and unrelated prose control. Reuse existing CI shell steps and Rust selection/receipt commands. No new shell or Python source.
- I-03 links V5 (RELEASE-RECEIPT-CARRIES-REGISTRY-SEED-AND-ROUTE-DIGESTS). Its versioned release receipt supplies source, build and running-consumer identity plus same-input reuse result. Require the exact artifact and embedded skill digest for the replay revision. I-04 links T1 (LAND-BUILD-TO-GREEN-TIMELINE). Its trace bundle producer supplies one success and one repair per evidenced mode, gaps, observed overlapping waits, detector coverage and resulting alert action. Verify provenance and show uncovered modes without treating them as zero waits.
- I-05 reads the current effective protected-tier revision for the exact base/head/scope and an independent reviewer receipt from the existing review validator. Require I-01–03 first. The replay compares the same completed suite on both revisions as specified by the original contract below. The versioned roadmap bundle supplies one real change's decisive claim, original capture, base and candidate observations, expected selectors/test identity, protected policy revision, computed tier and applicable approval binding. The command recomputes via the existing tier resolver and verifies receipt coverage. Evidence is advisory to the existing gate. T2 may widen only after valid I-05, so take the current L-min/tier producer, leaving the widening off. D01, B04 and B05 are the existing gate/validator inventory paths exercised by the fixture. The review gate remains the sole policy owner.

## State and ownership

The baseline runner owns one run per paired observation and atomically publishes its existing receipts. CI owns job execution evidence; V5 and T1 retain their emitters. The F10 command validates and reports a read-only bundle. Treat timeout, wrong revision, omitted execution and duplicate result as separate stable refusals. Cache no success across a policy, runner, toolchain or head change. No lock survives a refusal. A crash before a completed receipt cannot contribute evidence. Real scenario bundles and full event details remain outside the checkout; checked-in fixtures are synthetic.

## Call paths

Add `plangraph baseline roadmap --bundle DIR` to the current baseline command. Exercise the normal protected CI selection, role header check, release receipt reader and paired replay through the real entry points above. Keep the existing approved local CLI and failure classifications. Run protected CI path changes with `Gate-Edit: D-7247`.

## Reuse

Main already contains baseline capture/replay (`7603d7d29`). Take `f9cb83eb8` for current actual execution proof if not yet integrated. Its fast-check follow-through belongs to LE-ZERO-TESTS-RUN-IS-NEVER-EVIDENCE; use that item's pushed head under D-7251 if the executed-result contract is still unlanded; use its pinned `baseline_test_result` contract and retain the existing tests. The roadmap replay may reuse `e5d739c66` for the ancillary background CI wait fixture. It supplies worktree guard coverage rather than selected/actually-run evidence for I-02. Keep release and train policy definitions with their existing owners.

## Tests

- `roadmap_authority_reconciliation_requires_four_observed_routes` drives the roadmap command with four distinct canonical entries and fails on duplicate, unresolved, stale or command-less rows.
- `roadmap_ci_executes_header_wrong_role_and_root_only_checks` drives the normal CI selector and selected check commands, checks execution receipts (including expected negative result), then verifies a separate unrelated-prose fast-path run. Keep static CI workflow tests and exercise the real root-only selection. Selected-but-not-run and forged receipt cases must refuse.
- `roadmap_replay_requires_running_consumer_and_mode_trace_provenance` drives the command with V5's valid same-input reuse receipt and T1's mode-paired traces, then removes running consumer identity, changes the policy digest and checks uncovered-mode reporting.
- `roadmap_replay_refuses_wrong_revision_timeout_omitted_and_duplicate` drives paired replay and the protected effective-tier verifier for one positive fixture and four distinct negative cases, plus a mismatched tier or missing strict family. Each extension case fails on main because the chain and executable proof requirements are absent. Existing baseline tests remain positive controls.

## Non-goals

I-06 through I-09, security triage, UI, and a tier widening in this item.

## Original paired replay contract at its historical base

### Objective

Classify a test failure only after base and candidate run the same recorded suite in equivalent execution contexts. The controller digest's done criteria require the selectors and context to match. The current base-failure verifier replays one pytest node in isolation (`rust/plangraph-cli/src/fast_check_replay.rs:77`, `:108`, `:114`).

### Decision sources

- Use a versioned receipt from the original invocation. Store the exact argv as an ordered array, checkout-relative cwd, full candidate and comparison commits, runner and toolchain identity, OS and architecture, target profile and triple, execution mode, and the effective test-related environment. The Rust affected gate can select multiple packages and adds a wrapper for worker tests (`rust/plangraph-cli/src/fast_check_selector.rs:13`, `:27`, `:32`). Preserving just the failing test name loses this information.
- For the initial Rust affected workflow accept direct Cargo test invocations and the repository's ci-temporal Cargo test wrapper. Resolve executables using the normal tool path. Work from a cleared child environment and reconstruct a fixed allowlist covering Rust toolchain, flags, feature and fixture controls and test scheduling. Record logical target placement and toolchain details. Normalize checkout/cache roots as role-relative values locally. Record resolved executable versions and reject mismatch. Use the same recorded allowlist for capture and both replays, with all other inherited settings absent. Pin the base and candidate first via `land::git::out` with `rev-parse --verify --end-of-options` and a commit type assertion (`rust/plangraph-cli/src/land/git.rs::out`, `rust/plangraph-cli/src/fast_check_replay.rs:58`).
- Require a completed test result and the same full failing identity (package, binary, test name) to call the failure inherited. If the original failure repeats on the candidate and the equivalent base suite passes, emit candidate-only. Emit `inconclusive` with a stable reason for a candidate that does not repeat the recorded failure (`candidate_did_not_repeat`), a different base failure (`base_failed_differently`), absent selected target (`missing_target`), zero tests (`zero_tests`), compilation failure (`compile_failed`), infrastructure or transport failure (`infrastructure_failed`) or a toolchain or context mismatch (`context_mismatch`). Classify using actual harness results. A Cargo package or target selection error is `missing_target`; a selected runnable test that produces zero test cases is `zero_tests`. The existing pytest verifier already requires a named failed node as well as exit status (`rust/plangraph-cli/src/fast_check_replay.rs:125`).

### State and ownership

The capture invocation owns one attempt directory with separate stdout, stderr and atomically published JSON. Replays write their own attempt files under a new directory and preserve the original. Both replays use temporary detached checkouts with fresh, isolated target directories under the same admitted build placement. Release checkout and target ownership on normal completion and refusals. An interrupted attempt has no completed receipt and cannot authorize classification. Use the private atomic writer and the public RAII checkout helper for each pinned revision (`rust/worker-core/src/run/record_io.rs::atomic_write_private`, `rust/plangraph-cli/src/land/git.rs::Checkout`).

### Call paths

- In `rust/plangraph-cli/src/baseline.rs`, declare `#[path = "baseline_test_replay.rs"] mod baseline_test_replay;` and dispatch the two new subcommands from `baseline::run`. This declaration resolves the existing sibling path in the write set (`rust/plangraph-cli/src/baseline.rs:18`, `rust/plangraph-cli/src/lib.rs:3`, `rust/plangraph-cli/src/fast_checks.rs:2`).
- Add `plangraph baseline capture-test --base SHA --out DIR -- COMMAND …`. Its current directory is the committed candidate checkout and becomes the anchor for the full suite command. Refuse dirty input, unresolved pins and unsupported runner shapes. Preserve the command exit after securing the receipt.
- Add `plangraph baseline replay-test --receipt FILE --out DIR`. Resolve both full commits in the same repository, recreate both execution contexts, run the saved argv on each and emit the comparison receipt. The existing top-level baseline dispatch passes arguments to `baseline::run`. Keep its Keeper telemetry delegation for all existing arguments (`rust/plangraph-cli/src/main.rs:179`, `rust/plangraph-cli/src/baseline.rs:18`, `rust/pg-telemetry/src/main.rs:22`).

### Reuse

- Use `crate::land::git::out` for revision and cleanliness checks. Use `crate::land::git::Checkout::new` and `Checkout::path` for detached shared clones and their lifetime. Both are already accessible from the baseline module (`rust/plangraph-cli/src/lib.rs:3`, `:23`, `rust/plangraph-cli/src/land/mod.rs:40`, `rust/plangraph-cli/src/land/git.rs:66`, `:182`).
- Capture the actual Cargo or ci-temporal argv supplied by the invoking affected run. The public `plangraph fast-checks --plan --base REV` command can identify the selected steps, but it prints them for display. Never reconstruct argv by splitting that display. Leave the existing planner and pytest trailer implementation intact. The Rust replay child's cleared environment and allowlist are owned by capture/replay. The private pytest environment helper continues to serve its existing command (`rust/plangraph-cli/src/main.rs:31`, `rust/plangraph-cli/src/fast_checks.rs:233`, `rust/plangraph-cli/src/fast_check_replay.rs:7`, `:114`).

### Tests

- `capture_and_replay_use_the_same_suite_and_context` drives both baseline commands with a fake Cargo fixture that fails only under the full library selection with the recorded fixture environment. Check identical argv and context on both revisions and an inherited result in the persisted report.
- `replay_requires_completed_comparable_test_results` drives the same CLI. Assert candidate-only when the same candidate failure repeats and the base passes. Assert distinct inconclusive reasons for a different base failure, a passing or differently failing candidate, a missing selected package or target, an empty test result, compiler failure before the harness starts, a runner launch or transport failure, and a toolchain or context mismatch. Include launch/transport and compile failures separately, with neither mistaken for a failed test. Run failures on both revisions where either revision can produce the same reason. A missing or incomplete original receipt must return nonzero and publish no comparison. Keep the original files byte-identical across all cases. At the base both new commands delegate to the Keeper-only telemetry argument parser (`rust/plangraph-cli/src/baseline.rs:18`, `rust/pg-telemetry/src/main.rs:22`).


- `capture_refuses_dirty_checkout_unresolved_base_and_unsupported_runner` invokes the real `plangraph baseline capture-test` in three isolated offline fixture cases. Use a committed candidate with an untracked or modified file, a clean candidate with an unresolved `--base`, and a clean candidate with a valid base but argv outside direct Cargo test and the ci-temporal wrapper. Require nonzero exit and the matching stderr reason `dirty_checkout`, `unresolved_base`, or `unsupported_runner`. In each case assert no Cargo subprocess, no completed receipt and an unchanged candidate checkout. This test shares the existing `baseline_test_replay` acceptance target (`rust/plangraph-cli/src/baseline.rs:18`, `rust/plangraph-cli/src/land/git.rs::out`).


- Assert the capture receipt is a JSON object with `schema` equal to integer 1, `base_sha` and `candidate_sha` equal to the full pinned strings, `argv` an ordered array of strings, and `cwd` a repository-relative string. Assert `context` is an object with string fields `runner`, `toolchain`, `os`, `arch`, `profile`, `triple`, `execution_mode` and `target_role`, plus an `env` object mapping strings to strings. Check both invoked command arrays and effective contexts against that record. Assert comparison `classification` is the string `inherited`, `candidate_only` or `inconclusive`, and `reason` is null for a definitive verdict or the specified string for an inconclusive verdict. The `base` and `candidate` observation objects each carry `head_sha` (string), `outcome` (string), `exit_code` (signed integer or null), `test_count` (nonnegative integer or null), and `failed_test` (null or an object with string `package`, `binary` and `test`). Cover equality of the failed identity across the required observations and separate stdout and stderr files. Use the existing exact-node verification and atomic write as the evidence boundary (`rust/plangraph-cli/src/fast_check_replay.rs:125`, `rust/worker-core/src/run/record_io.rs::atomic_write_private`).
- The original replay tests retain their existing contract. Preserve `a_sibling_binary_wins_and_a_missing_one_falls_back_to_the_path_name` in `rust/plangraph-cli/src/baseline.rs:34`. The capture and replay assertions belong to the new integration target.

### Non-goals

Keep the current pytest trailer gate, affected-suite planner and Keeper telemetry contract in their existing roles (`rust/plangraph-cli/src/fast_check_replay.rs:58`, `rust/plangraph-cli/src/fast_check_selector.rs:56`, `rust/pg-telemetry/src/main.rs:22`). The new replay command serves local Rust test failure triage. Hosted CI result and Keeper transitions remain operator-owned.

### Acceptance

Run `cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test baseline_test_replay`. The paired receipt must bind both full SHAs, the recorded command and the observed outcome per revision. The captured suite case and every incomparable case above must produce the specified classification.

## Acceptance

Run the card's five sequential check commands plus the existing CI lane for the candidate. Verify a successful real-change replay on the agreed bundle with an independent reviewer under the same effective protected tier. Attach the sanitized I-01–05 summary before any vote to widen T2.

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test baseline_test_replay && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test baseline_roadmap && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_workflow_rules && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd role_header && cargo test --manifest-path rust/Cargo.toml -p pg-hook --test guard_hook`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: none (requires V5, T1 and the effective review-tier producer)
