# TRAIN-GATE-REPORT-LANE-TEST-DROPS

Outcome. Report Rust tests removed by a pull request.

- plan_source. TRAIN-GATE-REPORT-LANE-TEST-DROPS item contract, pipeline-plan-1112 and attended-impl-1113. SHA-256 of this item's decision lines in the sb38b status report 7f554df634b9d1fce1a5bbc00450b30b7f84a673c986a510551a26a5f381aa27
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. f128b489641fa2bfc1853ceb1936783bd0ae50e796b7d5eda2a4da144579d35f
- tree SHA-256. b534092be2bd875b0c9a355d1ef83831a635a2e3111d73c499fe04afaa097b16
- evidence_after_deploy. Capture the Select test suites log from a normal main-targeted pull request showing a known lost test, its full removal commit and a successful selection.

## Objective

Warn when a normal pull request to main removes Rust tests present at its merge base.

## Decision sources

Use the event's base branch, immutable base commit and actual PR head supplied by `.github/workflows/tests.yml:145`, `.github/workflows/tests.yml:146` and `.github/workflows/tests.yml:193`. The checkout can be a synthetic merge. Resolve a unique merge base from the event commits with Git replacement objects disabled. Read test identities from Git blobs as path plus module-qualified test name, using the command's inventory parser in `rust/pg-spawnd/src/test_inventory.rs::names`. This inventory covers Rust test attributes the command recognizes. An identity can survive a Git-detected one-to-one source rename with the same qualified name.

This replaces the train-only consumer spec for this item. The historical [inherited-lane spec](LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED.md) describes an unrealized train-report API. The implementation on this base is the inventory command at `rust/pg-spawnd/src/cli.rs:324` and its actual fixture in `rust/pg-spawnd/tests/land_test_drop.rs::rust_test_inventory_matches_the_cargo_test_harness`. Use that implementation as the inventory contract. D-7266 retires the train manifest and GO reporting assumptions for this item.

## State and ownership

Compare the merge-base and head trees. Inventory only affected Rust source blobs, including deleted paths and both ends of relevant renames. Walk the history of each final loss from the head to the merge-base boundary, reading all relevant parents at a merge and recognizing renames at the parent edge. Attribute the last present-to-absent transition on the head's lineage. A resolution that omits a test present in the main-side parent can be the dropping commit even when the PR first parent never contained that test. If the first-parent history already records the loss and the other parent supplies no independently relevant resolution, retain the earlier dropping commit. A restoration clears the preceding loss. A test absent from the merge base is outside this comparison. Treat missing or shallow history, ambiguous lineage that changes attribution, and an unreadable or unparseable required blob as unavailable. Buffer the whole advisory before output so an incomplete inventory produces exactly one `TEST-DROP unavailable` diagnostic per invocation and no partial loss lines. Emit stable ordering, one `TEST-DROP` line per identity and a full commit ID on each. Escape path and name delimiters so repository data stays on one line.

Read immutable objects only. Existing pull requests are checked the next time the workflow reaches a supported entry point with the new binary. Completed checks, Git history, runs and installed units require no migration or replay.

## Call paths

Use stderr from `plangraph ci select` for main-targeted pull requests. Add the advisory after argument parsing and before selection modes and duplicate detection in `rust/plangraph-cli/src/ci_select/command.rs::select`. Preserve stdout, the workflow output file and the selection exit result. For the workflow's existing proof reuse early exit, call the same reporter after accepted proof in `rust/plangraph-cli/src/ci_select/command.rs::reuse_full` when the workflow event and base-ref identify a main PR. Stderr is visible outside the proof command substitution at `.github/workflows/tests.yml:168`. Use the exact accepted proof coordinates there. This covers the base-pinned Rust path after that policy contains the change. A historical Python-only base continues through its existing path. Rust source deletions cannot pass the docs-only shortcut at `.github/workflows/tests.yml:80`. The mandatory gate remains under the base policy at `.github/workflows/tests.yml:1827`.

## Reuse

Extract the existing parser into a public Rust inventory function in worker-core and route the unchanged command interface through it. Both callers already depend on worker-core. Keep the spawner's syntax visitor test dependency used by `rust/pg-spawnd/src/agent_view_guard_tests.rs:3`. Use `rust/worker-core/src/git.rs::git_bytes` with byte-safe path handling or add only the required path-safe Git interface to the new reporter. Retain the inventory parity test with the real binary. Reuse the selector argument and proof verification boundaries. Do not build or assume an installed spawner executable in the selector job.

## Entry points

- E1. Run the normal PR selection workflow's Rust `plangraph ci select` entry.
- E2. Run the workflow's base-pinned `plangraph ci reuse-full` entry.
- E3. Run the installed `pg-spawnd test-inventory` command.

## Tests

- X1. E1, changed. cargo target ci_select_entry::test_loss::select_reports_full_removal_commit. Asserts B1's observable result. New test in new file `rust/plangraph-cli/tests/ci_select_entry/test_loss.rs`. It runs the CLI with the workflow PR flags. Test a deletion at a resolution merge with a main-side test and an ordinary deletion before the tip. Use a synthetic checkout merge distinct from the PR head. Compare exact dropping IDs, successful status and untouched selector output.
- X2. E1, changed. cargo target ci_select_entry::test_loss::select_omits_kept_renamed_and_restored_tests. Asserts B2's observable result. New test in new file `rust/plangraph-cli/tests/ci_select_entry/test_loss.rs`. It compares a kept test, a one-to-one file rename, a rename back and a delete followed by restoration. Include a same-name test elsewhere and check that it cannot hide a loss.
- X3. E1, changed. cargo target ci_select_entry::test_loss::select_reports_one_unavailable_notice. Asserts B3's observable result. New test in new file `rust/plangraph-cli/tests/ci_select_entry/test_loss.rs`. It uses a valid PR selection with an unreadable inventory fixture, then a missing base with the existing full-selection fallback. Compare status and output to the same invocation without advisory scope.
- X4. E2, changed. cargo target ci_select_entry::test_loss::reuse_full_reports_loss_after_valid_proof. Asserts B4's observable result. New test in new file `rust/plangraph-cli/tests/ci_select_entry/test_loss.rs`. It calls the installed CLI through the existing proof path with matching fake forge evidence. Assert one notice and unchanged proof output. A rejected proof must still fall through without printing a notice.
- X5. E3, preserved. cargo target land_test_drop::rust_test_inventory_matches_the_cargo_test_harness. Asserts B5's observable result. Preserved test in existing file `rust/pg-spawnd/tests/land_test_drop.rs`. It invokes the real inventory CLI and compares its output to the Cargo test harness.

For selection cases, pass the workflow's pull_request event, main base ref, real head ref and empty label list. Leave duplicate proof unset and compare exit status, stdout and the workflow output file. The missing-base case supplies a syntactically valid full ID absent from the fixture and uses the selector's full-suite fallback. For the proof-reuse case, reuse the local forge fixture in `rust/plangraph-cli/tests/ci_select_entry/selection.rs::ci_select_dispatch_reuses_only_the_exact_workflow_from_gh`. Check out the synthetic merge with parents exactly base then head and with the head tree, supply matching workflow blobs, policy files, actor, run and job receipts, and set the workflow event and base-ref environment. Keep the test deletion outside the protected policy paths checked in `rust/plangraph-cli/src/ci_select/dispatch.rs::scope`. In the live acceptance replay, give the intentional loss the separately authorized Test-Removal trailer required by `tools/ci_commit_gate.py:596` and `tools/ci_commit_gate.py:619`, so the warning can coexist with a passing mandatory policy. The selector fixtures use disposable Git objects and never invoke the commit gate. The retained-inventory case compares a known loss with the silent cases so it fails on the base.

## Non-goals

Changes to Python, workflow files, test admission, required statuses, trains, GO publishing or automatic retries.

## Attended decisions

- attended-impl-1113 accepted one notice per Rust invocation. If the Rust proof succeeds and the workflow's later legacy proof check falls through, normal selection may print a second copy.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Report ordinary and resolution-merge losses with exact dropping commits and a green selection. | X1 |
| B2 | E1 | Report only true final losses and preserve tests kept through rename or restoration. | X2 |
| B3 | E1 | Print one unavailable notice per invocation and preserve the selector result. | X3 |
| B4 | E2 | Report losses on accepted proof reuse and leave rejected proof silent. | X4 |
| B5 | E3 | The real inventory command returns the identities listed by the Cargo harness. | X5 |

Run the card targets, including the existing command inventory fixture, and inspect the live normal PR log after deployment. Resolve the docs-map placeholders in the implementation card from their tree rows under the naming rule at `CONTRIBUTING.md:518`.
